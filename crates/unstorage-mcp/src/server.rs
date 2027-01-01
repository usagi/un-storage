//! JSON-RPC 2.0 `stdio` Local MCP Server implementation for **U.N. Storage**.
//!
//! Enforces:
//! 1. Non-destructive operation (Read-Only queries + `proposed_by_mcp = true` basket staging only).
//! 2. Explicit `--allow-root` scope boundary checks on all filesystem & snapshot accesses.
//! 3. No reads of the user's file contents (only `.vhdx` structure and Steam's library lists) and automatic child-filename redaction inside sensitive directories
//!    (`.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker`, `keyrings`, `Credentials`).

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use unstorage_core::{
	ArenaTree, ClassificationEvidence, CleanupBasket, DiffKind, DiffOptions, DiscoveryOptions, EcosystemOptions, NodeFlags, NodeId,
	PlannedAction, ReclaimCategory, analyze_ecosystems, analyze_rust_target_trim, diff_trees, discover_insights, format_bytes,
	load_unsnap_from_file, proposable_nodes,
};
use unstorage_scan::{
	ScanOptions, SteamPlayState, VhdxInspectionMode, VolumeBackingKind, discover_steam_games, discover_system_storage_report,
	discover_wsl_vhdx_files, inspect_vhdx, scan_directory_with_options,
};

use crate::{MCP_TOOLS, McpSafetyClass, stage_mcp_proposal};

/// Runtime configuration for [`McpServer`].
#[derive(Debug, Clone, Default)]
pub struct McpServerConfig {
	/// Allowed root directories. Every scanned path or snapshot must reside within at least one allowed root.
	pub allowed_roots: Vec<PathBuf>,
	/// Preloaded `.unsnap` snapshot files for instant `<50ms` queries without initial disk walk.
	pub preload_snapshots: Vec<PathBuf>,
	/// Optional JSON file path where staged `CleanupBasket` MCP proposals are persisted for GUI pickup.
	pub basket_proposal_out: Option<PathBuf>,
}

/// Stateful in-memory MCP server holding cached [`ArenaTree`] indexes and staged [`CleanupBasket`] proposals.
pub struct McpServer {
	allowed_roots: Vec<PathBuf>,
	trees: Vec<ArenaTree>,
	baskets: Vec<CleanupBasket>,
	basket_proposal_out: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WireFraming {
	LineDelimited,
	ContentLength,
}

impl McpServer {
	/// Initializes an [`McpServer`], normalizing `allowed_roots` and loading any preconfigured `.unsnap` files.
	///
	/// # Errors
	/// Returns an error if a preloaded snapshot cannot be read or falls outside `allowed_roots`.
	pub fn new(config: McpServerConfig) -> Result<Self, String> {
		let allowed_roots: Vec<PathBuf> = config.allowed_roots.iter().map(|p| normalize_path(p)).collect();
		let mut server = Self {
			allowed_roots,
			trees: Vec::new(),
			baskets: Vec::new(),
			basket_proposal_out: config.basket_proposal_out,
		};

		for snap in &config.preload_snapshots {
			let checked = server.ensure_path_allowed(snap)?;
			let tree = load_unsnap_from_file(&checked).map_err(|e| format!("failed to load snapshot `{}`: {e}", checked.display()))?;
			server.upsert_tree(tree);
		}
		Ok(server)
	}

	/// Inserts or replaces an in-memory [`ArenaTree`] directly (useful for unit tests and embedded GUI hosting).
	pub fn upsert_tree(&mut self, tree: ArenaTree) {
		let key = normalize_path_str(&tree.root_path);
		if let Some(pos) = self.trees.iter().position(|t| normalize_path_str(&t.root_path) == key) {
			self.trees[pos] = tree;
			self.baskets[pos] = CleanupBasket::new();
		} else {
			self.trees.push(tree);
			self.baskets.push(CleanupBasket::new());
		}
	}

	#[must_use]
	pub fn total_pending_mcp_proposals(&self) -> usize {
		self.baskets.iter().map(|b| b.mcp_proposals().len()).sum()
	}

	#[must_use]
	pub fn total_pending_mcp_proposal_bytes(&self) -> u64 {
		self.trees
			.iter()
			.zip(&self.baskets)
			.map(|(t, b)| b.recovery_breakdown(t).pending_mcp_proposal_bytes)
			.sum()
	}

	/// Runs the blocking `stdio` JSON-RPC 2.0 loop, supporting both newline-delimited JSON (MCP stdio standard)
	/// and `Content-Length` framed messages.
	///
	/// # Errors
	/// Returns an I/O error if reading stdin or flushing stdout fails fatally.
	pub fn serve_stdio<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
		while let Some((payload, framing)) = read_rpc_frame(&mut reader)? {
			let parsed: Value = match serde_json::from_str(&payload) {
				Ok(v) => v,
				Err(err) => {
					let resp = json!({
						"jsonrpc": "2.0",
						"id": Value::Null,
						"error": {
							"code": -32700,
							"message": format!("JSON parse error: {err}"),
						}
					});
					write_rpc_frame(&mut writer, &resp, framing)?;
					continue;
				}
			};

			if let Some(resp) = self.handle_rpc_message(&parsed) {
				write_rpc_frame(&mut writer, &resp, framing)?;
			}
		}
		Ok(())
	}

	/// Handles a single JSON-RPC 2.0 message value, returning `Some(response)` for requests or `None` for notifications.
	#[must_use]
	pub fn handle_rpc_message(&mut self, msg: &Value) -> Option<Value> {
		let id = msg.get("id").cloned();
		let Some(method) = msg.get("method").and_then(Value::as_str) else {
			return id.map(|req_id| rpc_error(req_id, -32600, "invalid JSON-RPC request: missing `method`"));
		};

		// Notifications have no `id` and must not receive a response.
		let req_id = id?;
		let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

		let response = match method {
			"initialize" => {
				let client_proto = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2024-11-05");
				rpc_ok(
					req_id,
					json!({
						"protocolVersion": client_proto,
						"capabilities": {
							"tools": {
								"listChanged": false
							}
						},
						"serverInfo": {
							"name": "unstorage-mcp",
							"title": "U.N. Storage Safe Local Observatory MCP",
							"version": env!("CARGO_PKG_VERSION"),
						},
						"instructions": "Read-only storage observatory and human-reviewed Cleanup Basket staging server. Never reads file contents and never deletes or modifies files directly."
					}),
				)
			}
			"ping" => rpc_ok(req_id, json!({})),
			"tools/list" => rpc_ok(req_id, json!({ "tools": build_tool_schemas() })),
			"tools/call" => self.handle_tools_call(req_id, &params),
			other => rpc_error(req_id, -32601, &format!("method not found: `{other}`")),
		};
		Some(response)
	}

	fn handle_tools_call(&mut self, req_id: Value, params: &Value) -> Value {
		let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
			return rpc_error(req_id, -32602, "missing `name` in tools/call params");
		};
		let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

		let result = match tool_name {
			"storage_overview" => self.tool_storage_overview(&args),
			"query_top_consumers" => self.tool_query_top_consumers(&args),
			"find_regenerable_caches" => self.tool_find_regenerable_caches(&args),
			"inspect_wsl_vhdx_slack" => self.tool_inspect_wsl_vhdx_slack(&args),
			"diff_snapshots" => self.tool_diff_snapshots(&args),
			"discover_tidying_insights" => self.tool_discover_tidying_insights(&args),
			"propose_cleanup_basket" => self.tool_propose_cleanup_basket(&args),
			unknown => return rpc_error(req_id, -32602, &format!("unknown MCP tool: `{unknown}`")),
		};

		match result {
			Ok(payload) => {
				let pretty = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
				rpc_ok(
					req_id,
					json!({
						"content": [
							{
								"type": "text",
								"text": pretty,
							}
						],
						"structuredContent": payload,
						"isError": false,
					}),
				)
			}
			Err(err_msg) => rpc_ok(
				req_id,
				json!({
					"content": [
						{
							"type": "text",
							"text": format!("error: {err_msg}"),
						}
					],
					"isError": true,
				}),
			),
		}
	}

	fn tool_storage_overview(&mut self, args: &Value) -> Result<Value, String> {
		if let Some(roots) = args.get("roots").and_then(Value::as_array) {
			for r in roots {
				if let Some(path_str) = r.as_str() {
					self.ensure_tree_loaded(path_str)?;
				}
			}
		} else if self.trees.is_empty() {
			let defaults = self.allowed_roots.clone();
			for root in defaults {
				if root.exists() {
					let _ = self.ensure_tree_loaded(&root.to_string_lossy())?;
				}
			}
		}

		let mut summaries = Vec::new();
		for tree in &self.trees {
			let Some(root_id) = tree.root_id() else {
				continue;
			};
			let r_idx = root_id.0 as usize;
			let mut regen = 0_u64;
			let mut vhdx = 0_u64;
			let mut cold = 0_u64;
			let mut protected = 0_u64;
			accumulate_category_roots(tree, root_id, &mut regen, &mut vhdx, &mut cold, &mut protected);

			let eco = analyze_ecosystems(
				tree,
				EcosystemOptions {
					max_hotspots: 8,
					..EcosystemOptions::default()
				},
			);
			let eco_buckets: Vec<Value> = eco
				.buckets
				.iter()
				.map(|b| {
					json!({
						"ecosystem": b.kind.label(),
						"allocated_bytes": b.allocated_bytes,
						"allocated_human": format_bytes(b.allocated_bytes),
						"warm_active_bytes": b.warm_active_bytes,
						"cool_idle_bytes": b.cool_idle_bytes,
						"cold_dormant_bytes": b.cold_dormant_bytes,
						"root_count": b.root_count,
						"descendant_items": b.descendant_items,
					})
				})
				.collect();
			let hotspots: Vec<Value> = eco
				.high_density_hotspots
				.iter()
				.map(|h| {
					json!({
						"path": h.path,
						"descendant_count": h.descendant_count,
						"allocated_bytes": h.allocated_bytes,
						"average_bytes_per_item": h.average_bytes_per_item,
						"category": format!("{:?}", h.category),
					})
				})
				.collect();

			summaries.push(json!({
				"root_path": tree.root_path,
				"scanned_at_unix_secs": tree.scanned_at_unix_secs,
				"indexed_nodes": tree.len(),
				"unique_interned_segments": tree.segments.len(),
				"volume_total_bytes": tree.volume_total_bytes,
				"volume_free_bytes": tree.volume_free_bytes,
				"total_allocated_bytes": tree.allocated_bytes[r_idx],
				"total_allocated_human": format_bytes(tree.allocated_bytes[r_idx]),
				"total_logical_bytes": tree.logical_bytes[r_idx],
				"categories": {
					"regenerable_cache_bytes": regen,
					"regenerable_cache_human": format_bytes(regen),
					"vhdx_virtual_disk_bytes": vhdx,
					"vhdx_virtual_disk_human": format_bytes(vhdx),
					"cold_archive_candidate_bytes": cold,
					"cold_archive_candidate_human": format_bytes(cold),
					"protected_system_or_vcs_bytes": protected,
				},
				"ecosystem_summary": {
					"regenerable_warm_active_bytes": eco.regenerable_warm_bytes,
					"regenerable_cool_idle_bytes": eco.regenerable_cool_bytes,
					"regenerable_cold_dormant_bytes": eco.regenerable_cold_bytes,
					"buckets": eco_buckets,
					"high_density_hotspots": hotspots,
				}
			}));
		}

		Ok(json!({
			"allowed_roots": self.allowed_roots.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
			"physical_system_storage": build_physical_system_storage_json(),
			"indexed_roots": summaries,
		}))
	}

	fn tool_query_top_consumers(&mut self, args: &Value) -> Result<Value, String> {
		let max_depth = args
			.get("depth")
			.and_then(Value::as_u64)
			.and_then(|v| u32::try_from(v).ok())
			.unwrap_or(3);
		let limit = args
			.get("limit")
			.and_then(Value::as_u64)
			.and_then(|v| usize::try_from(v).ok())
			.unwrap_or(25)
			.min(200);
		let min_mb = args.get("min_allocated_mb").and_then(Value::as_f64).unwrap_or(16.0).max(0.0);
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
		let min_bytes = (min_mb * 1024.0 * 1024.0) as u64;

		let (tree_idx, start_node) = self.resolve_target_tree_and_node(args.get("path").and_then(Value::as_str))?;
		let tree = &self.trees[tree_idx];

		let mut hits: Vec<(NodeId, u32)> = Vec::new();
		collect_scoped_nodes(tree, start_node, 0, max_depth, min_bytes, false, &mut hits);
		hits.sort_by(|&(a, _), &(b, _)| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));
		hits.truncate(limit);

		let items: Vec<Value> = hits
			.into_iter()
			.map(|(id, depth)| {
				let idx = id.0 as usize;
				let flags = tree.flags[idx];
				json!({
					"path": tree.node_path(id),
					"is_dir": flags.contains(NodeFlags::IS_DIR),
					"depth": depth,
					"allocated_bytes": tree.allocated_bytes[idx],
					"allocated_human": format_bytes(tree.allocated_bytes[idx]),
					"descendant_count": tree.descendant_count[idx],
					"mtime_unix_secs": tree.mtime_unix_secs[idx],
					"category": format!("{:?}", tree.category[idx]),
					"evidence": tree.evidence[idx].explanation(),
					"children_redacted_for_privacy": flags.contains(NodeFlags::IS_SENSITIVE_DIR),
				})
			})
			.collect();

		Ok(json!({
			"scoped_root": tree.node_path(start_node),
			"count": items.len(),
			"items": items,
		}))
	}

	fn tool_find_regenerable_caches(&mut self, args: &Value) -> Result<Value, String> {
		let min_age_days = args
			.get("min_age_days")
			.and_then(Value::as_u64)
			.and_then(|v| u32::try_from(v).ok())
			.unwrap_or(0);
		let limit = args
			.get("limit")
			.and_then(Value::as_u64)
			.and_then(|v| usize::try_from(v).ok())
			.unwrap_or(40)
			.min(200);

		let (tree_idx, start_node) = self.resolve_target_tree_and_node(args.get("path").and_then(Value::as_str))?;
		let tree = &self.trees[tree_idx];
		let now = if tree.scanned_at_unix_secs > 0 {
			tree.scanned_at_unix_secs
		} else {
			current_unix_secs()
		};
		let min_age_secs = i64::from(min_age_days) * 86_400;

		let mut cache_roots = Vec::new();
		collect_regenerable_cache_roots(tree, start_node, &mut cache_roots);
		cache_roots.retain(|&id| {
			let idx = id.0 as usize;
			let mtime = tree.mtime_unix_secs[idx];
			tree.allocated_bytes[idx] > 0 && (min_age_secs == 0 || (mtime > 0 && now.saturating_sub(mtime) >= min_age_secs))
		});
		cache_roots.sort_by(|&a, &b| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));
		cache_roots.truncate(limit);

		let total_bytes: u64 = cache_roots.iter().map(|&id| tree.allocated_bytes[id.0 as usize]).sum();
		let caches: Vec<Value> = cache_roots
			.into_iter()
			.map(|id| {
				let idx = id.0 as usize;
				let ev = tree.evidence[idx];
				let age_days = if tree.mtime_unix_secs[idx] > 0 {
					now.saturating_sub(tree.mtime_unix_secs[idx]).max(0) / 86_400
				} else {
					0
				};
				let surgical = if matches!(
					ev,
					ClassificationEvidence::RustCargoTarget | ClassificationEvidence::CachedirTagBuildOutput
				) {
					let plan = analyze_rust_target_trim(tree, id, now, 7);
					Some(json!({
						"option_1_full_clean_bytes": plan.full_clean_bytes,
						"option_1_impact": plan.full_clean_impact,
						"option_2_keep_programs_bytes": plan.intermediate_bytes,
						"option_2_paths": plan.intermediate_nodes.iter().map(|&n| tree.node_path(n)).collect::<Vec<_>>(),
						"option_2_kept_programs_bytes": plan.program_bytes,
						"option_2_impact": plan.intermediate_impact,
						"idle_builds_only_bytes": plan.dormant_profiles_bytes,
						"idle_builds_only_impact": plan.dormant_profiles_impact,
						"idle_builds_only_kept_profiles": plan.kept_profile_reasons.iter().map(|k| json!({
							"profile": k.profile_name,
							"allocated_bytes": k.allocated_bytes,
							"retention_reason": k.reason,
						})).collect::<Vec<_>>(),
						"option_3_incremental_only_bytes": plan.incremental_only_bytes,
						"option_3_impact": plan.incremental_only_impact,
						"kept_foreign_bytes": plan.foreign_bytes,
						"kept_foreign_paths": plan.foreign_nodes.iter().take(20).map(|&n| tree.node_path(n)).collect::<Vec<_>>(),
					}))
				} else {
					None
				};

				json!({
					"path": tree.node_path(id),
					"allocated_bytes": tree.allocated_bytes[idx],
					"allocated_human": format_bytes(tree.allocated_bytes[idx]),
					"descendant_count": tree.descendant_count[idx],
					"days_since_modified": age_days,
					"evidence_kind": format!("{ev:?}"),
					"evidence_explanation": ev.explanation(),
					"proposable_paths": proposable_nodes(tree, id).into_iter().map(|n| tree.node_path(n)).collect::<Vec<_>>(),
					"rust_surgical_trim": surgical,
				})
			})
			.collect();

		Ok(json!({
			"total_regenerable_bytes": total_bytes,
			"total_regenerable_human": format_bytes(total_bytes),
			"caches": caches,
		}))
	}

	fn tool_inspect_wsl_vhdx_slack(&mut self, args: &Value) -> Result<Value, String> {
		let top_k = args
			.get("top_k")
			.and_then(Value::as_u64)
			.and_then(|v| usize::try_from(v).ok())
			.unwrap_or(10)
			.min(50);

		let targets: Vec<(String, PathBuf)> = if let Some(explicit) = args.get("vhdx_path").and_then(Value::as_str) {
			let checked = self.ensure_path_allowed(Path::new(explicit))?;
			vec![(explicit.to_owned(), checked)]
		} else {
			discover_wsl_vhdx_files()
				.into_iter()
				.filter(|d| self.ensure_path_allowed(&d.path).is_ok())
				.map(|d| (d.label, d.path))
				.collect()
		};

		let mut disks = Vec::new();
		for (label, path) in targets {
			let report = inspect_vhdx(&path, None).map_err(|e| format!("failed to inspect `{}`: {e}", path.display()))?;
			let mode = match report.mode {
				VhdxInspectionMode::DirectSafeRustExt4 => "direct_safe_rust_ext4",
				VhdxInspectionMode::RunningWslPipeStream => "running_wsl_pipe_stream",
			};
			let guest_used = report.summary.guest_used_bytes.unwrap_or(0);
			let slack = report.summary.reclaimable_slack_bytes().unwrap_or(0);

			let mut top_dirs = Vec::new();
			if let Some(root) = report.guest_tree.root_id() {
				let mut children: Vec<NodeId> = report.guest_tree.children_of(root).collect();
				children.sort_by(|&a, &b| {
					report.guest_tree.allocated_bytes[b.0 as usize].cmp(&report.guest_tree.allocated_bytes[a.0 as usize])
				});
				for id in children.into_iter().take(top_k) {
					let idx = id.0 as usize;
					if report.guest_tree.allocated_bytes[idx] > 0 {
						top_dirs.push(json!({
							"guest_path": format!("/{}", report.guest_tree.node_name(id)),
							"allocated_bytes": report.guest_tree.allocated_bytes[idx],
							"allocated_human": format_bytes(report.guest_tree.allocated_bytes[idx]),
							"descendant_count": report.guest_tree.descendant_count[idx],
						}));
					}
				}
			}

			self.upsert_tree(report.guest_tree);
			disks.push(json!({
				"label": label,
				"vhdx_path": path.to_string_lossy(),
				"inspection_mode": mode,
				"elapsed_ms": report.elapsed_ms,
				"host_allocated_bytes": report.summary.host_allocated_bytes,
				"host_allocated_human": format_bytes(report.summary.host_allocated_bytes),
				"guest_ext4_used_bytes": guest_used,
				"guest_ext4_used_human": format_bytes(guest_used),
				"reclaimable_slack_bytes": slack,
				"reclaimable_slack_human": format_bytes(slack),
				"top_guest_directories": top_dirs,
			}));
		}

		Ok(json!({ "virtual_disks": disks }))
	}

	fn tool_diff_snapshots(&self, args: &Value) -> Result<Value, String> {
		let older_str = args
			.get("older_snapshot")
			.and_then(Value::as_str)
			.ok_or_else(|| "missing `older_snapshot` path".to_owned())?;
		let newer_str = args
			.get("newer_snapshot")
			.and_then(Value::as_str)
			.ok_or_else(|| "missing `newer_snapshot` path".to_owned())?;

		let older = self.load_or_scan_scoped(older_str)?;
		let newer = self.load_or_scan_scoped(newer_str)?;

		let min_delta_mb = args.get("min_delta_mb").and_then(Value::as_f64).unwrap_or(1.0).max(0.0);
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
		let min_abs_delta_bytes = (min_delta_mb * 1024.0 * 1024.0) as u64;
		let limit = args
			.get("limit")
			.and_then(Value::as_u64)
			.and_then(|v| usize::try_from(v).ok())
			.unwrap_or(20)
			.min(100);

		let diff = diff_trees(
			&older,
			&newer,
			DiffOptions {
				min_abs_delta_bytes,
				max_depth: None,
				limit,
				collapse_trivial_ancestors: true,
			},
		);

		let format_entry = |e: &unstorage_core::DiffEntry| {
			json!({
				"path": e.path,
				"kind": match e.kind {
					DiffKind::Added => "added",
					DiffKind::Removed => "removed",
					DiffKind::Grew => "grew",
					DiffKind::Shrank => "shrank",
				},
				"old_allocated_bytes": e.old_allocated_bytes,
				"new_allocated_bytes": e.new_allocated_bytes,
				"delta_allocated_bytes": e.delta_allocated_bytes,
				"delta_human": format!(
					"{}{}",
					if e.delta_allocated_bytes >= 0 { "+" } else { "-" },
					format_bytes(e.delta_allocated_bytes.unsigned_abs())
				),
			})
		};

		Ok(json!({
			"older_total_allocated_bytes": diff.older_total_allocated_bytes,
			"newer_total_allocated_bytes": diff.newer_total_allocated_bytes,
			"net_delta_allocated_bytes": diff.net_delta_allocated_bytes,
			"top_growth": diff.top_growth.iter().map(format_entry).collect::<Vec<_>>(),
			"top_shrink": diff.top_shrink.iter().map(format_entry).collect::<Vec<_>>(),
		}))
	}

	fn tool_discover_tidying_insights(&mut self, args: &Value) -> Result<Value, String> {
		let limit = args
			.get("limit")
			.and_then(Value::as_u64)
			.and_then(|v| usize::try_from(v).ok())
			.unwrap_or(40)
			.min(150);
		let include_steam = args.get("include_steam").and_then(Value::as_bool).unwrap_or(true);

		let (tree_idx, _) = self.resolve_target_tree_and_node(args.get("path").and_then(Value::as_str))?;
		let tree = &self.trees[tree_idx];
		let insights = discover_insights(
			tree,
			DiscoveryOptions {
				limit,
				..DiscoveryOptions::default()
			},
		);

		let serialized_insights: Vec<Value> = insights
			.iter()
			.map(|item| {
				json!({
					"rule_id": item.rule_id,
					"trust_tier": item.tier.as_str(),
					"guidance":item.guidance(tree).key(),
					"kind": format!("{:?}", item.kind),
					"path": item.path,
					"allocated_bytes": item.allocated_bytes,
					"allocated_human": format_bytes(item.allocated_bytes),
					"reclaimable_bytes": item.reclaimable_bytes,
					"reclaimable_human": format_bytes(item.reclaimable_bytes),
					"is_estimated": item.is_estimated,
					"item_count": item.item_count,
					"excluded_count": item.excluded_nodes.len(),
					"factual_title": item.factual_title,
					"detection_recipe": item.detection_recipe,
					"suggested_action": item.suggested_action,
				})
			})
			.collect();

		let steam_handoffs: Vec<Value> = if include_steam {
			discover_steam_games(current_unix_secs(), 180)
				.into_iter()
				.filter(|g| self.ensure_path_allowed(&g.library_path).is_ok())
				.map(|g| {
					let (status_tag, guidance) = match g.state {
						SteamPlayState::InstalledNeverLaunched => (
							"installed_never_launched_backlog",
							unstorage_core::pick(
								"未起動（積みゲー／プレイ予定）: 放置扱いでの削除提案は行いません",
								"Never launched (backlog or planned): not suggested for removal",
							),
						),
						SteamPlayState::Active { days_since_played } => (
							"active",
							if days_since_played == 0 {
								unstorage_core::pick("本日プレイ中", "Played today")
							} else {
								unstorage_core::pick("直近プレイ中", "Played recently")
							},
						),
						SteamPlayState::Dormant { .. } => (
							"dormant_uninstall_candidate",
							unstorage_core::pick(
								"長期間未起動: Steam クライアント (steam://nav/games) からアンインストール整理を検討可能（クラウドセーブ対応有無を確認）",
								"Not launched for long: consider uninstalling it in the Steam client (steam://nav/games) after checking whether it has cloud saves",
							),
						),
					};
					json!({
						"trust_tier": "external_tool_handoff",
						"app_id": g.app_id,
						"name": g.name,
						"library_path": g.library_path.to_string_lossy(),
						"size_on_disk_bytes": g.size_on_disk_bytes,
						"size_on_disk_human": format_bytes(g.size_on_disk_bytes),
						"play_state": status_tag,
						"detection_recipe": g.detection_recipe,
						"guidance": guidance,
					})
				})
				.collect()
		} else {
			Vec::new()
		};

		Ok(json!({
			"insights": serialized_insights,
			"steam_library_handoffs": steam_handoffs,
		}))
	}

	fn tool_propose_cleanup_basket(&mut self, args: &Value) -> Result<Value, String> {
		let candidates = args
			.get("candidates")
			.and_then(Value::as_array)
			.ok_or_else(|| "missing `candidates` array".to_owned())?;

		let mut staged_results = Vec::new();
		let mut rejected_results = Vec::new();

		for entry in candidates {
			let Some(path_str) = entry.get("path").and_then(Value::as_str) else {
				rejected_results.push(json!({ "error": "candidate missing `path`" }));
				continue;
			};
			let reason = entry
				.get("reason")
				.and_then(Value::as_str)
				.unwrap_or("Proposed by MCP assistant")
				.to_owned();
			let action = match entry.get("action").and_then(Value::as_str).unwrap_or("move_to_trash") {
				"move_to_trash" | "trash" => PlannedAction::MoveToTrash,
				"compact_vhdx_slack" | "compact_vhdx" => PlannedAction::CompactVhdxSlack,
				other => {
					rejected_results.push(json!({ "path": path_str, "error": format!("unsupported non-destructive action `{other}`") }));
					continue;
				}
			};

			let (tree_idx, node_id) = match self.resolve_target_tree_and_node(Some(path_str)) {
				Ok(found) => found,
				Err(err) => {
					rejected_results.push(json!({ "path": path_str, "error": err }));
					continue;
				}
			};

			let tree = &self.trees[tree_idx];
			let basket = &mut self.baskets[tree_idx];
			match stage_mcp_proposal(tree, basket, node_id, action, &reason) {
				Ok(()) => {
					let bytes = tree.allocated_bytes[node_id.0 as usize];
					staged_results.push(json!({
						"path": tree.node_path(node_id),
						"allocated_bytes": bytes,
						"allocated_human": format_bytes(bytes),
						"proposed_by_mcp": true,
						"reason": reason,
					}));
				}
				Err(guard_err) => {
					rejected_results.push(json!({
						"path": path_str,
						"error": guard_err,
					}));
				}
			}
		}

		let mut all_pending = Vec::new();
		for (tree, basket) in self.trees.iter().zip(&self.baskets) {
			for item in basket.mcp_proposals() {
				let (action_tag, archive_dest) = match &item.action {
					PlannedAction::MoveToTrash => ("move_to_trash", None),
					PlannedAction::CompactVhdxSlack => ("compact_vhdx_slack", None),
					PlannedAction::RemoveOldBuilds => ("remove_old_builds", None),
					PlannedAction::MoveToArchive { destination_root } => ("move_to_archive", Some(destination_root.as_str())),
				};
				all_pending.push(json!({
					"path": tree.node_path(item.node),
					"action": action_tag,
					"archive_destination": archive_dest,
					"reclaimable_bytes": item.reclaimable_bytes,
					"reason": item.reason,
				}));
			}
		}

		let pending_count = self.total_pending_mcp_proposals();
		let pending_bytes = self.total_pending_mcp_proposal_bytes();
		let summary = json!({
			"executed_destructive_operation": false,
			"requires_human_confirmation_in_gui": true,
			"newly_staged": staged_results,
			"rejected": rejected_results,
			"pending_proposals": all_pending,
			"total_pending_mcp_proposals": pending_count,
			"pending_mcp_proposal_bytes": pending_bytes,
			"pending_mcp_proposal_human": format_bytes(pending_bytes),
		});

		if let Some(out_path) = &self.basket_proposal_out {
			let serialized = serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?;
			fs::write(out_path, serialized).map_err(|e| format!("failed to persist basket proposal file `{}`: {e}", out_path.display()))?;
		}

		Ok(summary)
	}

	fn ensure_path_allowed(&self, candidate: &Path) -> Result<PathBuf, String> {
		let norm = normalize_path(candidate);
		if self.allowed_roots.is_empty() {
			return Ok(norm);
		}
		if self.allowed_roots.iter().any(|root| path_is_within(&norm, root)) {
			Ok(norm)
		} else {
			Err(format!(
				"access denied: path `{}` is outside allowed MCP roots {:?}",
				candidate.display(),
				self.allowed_roots
			))
		}
	}

	fn load_or_scan_scoped(&self, target: &str) -> Result<ArenaTree, String> {
		let checked = self.ensure_path_allowed(Path::new(target))?;
		if checked.is_file() && checked.extension().is_some_and(|e| e.eq_ignore_ascii_case("unsnap")) {
			load_unsnap_from_file(&checked).map_err(|e| format!("failed to load `{}`: {e}", checked.display()))
		} else {
			scan_directory_with_options(&checked, &ScanOptions::default())
				.map(|r| r.tree)
				.map_err(|e| format!("failed to scan `{}`: {e}", checked.display()))
		}
	}

	fn ensure_tree_loaded(&mut self, path_str: &str) -> Result<usize, String> {
		let norm_query = normalize_path_str(path_str);
		if let Some((idx, _)) = self.trees.iter().enumerate().find(|(_, t)| {
			let t_root = normalize_path_str(&t.root_path);
			norm_query == t_root || path_str_is_within(&norm_query, &t_root)
		}) {
			return Ok(idx);
		}

		let tree = self.load_or_scan_scoped(path_str)?;
		self.trees.push(tree);
		self.baskets.push(CleanupBasket::new());
		Ok(self.trees.len() - 1)
	}

	fn resolve_target_tree_and_node(&mut self, requested_path: Option<&str>) -> Result<(usize, NodeId), String> {
		let Some(raw_path) = requested_path.filter(|s| !s.trim().is_empty()) else {
			if self.trees.is_empty() {
				let first_root = self
					.allowed_roots
					.first()
					.cloned()
					.ok_or_else(|| "no indexed trees or allowed roots configured".to_owned())?;
				let idx = self.ensure_tree_loaded(&first_root.to_string_lossy())?;
				let root_id = self.trees[idx].root_id().ok_or("loaded tree is empty")?;
				return Ok((idx, root_id));
			}
			let root_id = self.trees[0].root_id().ok_or("indexed tree is empty")?;
			return Ok((0, root_id));
		};

		// Allow virtual VHDX guest paths (`...ext4.vhdx::/srv/...`) if their host `.vhdx` prefix is allowed
		if let Some((vhdx_prefix, _)) = raw_path.split_once("::/") {
			let _ = self.ensure_path_allowed(Path::new(vhdx_prefix))?;
		} else {
			let _ = self.ensure_path_allowed(Path::new(raw_path))?;
		}

		let tree_idx = self.ensure_tree_loaded(raw_path)?;
		let tree = &self.trees[tree_idx];
		let root_id = tree.root_id().ok_or_else(|| "indexed tree is empty".to_owned())?;
		let tree_root_norm = normalize_path_str(&tree.root_path);
		let query_norm = normalize_path_str(raw_path);

		if query_norm == tree_root_norm {
			return Ok((tree_idx, root_id));
		}
		let Some(rel) = query_norm.strip_prefix(&tree_root_norm) else {
			return Ok((tree_idx, root_id));
		};
		let mut cur = root_id;
		for seg in rel.split('/').filter(|s| !s.is_empty()) {
			let found = tree.children_of(cur).find(|&child| {
				if cfg!(windows) && !tree.root_path.ends_with("::/") {
					tree.node_name(child).eq_ignore_ascii_case(seg)
				} else {
					tree.node_name(child) == seg
				}
			});
			let Some(next_node) = found else {
				return Err(format!("path `{raw_path}` not found in indexed storage tree"));
			};
			cur = next_node;
		}
		Ok((tree_idx, cur))
	}
}

fn accumulate_category_roots(tree: &ArenaTree, node: NodeId, regen: &mut u64, vhdx: &mut u64, cold: &mut u64, protected: &mut u64) {
	let idx = node.0 as usize;
	let bytes = tree.allocated_bytes[idx];
	match tree.category[idx] {
		ReclaimCategory::RegenerableCache => {
			*regen = regen.saturating_add(bytes);
			return;
		}
		ReclaimCategory::VirtualDiskSlack => {
			*vhdx = vhdx.saturating_add(bytes);
			return;
		}
		ReclaimCategory::ColdArchiveCandidate => {
			*cold = cold.saturating_add(bytes);
			return;
		}
		ReclaimCategory::ProtectedSystemOrVcs => {
			*protected = protected.saturating_add(bytes);
			return;
		}
		ReclaimCategory::RegularContent => {}
	}
	for child in tree.children_of(node) {
		accumulate_category_roots(tree, child, regen, vhdx, cold, protected);
	}
}

fn collect_scoped_nodes(
	tree: &ArenaTree,
	node: NodeId,
	depth: u32,
	max_depth: u32,
	min_bytes: u64,
	is_root: bool,
	out: &mut Vec<(NodeId, u32)>,
) {
	let idx = node.0 as usize;
	let flags = tree.flags[idx];
	if !is_root && depth > 0 && tree.allocated_bytes[idx] >= min_bytes {
		out.push((node, depth));
	}
	// Redact individual filenames inside sensitive credential directories!
	if depth >= max_depth || flags.contains(NodeFlags::IS_SENSITIVE_DIR) {
		return;
	}
	for child in tree.children_of(node) {
		collect_scoped_nodes(tree, child, depth + 1, max_depth, min_bytes, false, out);
	}
}

fn collect_regenerable_cache_roots(tree: &ArenaTree, node: NodeId, out: &mut Vec<NodeId>) {
	let idx = node.0 as usize;
	if tree.category[idx] == ReclaimCategory::RegenerableCache {
		out.push(node);
		return;
	}
	for child in tree.children_of(node) {
		collect_regenerable_cache_roots(tree, child, out);
	}
}

fn build_tool_schemas() -> Vec<Value> {
	MCP_TOOLS
		.iter()
		.map(|spec| {
			let read_only = spec.safety == McpSafetyClass::ReadOnlyQuery;
			let schema = match spec.name {
				"storage_overview" => json!({
					"type": "object",
					"properties": {
						"roots": { "type": "array", "items": { "type": "string" }, "description": "Optional root directories to summarize" }
					}
				}),
				"query_top_consumers" => json!({
					"type": "object",
					"properties": {
						"path": { "type": "string", "description": "Scoped root or subdirectory path" },
						"depth": { "type": "integer", "description": "Maximum traversal depth (default: 3)" },
						"limit": { "type": "integer", "description": "Maximum items returned (default: 25)" },
						"min_allocated_mb": { "type": "number", "description": "Minimum physical allocated size in MiB (default: 16)" }
					}
				}),
				"find_regenerable_caches" => json!({
					"type": "object",
					"properties": {
						"path": { "type": "string", "description": "Optional directory scope" },
						"min_age_days": { "type": "integer", "description": "Minimum days since last modification" },
						"limit": { "type": "integer", "description": "Maximum cache roots returned (default: 40)" }
					}
				}),
				"inspect_wsl_vhdx_slack" => json!({
					"type": "object",
					"properties": {
						"vhdx_path": { "type": "string", "description": "Optional explicit path to ext4.vhdx; omit to auto-discover WSL2 disks" },
						"top_k": { "type": "integer", "description": "Number of guest `/` top directories to include (default: 10)" }
					}
				}),
				"diff_snapshots" => json!({
					"type": "object",
					"required": ["older_snapshot", "newer_snapshot"],
					"properties": {
						"older_snapshot": { "type": "string", "description": "Path to older .unsnap snapshot" },
						"newer_snapshot": { "type": "string", "description": "Path to newer .unsnap snapshot or directory" },
						"min_delta_mb": { "type": "number", "description": "Minimum delta threshold in MiB (default: 1.0)" },
						"limit": { "type": "integer", "description": "Maximum growth/shrink entries (default: 20)" }
					}
				}),
				"discover_tidying_insights" => json!({
					"type": "object",
					"properties": {
						"path": { "type": "string", "description": "Optional directory scope" },
						"include_steam": { "type": "boolean", "description": "Include non-destructive Steam appmanifest advisor (default: true)" },
						"limit": { "type": "integer", "description": "Maximum insights returned (default: 40)" }
					}
				}),
				"propose_cleanup_basket" => json!({
					"type": "object",
					"required": ["candidates"],
					"properties": {
						"candidates": {
							"type": "array",
							"items": {
								"type": "object",
								"required": ["path", "reason"],
								"properties": {
									"path": { "type": "string" },
									"action": { "type": "string", "enum": ["move_to_trash", "compact_vhdx_slack"] },
									"reason": { "type": "string" }
								}
							}
						}
					}
				}),
				_ => json!({ "type": "object", "properties": {} }),
			};

			json!({
				"name": spec.name,
				"description": spec.summary,
				"inputSchema": schema,
				"annotations": {
					"readOnlyHint": read_only,
					"destructiveHint": false,
					"idempotentHint": true,
					"openWorldHint": false,
				}
			})
		})
		.collect()
}

fn read_rpc_frame<R: BufRead>(reader: &mut R) -> io::Result<Option<(String, WireFraming)>> {
	let mut line = String::new();
	loop {
		line.clear();
		let n = reader.read_line(&mut line)?;
		if n == 0 {
			return Ok(None);
		}
		let trimmed = line.trim();
		if trimmed.is_empty() {
			continue;
		}
		if trimmed.starts_with('{') {
			return Ok(Some((trimmed.to_owned(), WireFraming::LineDelimited)));
		}

		// Header-framed (`Content-Length: <bytes>`) mode
		let mut content_length: Option<usize> = parse_content_length_header(trimmed);
		loop {
			let mut hdr = String::new();
			let hn = reader.read_line(&mut hdr)?;
			if hn == 0 {
				return Ok(None);
			}
			let htrim = hdr.trim();
			if htrim.is_empty() {
				break;
			}
			if let Some(len) = parse_content_length_header(htrim) {
				content_length = Some(len);
			}
		}
		let len = content_length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header in MCP frame"))?;
		if len > 32 * 1024 * 1024 {
			return Err(io::Error::new(io::ErrorKind::InvalidData, "MCP frame exceeded 32 MiB limit"));
		}
		let mut buf = vec![0_u8; len];
		reader.read_exact(&mut buf)?;
		let body = String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
		return Ok(Some((body, WireFraming::ContentLength)));
	}
}

fn parse_content_length_header(line: &str) -> Option<usize> {
	let (k, v) = line.split_once(':')?;
	if k.trim().eq_ignore_ascii_case("Content-Length") {
		v.trim().parse::<usize>().ok()
	} else {
		None
	}
}

fn write_rpc_frame<W: Write>(writer: &mut W, payload: &Value, framing: WireFraming) -> io::Result<()> {
	let serialized = serde_json::to_string(payload).map_err(io::Error::other)?;
	match framing {
		WireFraming::LineDelimited => {
			writeln!(writer, "{serialized}")?;
		}
		WireFraming::ContentLength => {
			write!(writer, "Content-Length: {}\r\n\r\n{serialized}", serialized.len())?;
		}
	}
	writer.flush()
}

fn rpc_ok(id: Value, result: Value) -> Value {
	let mut map = serde_json::Map::with_capacity(3);
	map.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
	map.insert("id".to_owned(), id);
	map.insert("result".to_owned(), result);
	Value::Object(map)
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
	let mut map = serde_json::Map::with_capacity(3);
	map.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
	map.insert("id".to_owned(), id);
	map.insert(
		"error".to_owned(),
		json!({
			"code": code,
			"message": message,
		}),
	);
	Value::Object(map)
}

fn normalize_path(path: &Path) -> PathBuf {
	if let Ok(canon) = fs::canonicalize(path) {
		return strip_windows_verbatim(canon);
	}
	let mut out = PathBuf::new();
	for comp in path.components() {
		match comp {
			Component::CurDir => {}
			Component::ParentDir => {
				let _ = out.pop();
			}
			other => out.push(other.as_os_str()),
		}
	}
	strip_windows_verbatim(out)
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
	let s = path.to_string_lossy();
	if let Some(rest) = s.strip_prefix(r"\\?\") {
		PathBuf::from(rest)
	} else {
		path
	}
}

fn normalize_path_str(raw: &str) -> String {
	let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
	let mut s = stripped.replace('\\', "/");
	while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") && !s.ends_with("::/") {
		s.pop();
	}
	if cfg!(windows) && !s.contains("::/") {
		s.make_ascii_lowercase();
	}
	s
}

fn path_is_within(candidate: &Path, allowed_root: &Path) -> bool {
	let c = normalize_path_str(&candidate.to_string_lossy());
	let r = normalize_path_str(&allowed_root.to_string_lossy());
	path_str_is_within(&c, &r)
}

fn path_str_is_within(candidate_norm: &str, root_norm: &str) -> bool {
	if candidate_norm == root_norm {
		return true;
	}
	let prefix = if root_norm.ends_with('/') {
		root_norm.to_owned()
	} else {
		format!("{root_norm}/")
	};
	candidate_norm.starts_with(&prefix)
}

fn build_physical_system_storage_json() -> Value {
	let sys = discover_system_storage_report();
	let sys_volumes: Vec<Value> = sys
		.entries
		.iter()
		.map(|d| {
			let backing = match d.backing {
				VolumeBackingKind::PhysicalLocal => "physical_local",
				VolumeBackingKind::SameDisk => "same_disk",
				VolumeBackingKind::CloudOrVirtualMount => "cloud_or_virtual_mount",
				VolumeBackingKind::VirtualDiskFile => "virtual_disk_file",
			};
			json!({
				"display_name": d.display_name(),
				"path": d.entry.path.to_string_lossy(),
				"backing": backing,
				"counted_in_physical_total": d.counted_in_physical_total,
				"total_bytes": d.entry.total_bytes,
				"used_bytes": d.entry.used_bytes,
				"free_bytes": d.entry.free_bytes,
				"filesystem": d.filesystem,
				"volume_identity": d.volume_identity,
				"volume_label": d.volume_label,
			})
		})
		.collect();
	json!({
		"physical_drive_count": sys.physical_drive_count,
		"virtual_mount_count": sys.virtual_mount_count,
		"vhdx_count": sys.vhdx_count,
		"physical_total_bytes": sys.physical_total_bytes,
		"physical_total_human": format_bytes(sys.physical_total_bytes),
		"physical_used_bytes": sys.physical_used_bytes,
		"physical_used_human": format_bytes(sys.physical_used_bytes),
		"physical_free_bytes": sys.physical_free_bytes,
		"physical_free_human": format_bytes(sys.physical_free_bytes),
		"vhdx_host_allocated_bytes": sys.vhdx_host_allocated_bytes,
		"volumes": sys_volumes,
	})
}

fn current_unix_secs() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
	use std::io::Cursor;

	use unstorage_core::ColdDataPolicy;

	use super::*;

	fn sample_workspace_tree() -> ArenaTree {
		let now = 1_800_000_000_i64;
		let mut tree = ArenaTree::with_capacity(24);
		tree.root_path = "C:/workspace/demo".to_owned();
		tree.scanned_at_unix_secs = now;
		let root = tree.add_node(NodeId::NONE, "demo", 0, 0, now, NodeFlags::IS_DIR);

		// Sensitive `.ssh` directory (children MUST be redacted in MCP responses!)
		let ssh = tree.add_node(root, ".ssh", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(ssh, "id_ed25519_secret_key", 4096, 40_000_000, now, NodeFlags::default());

		// Protected `.git` directory (MUST be rejected by `propose_cleanup_basket`!)
		let proj = tree.add_node(root, "repo", 0, 0, now, NodeFlags::IS_DIR);
		let git = tree.add_node(proj, ".git", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(git, "objects.pack", 25_000_000, 25_001_984, now, NodeFlags::default());

		// Regenerable Rust `target`
		tree.add_node(proj, "Cargo.toml", 512, 4096, now, NodeFlags::default());
		let target = tree.add_node(proj, "target", 0, 0, now, NodeFlags::IS_DIR);
		let debug = tree.add_node(target, "debug", 0, 0, now - 20 * 86_400, NodeFlags::IS_DIR);
		for part in [".fingerprint", ".cargo-lock"] {
			tree.add_node(
				debug,
				part,
				64,
				64,
				now - 20 * 86_400,
				if part == ".cargo-lock" {
					NodeFlags::default()
				} else {
					NodeFlags::IS_DIR
				},
			);
		}
		let deps = tree.add_node(debug, "deps", 0, 0, now - 20 * 86_400, NodeFlags::IS_DIR);
		tree.add_node(
			deps,
			"libdemo-0123456789abcdef.rlib",
			90_000_000,
			90_001_408,
			now - 20 * 86_400,
			NodeFlags::default(),
		);

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());
		tree
	}

	#[test]
	fn mcp_server_enforces_allow_root_redacts_ssh_and_blocks_git_proposals() {
		let mut server = McpServer::new(McpServerConfig {
			allowed_roots: vec![PathBuf::from("C:/workspace/demo")],
			preload_snapshots: Vec::new(),
			basket_proposal_out: None,
		})
		.unwrap();
		server.upsert_tree(sample_workspace_tree());

		// 1. Initialize & tools/list over stdio wire loop
		let input = concat!(
			r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
			"\n",
			r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
			"\n",
			r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
			"\n"
		);
		let mut output = Vec::new();
		server.serve_stdio(Cursor::new(input.as_bytes()), &mut output).unwrap();
		let lines: Vec<&str> = std::str::from_utf8(&output).unwrap().lines().collect();
		assert_eq!(lines.len(), 2, "notification must not emit a response frame");
		let list_resp: Value = serde_json::from_str(lines[1]).unwrap();
		assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), MCP_TOOLS.len());

		// 2. Sensitive `.ssh` child filename must NEVER appear in `query_top_consumers`
		let top_resp = server
			.handle_rpc_message(&json!({
				"jsonrpc": "2.0",
				"id": 3,
				"method": "tools/call",
				"params": {
					"name": "query_top_consumers",
					"arguments": { "path": "C:/workspace/demo", "depth": 4, "min_allocated_mb": 1.0 }
				}
			}))
			.unwrap();
		let top_text = top_resp["result"]["content"][0]["text"].as_str().unwrap();
		assert!(top_text.contains(".ssh"), "aggregate .ssh folder size should be visible");
		assert!(
			!top_text.contains("id_ed25519_secret_key"),
			"private key filename inside .ssh must be redacted!"
		);

		// 3. Outside `--allow-root` path must be rejected
		let escape_resp = server
			.handle_rpc_message(&json!({
				"jsonrpc": "2.0",
				"id": 4,
				"method": "tools/call",
				"params": {
					"name": "query_top_consumers",
					"arguments": { "path": "C:/Windows/System32" }
				}
			}))
			.unwrap();
		assert_eq!(escape_resp["result"]["isError"], Value::Bool(true));

		// 4. `propose_cleanup_basket` rejects `.git` while staging `target` with `proposed_by_mcp = true`
		let stage_resp = server
			.handle_rpc_message(&json!({
				"jsonrpc": "2.0",
				"id": 5,
				"method": "tools/call",
				"params": {
					"name": "propose_cleanup_basket",
					"arguments": {
						"candidates": [
							{ "path": "C:/workspace/demo/repo/.git", "action": "move_to_trash", "reason": "bad proposal" },
							{ "path": "C:/workspace/demo/repo", "reason": "whole project" },
							{ "path": "C:/workspace/demo", "reason": "everything" },
							{ "path": "C:/workspace/demo/repo/target", "action": "move_to_trash", "reason": "dormant Rust build cache" }
						]
					}
				}
			}))
			.unwrap();
		let structured = &stage_resp["result"]["structuredContent"];
		assert_eq!(structured["executed_destructive_operation"], Value::Bool(false));
		assert_eq!(structured["newly_staged"].as_array().unwrap().len(), 1);
		assert_eq!(structured["rejected"].as_array().unwrap().len(), 3);
		assert_eq!(server.total_pending_mcp_proposals(), 1);
	}
}

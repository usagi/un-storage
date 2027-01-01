//! Live disk preflight validator and non-permanent cleanup executor (`100% #![forbid(unsafe_code)]`).
//!
//! Safety Law:
//! - **Never exposed to `unstorage-mcp`** (MCP remains strictly Read-Only + Basket-Staging-Only).
//! - **Never falls back to permanent file deletion** (`remove_file` / `remove_dir_all`) when OS Trash / Recycle Bin
//!   is unavailable; failed items remain untouched in their original location and are reported honestly.
//! - Inspects every item completely first: one entry changed after the scan or one repository inside keeps the whole item.
//! - Detects same-volume archive moves (`0 B` free space gained), destination space shortfalls, `TOCTOU`
//!   post-snapshot file modifications, and symlink/junction swaps before moving a single byte.

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use unstorage_core::pick;
use unstorage_core::{
	ArenaTree, CUSTODY_DIR_NAME, CleanupBasket, NodeFlags, PlannedAction, TEMP_IDLE_SECS, foreign_in_selection, format_bytes, is_temp_name,
	plan::{PlanIssue, PlanIssueKind, PlanIssueSeverity, ValidatedCleanupPlan, ValidatedPlanItem, compute_relative_archive_subpath},
	say,
};

use crate::archive::{Moved, copy_and_verify};
use crate::custody::CustodyStore;
use crate::disposal::{Part, Seen, check_move, plan_disposal, remove_unit};
use crate::scanned::Scanned;
use crate::volumes::{query_volume_identity, query_volume_space};

/// Controls live disk preflight validation strictness.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreflightOptions {
	/// When `false` (default), blocks items whose own on-disk `mtime` is newer than `tree.scanned_at_unix_secs`.
	/// Execution always inspects the full contents again and keeps any item that changed after the scan.
	pub allow_modified_since_scan: bool,
}

/// Execution mode for [`execute_cleanup_plan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
	/// Performs zero filesystem mutations; returns projected dry-run results.
	DryRunOnly,
	/// Moves executable items to OS Trash / Recycle Bin or structure-preserving archive destination.
	ExecuteNonPermanent,
	/// Renames `MoveToTrash` items into seven-day custody on the same volume ([`CustodyStore`]). Items inside a WSL2
	/// disk go to that distribution's own Trash instead.
	HoldInCustody,
	/// GUI-confirmed direct deletion for `MoveToTrash` items (frees disk space immediately without hitting
	/// Recycle Bin size limits; never traverses symlinks/junctions, refuses OS/VCS/home roots, and skips
	/// active open lockfiles inside shared cache containers like `%TEMP%` or `DXCache`).
	/// `MoveToArchive` items still perform structure-preserving byte-verified archive moves.
	ExecuteDirectDelete,
}

/// Per-item factual outcome reported by [`execute_cleanup_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemOutcome {
	DryRunReady {
		source_path: PathBuf,
		projected_bytes: u64,
	},
	MovedToTrash {
		source_path: PathBuf,
		trash_info_path: Option<PathBuf>,
		bytes: u64,
		/// Entries that were left in place (in use, changed, or a repository).
		kept_count: usize,
	},
	HeldInCustody {
		source_path: PathBuf,
		bytes: u64,
		locked_skipped_count: usize,
		kept_count: usize,
	},
	DeletedDirectly {
		source_path: PathBuf,
		freed_bytes: u64,
		locked_skipped_count: usize,
		/// Entries of a shared cache container that were left in place (recently used, changed, or a repository).
		kept_count: usize,
	},
	MovedToArchive {
		source_path: PathBuf,
		destination_path: PathBuf,
		bytes: u64,
		/// Originals that stayed although they were copied: in use, or changed after the copy.
		left_count: usize,
	},
	VhdxCompacted {
		vhdx_path: PathBuf,
		before_bytes: u64,
		after_bytes: u64,
		reclaimed_bytes: u64,
	},
	ManualVhdxCompactionRequired {
		vhdx_path: PathBuf,
		projected_slack_bytes: u64,
	},
	SkippedBlocked {
		source_path: PathBuf,
		reason: String,
	},
	/// Operation failed; target remains untouched at `source_path`.
	FailedUntouched {
		source_path: PathBuf,
		error: String,
	},
}

/// Honest post-execution summary ("N items moved, M items untouched at original path").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionSummary {
	pub mode: ExecutionMode,
	pub succeeded_count: usize,
	pub skipped_blocked_count: usize,
	pub failed_untouched_count: usize,
	pub trash_moved_bytes: u64,
	pub held_bytes: u64,
	pub direct_freed_bytes: u64,
	pub archive_moved_bytes: u64,
	pub outcomes: Vec<ItemOutcome>,
}

/// Validates all user-adopted items in `basket` against live disk state, volume identities, and destination free space.
#[must_use]
pub fn preflight_cleanup_basket(tree: &ArenaTree, basket: &CleanupBasket, options: PreflightOptions) -> ValidatedCleanupPlan {
	preflight(tree, basket, &ChangeCheck::Snapshot(options))
}

/// Matches individual files against the live scan. Folder actions may keep changed children
/// and operate on the rest, so contents are checked during execution.
#[must_use]
pub fn preflight_live_basket(tree: &ArenaTree, basket: &CleanupBasket) -> ValidatedCleanupPlan {
	preflight(tree, basket, &ChangeCheck::LiveFiles)
}

enum ChangeCheck {
	Snapshot(PreflightOptions),
	LiveFiles,
}

#[allow(clippy::too_many_lines)]
fn preflight(tree: &ArenaTree, basket: &CleanupBasket, check: &ChangeCheck) -> ValidatedCleanupPlan {
	let adopted = basket.items();
	let mut archive_demands: HashMap<String, u64> = HashMap::new();
	let rules = unstorage_core::protection::Protection::load();
	let mut preliminary: Vec<ValidatedPlanItem> = Vec::with_capacity(adopted.len());

	for cand in basket.outermost(tree) {
		let idx = cand.node.0 as usize;
		let src_str = tree.node_path(cand.node);
		let rel_str = compute_relative_archive_subpath(&tree.root_path, &src_str);
		let is_dir = tree.flags.get(idx).is_some_and(|f| f.contains(NodeFlags::IS_DIR));
		let mut issues = Vec::new();

		if let Err(message) = check_user_rules(&rules, Path::new(&src_str), &cand.action, &rel_str) {
			issues.push(PlanIssue {
				severity: PlanIssueSeverity::Blocker,
				kind: PlanIssueKind::ProtectedSubtree,
				message,
			});
		}
		if tree.flags.get(idx).is_some_and(|f| f.covers_managed_data()) {
			issues.push(PlanIssue {
				severity: PlanIssueSeverity::Blocker,
				kind: PlanIssueKind::ProtectedSubtree,
				message: say!(
					"アプリの管理領域や保護対象のファイルを含むため残します。",
					"Kept because the selection includes managed or protected data."
				),
			});
		}
		if tree.is_protected_or_inside_protected(cand.node) {
			issues.push(PlanIssue {
				severity: PlanIssueSeverity::Blocker,
				kind: PlanIssueKind::ProtectedSubtree,
				message: say!(
					"保護されたシステム領域か、バージョン管理 (.git) の中のため変更できません。",
					"Protected system or VCS (.git) subtree cannot be modified."
				),
			});
		}

		if !tree.is_virtual_guest_node(cand.node)
			&& !matches!(cand.action, PlannedAction::CompactVhdxSlack)
			&& let Err(message) = refuse_protected_path(Path::new(&src_str))
		{
			issues.push(PlanIssue {
				severity: PlanIssueSeverity::Blocker,
				kind: PlanIssueKind::ProtectedSubtree,
				message,
			});
		}

		if matches!(cand.action, PlannedAction::MoveToTrash) {
			let foreign = foreign_in_selection(tree, cand.node);
			if !foreign.is_empty() {
				let bytes = foreign
					.iter()
					.fold(0_u64, |sum, n| sum.saturating_add(tree.allocated_bytes[n.0 as usize]));
				issues.push(PlanIssue {
					severity: PlanIssueSeverity::Blocker,
					kind: PlanIssueKind::ContainsForeignFiles { bytes },
					message: say!(
						"生成物と確認できない項目（{}）があります。例：{}。まとめては消せません。",
						"Unverified build items ({}), including {}. Cannot remove the folder as a whole.",
						format_bytes(bytes),
						tree.node_path(foreign[0])
					),
				});
			}
		}

		if src_str.ends_with("[vhdx-unreclaimed-slack]") || matches!(cand.action, PlannedAction::CompactVhdxSlack) {
			if let Some(vhdx_file) = resolve_vhdx_host_path(&src_str, &tree.root_path) {
				if !matches!(cand.action, PlannedAction::CompactVhdxSlack) {
					issues.push(PlanIssue {
						severity: PlanIssueSeverity::Blocker,
						kind: PlanIssueKind::VirtualGuestPathNotDirectlyMovable,
						message: say!(
							"VHDX の未回収余白はファイル移動ではなく仮想ディスク圧縮（VHDX シュリンク）で回収します。",
							"Unused space in a virtual disk comes back by compacting the disk, not by moving files."
						),
					});
				} else if fs::symlink_metadata(&vhdx_file).is_err() {
					issues.push(PlanIssue {
						severity: PlanIssueSeverity::Warning,
						kind: PlanIssueKind::MissingOnDisk,
						message: say!("もうディスク上にありません。", "Path no longer exists on disk."),
					});
				}
			} else {
				issues.push(PlanIssue {
					severity: PlanIssueSeverity::Blocker,
					kind: PlanIssueKind::VirtualGuestPathNotDirectlyMovable,
					message: say!(
						"圧縮対象の .vhdx ファイルパスを特定できませんでした。",
						"The .vhdx file to compact could not be found."
					),
				});
			}
		} else if let Some((vhdx_host_path, guest_path)) = parse_wsl_virtual_target(&src_str, &tree.root_path) {
			if let Err(msg) = validate_wsl_guest_delete_path(&guest_path) {
				issues.push(PlanIssue {
					severity: PlanIssueSeverity::Blocker,
					kind: PlanIssueKind::ProtectedSubtree,
					message: msg,
				});
			} else if wsl_temp_around(&guest_path).is_some()
				&& tree.mtime_unix_secs[cand.node.0 as usize] >= tree.scanned_at_unix_secs - TEMP_IDLE_SECS
			{
				issues.push(PlanIssue {
					severity: PlanIssueSeverity::Blocker,
					kind: PlanIssueKind::ProtectedSubtree,
					message: say!(
						"7日以内に使われた一時ファイルが中にあるため残します。",
						"It stays because temporary files in it were used within the last 7 days."
					),
				});
			} else if let Err(msg) = resolve_wsl_distro_for_vhdx(&vhdx_host_path) {
				issues.push(PlanIssue {
					severity: PlanIssueSeverity::Blocker,
					kind: PlanIssueKind::VirtualGuestPathNotDirectlyMovable,
					message: msg,
				});
			} else if let PlannedAction::MoveToArchive { destination_root } = &cand.action {
				let dst_path = Path::new(destination_root);
				if let (Some(src_vol), Some(dst_vol)) = (query_volume_identity(&vhdx_host_path), query_volume_identity(dst_path))
					&& src_vol.eq_ignore_ascii_case(&dst_vol)
				{
					issues.push(PlanIssue {
						severity: PlanIssueSeverity::Blocker,
						kind: PlanIssueKind::SameVolumeArchiveZeroGain { volume_identity: src_vol },
						message: say!(
							"移動先が仮想ディスク (.vhdx) と同じドライブのため、空きは増えません。",
							"Archive destination is on the same physical volume as the VHDX image (0 B net free space gained)."
						),
					});
				}
				let entry = archive_demands.entry(destination_root.clone()).or_default();
				*entry = entry.saturating_add(tree.logical_bytes[idx].max(cand.reclaimable_bytes));
			}
		} else if src_str.contains("::/") || src_str.contains("[rootfs]") || tree.is_virtual_guest_node(cand.node) {
			issues.push(PlanIssue {
				severity: PlanIssueSeverity::Blocker,
				kind: PlanIssueKind::VirtualGuestPathNotDirectlyMovable,
				message: say!(
					"仮想ディスク内部のパスを特定できなかったためスキップします。",
					"The path inside the virtual disk could not be determined, so it is skipped."
				),
			});
		} else {
			let src_path = Path::new(&src_str);
			match fs::symlink_metadata(src_path) {
				Err(_) => {
					issues.push(PlanIssue {
						severity: PlanIssueSeverity::Warning,
						kind: PlanIssueKind::MissingOnDisk,
						message: say!("もうディスク上にありません。", "Path no longer exists on disk."),
					});
				}
				Ok(meta) => {
					if is_symlink_or_reparse(&meta) {
						issues.push(PlanIssue {
							severity: PlanIssueSeverity::Blocker,
							kind: PlanIssueKind::UnexpectedReparsePoint,
							message: say!(
								"リンクのため、中をたどらずに残します。",
								"Target is a symbolic link or reparse junction on disk; refusing traversal."
							),
						});
					}
					let disk_mtime = extract_mtime_secs(&meta);
					let recent = tree.scanned_at_unix_secs > 0 && disk_mtime >= tree.scanned_at_unix_secs;
					let changed = match check {
						ChangeCheck::Snapshot(options) => !options.allow_modified_since_scan && recent,
						ChangeCheck::LiveFiles => {
							!is_dir
								&& !tree.first_child[idx].is_some()
								&& !is_symlink_or_reparse(&meta)
								&& (recent || !Scanned::of(tree, cand.node).holds(src_path, &meta, false))
						}
					};
					if changed {
						issues.push(PlanIssue {
							severity: PlanIssueSeverity::Blocker,
							kind: PlanIssueKind::ModifiedSinceSnapshot {
								scanned_at_unix_secs: tree.scanned_at_unix_secs,
								current_mtime_unix_secs: disk_mtime,
							},
							message: say!(
								"走査の後に変わっています。もう一度走査してください。",
								"Target was modified after snapshot scan; rescan before cleanup."
							),
						});
					}

					if let PlannedAction::MoveToArchive { destination_root } = &cand.action {
						let dst_path = Path::new(destination_root);
						if let (Some(src_vol), Some(dst_vol)) = (query_volume_identity(src_path), query_volume_identity(dst_path))
							&& src_vol.eq_ignore_ascii_case(&dst_vol)
						{
							issues.push(PlanIssue {
								severity: PlanIssueSeverity::Blocker,
								kind: PlanIssueKind::SameVolumeArchiveZeroGain { volume_identity: src_vol },
								message: say!(
									"移動先が同じドライブのため、空きは増えません。",
									"Archive destination is on the same physical volume (0 B net free space gained)."
								),
							});
						}
						let entry = archive_demands.entry(destination_root.clone()).or_default();
						*entry = entry.saturating_add(tree.logical_bytes[idx].max(cand.reclaimable_bytes));
					}
				}
			}
		}

		preliminary.push(ValidatedPlanItem {
			archive_volume: None,
			node: cand.node,
			source_path: src_str,
			relative_path: rel_str,
			is_dir,
			needs_live_check: unstorage_core::needs_live_check(tree, cand.node),
			action: cand.action.clone(),
			projected_bytes: cand.reclaimable_bytes,
			proposed_by_mcp: cand.proposed_by_mcp,
			reason: cand.reason.clone(),
			issues,
		});
	}

	// Second pass: check cumulative archive demand against each destination volume's actual free space
	let volumes: HashMap<_, _> = archive_demands
		.keys()
		.map(|root| (root, query_volume_identity(Path::new(root))))
		.collect();
	let mut totals = HashMap::new();
	for (root, &bytes) in &archive_demands {
		if let Some(volume) = &volumes[root] {
			let sum = totals.entry(volume).or_insert(0u64);
			*sum = sum.saturating_add(bytes);
		}
	}
	for item in &mut preliminary {
		if let PlannedAction::MoveToArchive { destination_root } = &item.action {
			item.archive_volume = volumes.get(destination_root).cloned().flatten();
		}
	}
	for dest_root in archive_demands.keys() {
		let required = volumes[dest_root].as_ref().map_or(u64::MAX, |v| totals[v]);
		let avail = volumes[dest_root]
			.as_ref()
			.and_then(|_| query_volume_space(Path::new(dest_root)))
			.map(|(_, free)| free);
		if avail.is_none_or(|free| free < required) {
			for item in &mut preliminary {
				if let PlannedAction::MoveToArchive { destination_root } = &item.action
					&& destination_root == dest_root
				{
					let Some(free_bytes) = avail else {
						item.issues.push(PlanIssue {
							severity: PlanIssueSeverity::Blocker,
							kind: PlanIssueKind::DestinationUnavailable,
							message: say!("退避先の空き容量を確認できません。", "Cannot verify available archive space."),
						});
						continue;
					};
					item.issues.push(PlanIssue {
						severity: PlanIssueSeverity::Blocker,
						kind: PlanIssueKind::InsufficientDestinationSpace {
							destination_root: dest_root.clone(),
							required_bytes: required,
							available_bytes: free_bytes,
						},
						message: say!(
							"移動先 `{dest_root}` の空きが足りません（空き {free_bytes} B、必要 {required} B）。",
							"Archive destination `{dest_root}` has {free_bytes} B free, less than required {required} B."
						),
					});
				}
			}
		}
	}

	let mut exec_immediate = 0_u64;
	let mut exec_trash = 0_u64;
	let mut blocked_count = 0_usize;
	let mut missing_count = 0_usize;

	for item in &preliminary {
		if item.issues.iter().any(|i| matches!(i.kind, PlanIssueKind::MissingOnDisk)) {
			missing_count += 1;
		} else if !item.is_executable() {
			blocked_count += 1;
		} else {
			match &item.action {
				PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds => exec_trash = exec_trash.saturating_add(item.projected_bytes),
				PlannedAction::MoveToArchive { .. } | PlannedAction::CompactVhdxSlack => {
					exec_immediate = exec_immediate.saturating_add(item.projected_bytes);
				}
			}
		}
	}

	ValidatedCleanupPlan {
		root_path: tree.root_path.clone(),
		scanned_at_unix_secs: tree.scanned_at_unix_secs,
		items: preliminary,
		executable_immediate_freed_bytes: exec_immediate,
		executable_trash_bytes: exec_trash,
		blocked_item_count: blocked_count,
		missing_item_count: missing_count,
		unconfirmed_mcp_proposal_count: basket.mcp_proposals().len(),
	}
}

/// Executes (or dry-runs) a [`ValidatedCleanupPlan`] without ever falling back to permanent deletion.
///
/// `tree` is the scan the plan was made from. Whatever is not as it was then stays.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn execute_cleanup_plan(plan: &ValidatedCleanupPlan, tree: &ArenaTree, mode: ExecutionMode) -> ExecutionSummary {
	execute_cleanup_plan_inner(plan, tree, mode, true)
}

/// Executes a [`ValidatedCleanupPlan`] without running post-batch `fstrim /` on WSL2 distros.
/// Call [`trim_wsl_distro`] once per unique touched distro after all items in a batch finish.
#[must_use]
pub fn execute_cleanup_plan_deferred_trim(plan: &ValidatedCleanupPlan, tree: &ArenaTree, mode: ExecutionMode) -> ExecutionSummary {
	execute_cleanup_plan_inner(plan, tree, mode, false)
}

fn check_user_rules(
	rules: &unstorage_core::protection::Protection,
	src: &Path,
	action: &PlannedAction,
	relative: &str,
) -> Result<(), String> {
	let moving = if let PlannedAction::MoveToArchive { destination_root } = action {
		if rules.blocks(&Path::new(destination_root).join(relative), true) {
			return Err(say!("退避先が保護されています。", "Archive destination protected."));
		}
		true
	} else {
		false
	};
	if rules.blocks(src, moving) {
		return Err(say!("保護設定のため変更できません。", "Blocked by protection settings."));
	}
	Ok(())
}
#[allow(clippy::too_many_lines)]
fn execute_cleanup_plan_inner(plan: &ValidatedCleanupPlan, tree: &ArenaTree, mode: ExecutionMode, auto_trim_wsl: bool) -> ExecutionSummary {
	let mut succeeded_count = 0_usize;
	let mut skipped_blocked_count = 0_usize;
	let mut failed_untouched_count = 0_usize;
	let mut trash_moved_bytes = 0_u64;
	let mut held_bytes = 0_u64;
	let mut direct_freed_bytes = 0_u64;
	let mut archive_moved_bytes = 0_u64;
	let mut outcomes = Vec::with_capacity(plan.items.len());
	let mut deferred_vhdx_compactions: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
	let mut touched_wsl_distros: std::collections::HashSet<String> = std::collections::HashSet::new();

	for item in &plan.items {
		let src_path = PathBuf::from(&item.source_path);
		if let Err(reason) = check_user_rules(
			&unstorage_core::protection::Protection::load(),
			&src_path,
			&item.action,
			&item.relative_path,
		) {
			skipped_blocked_count += 1;
			outcomes.push(ItemOutcome::SkippedBlocked {
				source_path: src_path,
				reason,
			});
			continue;
		}
		if !item.is_executable() {
			skipped_blocked_count += 1;
			let why = item.issues.iter().map(|i| i.message.as_str()).collect::<Vec<_>>().join("; ");
			outcomes.push(ItemOutcome::SkippedBlocked {
				source_path: src_path,
				reason: why,
			});
			continue;
		}

		if let PlannedAction::MoveToArchive { destination_root } = &item.action
			&& (item.archive_volume.is_none() || query_volume_identity(Path::new(destination_root)) != item.archive_volume)
		{
			failed_untouched_count += 1;
			outcomes.push(ItemOutcome::FailedUntouched {
				source_path: src_path,
				error: say!("退避先のドライブを再確認してください。", "Check the archive volume again."),
			});
			continue;
		}
		if mode == ExecutionMode::DryRunOnly {
			succeeded_count += 1;
			outcomes.push(ItemOutcome::DryRunReady {
				source_path: src_path,
				projected_bytes: item.projected_bytes,
			});
			continue;
		}

		if matches!(item.action, PlannedAction::CompactVhdxSlack) {
			if let Some(vhdx_host) = resolve_vhdx_host_path(&item.source_path, &plan.root_path) {
				deferred_vhdx_compactions.push((src_path, vhdx_host, item.projected_bytes));
			} else {
				failed_untouched_count += 1;
				outcomes.push(ItemOutcome::FailedUntouched {
					source_path: src_path,
					error: say!(
						"圧縮対象の .vhdx ファイルパスを解決できませんでした",
						"the .vhdx file to compact could not be found"
					),
				});
			}
			continue;
		}

		if let Some((vhdx_host_path, guest_path)) = parse_wsl_virtual_target(&item.source_path, &plan.root_path) {
			let res: Result<(), String> = (|| {
				let distro = resolve_wsl_distro_for_vhdx(&vhdx_host_path)?;
				match &item.action {
					PlannedAction::MoveToTrash if mode == ExecutionMode::ExecuteDirectDelete => {
						let (left, left_bytes) = delete_wsl_guest_path_guarded(&distro, &guest_path, plan.scanned_at_unix_secs)?;
						let freed = item.projected_bytes.saturating_sub(left_bytes);
						touched_wsl_distros.insert(distro.clone());
						succeeded_count += 1;
						direct_freed_bytes = direct_freed_bytes.saturating_add(freed);
						outcomes.push(ItemOutcome::DeletedDirectly {
							source_path: src_path.clone(),
							freed_bytes: freed,
							locked_skipped_count: left,
							kept_count: 0,
						});
					}
					PlannedAction::MoveToTrash => {
						trash_wsl_guest_path_guarded(&distro, &guest_path, plan.scanned_at_unix_secs)?;
						succeeded_count += 1;
						trash_moved_bytes = trash_moved_bytes.saturating_add(item.projected_bytes);
						outcomes.push(ItemOutcome::MovedToTrash {
							source_path: src_path.clone(),
							trash_info_path: None,
							bytes: item.projected_bytes,
							kept_count: 0,
						});
					}
					PlannedAction::MoveToArchive { destination_root } => {
						let clean_rel = guest_path.trim_start_matches('/').replace('/', std::path::MAIN_SEPARATOR_STR);
						let unc_src = PathBuf::from(format!(r"\\wsl.localhost\{distro}\{clean_rel}"));
						let dst_path = Path::new(destination_root).join("WSL2").join(&distro).join(&clean_rel);
						// Noted before the last look at the dates, so whatever comes later is on neither side.
						let checked = Seen::look(&unc_src).ok_or_else(|| {
							say!(
								"`{guest_path}` の中に読めない物があるため残しました",
								"kept because something in `{guest_path}` cannot be read"
							)
						})?;
						let moved = {
							let _builds_wait = hold_wsl_guest_path(&distro, &guest_path, plan.scanned_at_unix_secs)?;
							move_wsl_unc_to_archive(&unc_src, &dst_path, &guest_path, &checked)?
						};
						let (left_count, bytes) = (moved.left_count, moved.bytes.min(item.projected_bytes));
						succeeded_count += 1;
						archive_moved_bytes = archive_moved_bytes.saturating_add(bytes);
						outcomes.push(ItemOutcome::MovedToArchive {
							source_path: src_path.clone(),
							destination_path: dst_path,
							bytes,
							left_count,
						});
					}
					PlannedAction::RemoveOldBuilds => {
						return Err(say!(
							"WSL の中の古い版は、まだ見分けられません",
							"old versions inside WSL cannot be told apart yet"
						));
					}
					PlannedAction::CompactVhdxSlack => {
						skipped_blocked_count += 1;
						outcomes.push(ItemOutcome::ManualVhdxCompactionRequired {
							vhdx_path: vhdx_host_path,
							projected_slack_bytes: item.projected_bytes,
						});
					}
				}
				Ok(())
			})();
			if let Err(err) = res {
				failed_untouched_count += 1;
				outcomes.push(ItemOutcome::FailedUntouched {
					source_path: src_path,
					error: err,
				});
			}
			continue;
		}

		let scanned = Scanned::of(tree, item.node);
		if !scanned.is_of(&src_path) {
			failed_untouched_count += 1;
			outcomes.push(ItemOutcome::FailedUntouched {
				source_path: src_path,
				error: crate::disposal::no_scan_time(),
			});
			continue;
		}
		let part = if matches!(item.action, PlannedAction::RemoveOldBuilds) {
			Part::OldBuilds
		} else {
			Part::Whole
		};
		match &item.action {
			PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds if mode == ExecutionMode::ExecuteDirectDelete => {
				match delete_part(&src_path, &scanned, part) {
					Ok(done) => {
						succeeded_count += 1;
						// A compressed file or one of several names of a file frees less than its length.
						let freed = done.bytes.min(item.projected_bytes);
						direct_freed_bytes = direct_freed_bytes.saturating_add(freed);
						outcomes.push(ItemOutcome::DeletedDirectly {
							source_path: src_path,
							freed_bytes: freed,
							locked_skipped_count: done.locked_count,
							kept_count: done.kept_count,
						});
					}
					Err(err) => {
						failed_untouched_count += 1;
						outcomes.push(ItemOutcome::FailedUntouched {
							source_path: src_path,
							error: err,
						});
					}
				}
			}
			PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds if mode == ExecutionMode::HoldInCustody => {
				let held = CustodyStore::for_user()
					.ok_or_else(|| {
						say!(
							"預かり場所を決められないため、動かしていません",
							"there is no place for custody, so nothing was moved"
						)
					})
					.and_then(|store| store.hold_part(&src_path, &scanned, part));
				match held {
					Ok(done) => {
						succeeded_count += 1;
						held_bytes = held_bytes.saturating_add(done.entry.bytes);
						outcomes.push(ItemOutcome::HeldInCustody {
							source_path: src_path,
							bytes: done.entry.bytes,
							locked_skipped_count: done.locked_count,
							kept_count: done.kept_count,
						});
					}
					Err(err) => {
						failed_untouched_count += 1;
						outcomes.push(ItemOutcome::FailedUntouched {
							source_path: src_path,
							error: err,
						});
					}
				}
			}
			PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds => match trash_part(&src_path, &scanned, part) {
				Ok(done) => {
					succeeded_count += 1;
					trash_moved_bytes = trash_moved_bytes.saturating_add(done.bytes);
					outcomes.push(ItemOutcome::MovedToTrash {
						source_path: src_path,
						trash_info_path: done.trash_info_path,
						bytes: done.bytes,
						kept_count: done.kept_count + done.locked_count,
					});
				}
				Err(err) => {
					failed_untouched_count += 1;
					outcomes.push(ItemOutcome::FailedUntouched {
						source_path: src_path,
						error: err,
					});
				}
			},
			PlannedAction::MoveToArchive { destination_root } => {
				let dst_path = Path::new(destination_root).join(&item.relative_path);
				let moved = refuse_protected_path(&src_path)
					.and_then(|()| check_move(&src_path, &scanned))
					.and_then(|(_building_waits, checked)| move_path_to_archive(&src_path, &dst_path, &checked));
				match moved {
					Ok(moved) => {
						let bytes = moved.bytes.min(item.projected_bytes);
						let left_count = moved.left_count;
						succeeded_count += 1;
						archive_moved_bytes = archive_moved_bytes.saturating_add(bytes);
						outcomes.push(ItemOutcome::MovedToArchive {
							source_path: src_path,
							destination_path: dst_path,
							bytes,
							left_count,
						});
					}
					Err(err) => {
						failed_untouched_count += 1;
						outcomes.push(ItemOutcome::FailedUntouched {
							source_path: src_path,
							error: err,
						});
					}
				}
			}
			PlannedAction::CompactVhdxSlack => {
				if let Some(vhdx_host) = resolve_vhdx_host_path(&item.source_path, &plan.root_path) {
					deferred_vhdx_compactions.push((src_path, vhdx_host, item.projected_bytes));
				}
			}
		}
	}

	// Execute all deferred `.vhdx` compactions ONCE per unique `.vhdx` host file AFTER any WSL guest file deletions!
	let mut compacted_results: HashMap<String, Result<VhdxCompactOutcome, String>> = HashMap::new();
	let mut compacted_distros: std::collections::HashSet<String> = std::collections::HashSet::new();
	for (src_path, vhdx_host, _projected) in deferred_vhdx_compactions {
		let key = vhdx_host.to_string_lossy().to_ascii_lowercase();
		let is_first = !compacted_results.contains_key(&key);
		let res = compacted_results
			.entry(key)
			.or_insert_with(|| compact_vhdx_file(&vhdx_host))
			.clone();
		match res {
			Ok(rep) => {
				if let Some(d_name) = rep.distro {
					compacted_distros.insert(d_name);
				}
				succeeded_count += 1;
				let gained = if is_first { rep.reclaimed_bytes } else { 0 };
				direct_freed_bytes = direct_freed_bytes.saturating_add(gained);
				outcomes.push(ItemOutcome::VhdxCompacted {
					vhdx_path: src_path,
					before_bytes: rep.before_bytes,
					after_bytes: rep.after_bytes,
					reclaimed_bytes: gained,
				});
			}
			Err(err) => {
				failed_untouched_count += 1;
				outcomes.push(ItemOutcome::FailedUntouched {
					source_path: src_path,
					error: err,
				});
			}
		}
	}

	// Run best-effort `fstrim /` ONCE per unique WSL2 distro whose files were deleted without a full VHDX compaction.
	if auto_trim_wsl {
		for distro in touched_wsl_distros {
			if !compacted_distros.contains(&distro) {
				trim_wsl_distro(&distro);
			}
		}
	}

	ExecutionSummary {
		mode,
		succeeded_count,
		skipped_blocked_count,
		failed_untouched_count,
		trash_moved_bytes,
		held_bytes,
		direct_freed_bytes,
		archive_moved_bytes,
		outcomes,
	}
}

/// Measures the current total byte size of user items inside the OS Recycle Bin / Trash for `drive_or_root`
/// (excluding tiny `desktop.ini` metadata files).
#[must_use]
pub fn measure_recycle_bin_bytes(drive_or_root: &Path) -> Option<u64> {
	#[cfg(windows)]
	{
		let raw = drive_or_root.to_string_lossy();
		let trimmed = raw.trim_start_matches(r"\\?\");
		let mut chars = trimmed.chars();
		let letter = chars.next().filter(char::is_ascii_alphabetic)?;
		if chars.next() != Some(':') {
			return None;
		}
		let bin_root = PathBuf::from(format!(r"{}:\$Recycle.Bin", letter.to_ascii_uppercase()));
		if !bin_root.is_dir() {
			return Some(0);
		}
		Some(sum_dir_bytes_skipping_desktop_ini(&bin_root))
	}
	#[cfg(not(windows))]
	{
		let _ = drive_or_root;
		let home_trash = std::env::var_os("XDG_DATA_HOME")
			.map(|x| PathBuf::from(x).join("Trash").join("files"))
			.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share").join("Trash").join("files")))?;
		if !home_trash.is_dir() {
			return Some(0);
		}
		Some(sum_dir_bytes_skipping_desktop_ini(&home_trash))
	}
}

fn sum_dir_bytes_skipping_desktop_ini(dir: &Path) -> u64 {
	let Ok(entries) = fs::read_dir(dir) else {
		return 0;
	};
	let mut total = 0_u64;
	for e in entries.flatten() {
		let p = e.path();
		let Ok(m) = fs::symlink_metadata(&p) else {
			continue;
		};
		if is_symlink_or_reparse(&m) {
			continue;
		}
		if m.is_dir() {
			total = total.saturating_add(sum_dir_bytes_skipping_desktop_ini(&p));
		} else if !e.file_name().to_string_lossy().eq_ignore_ascii_case("desktop.ini") {
			total = total.saturating_add(m.len());
		}
	}
	total
}

/// Empties the OS Recycle Bin (on Windows, for the volume containing `drive_or_root`) or user `FreeDesktop` Trash (on Unix),
/// tolerating small open pseudo-unlink lockfiles (e.g. `.msys*`) and returning the remaining unfreed bytes inside the bin.
///
/// Never exposed to `unstorage-mcp`; strictly invoked only after explicit user confirmation in the desktop GUI.
///
/// # Errors
/// Returns a descriptive error string only if `drive_or_root` is invalid or nothing could be emptied.
pub fn empty_system_recycle_bin(drive_or_root: &Path) -> Result<u64, String> {
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		use std::process::Command;
		const CREATE_NO_WINDOW: u32 = 0x0800_0000;

		let raw = drive_or_root.to_string_lossy();
		let trimmed = raw.trim_start_matches(r"\\?\");
		let mut chars = trimmed.chars();
		let Some(letter) = chars.next().filter(char::is_ascii_alphabetic) else {
			return Err(format!("could not determine drive letter from `{}`", drive_or_root.display()));
		};
		if chars.next() != Some(':') {
			return Err(format!("expected drive path (e.g. C:\\), got `{}`", drive_or_root.display()));
		}
		let upper = letter.to_ascii_uppercase();
		let bin_root = PathBuf::from(format!(r"{upper}:\$Recycle.Bin"));
		if unstorage_core::protection::Protection::load().blocks(&bin_root, false) {
			return Err(say!(
				"保護設定のためごみ箱を空にできません。",
				"Recycle Bin protected by your settings."
			));
		}
		let before_bytes = sum_dir_bytes_skipping_desktop_ini(&bin_root);

		// Use `-ErrorAction SilentlyContinue` so 1 open lockfile (such as an active MSYS2 `.msys*` handle)
		// never aborts or masks a successful multi-GiB Recycle Bin empty!
		let script = format!("Clear-RecycleBin -DriveLetter {upper} -Force -ErrorAction SilentlyContinue");
		let _ = Command::new("powershell")
			.args(["-NoProfile", "-NonInteractive", "-Command", &script])
			.creation_flags(CREATE_NO_WINDOW)
			.output();

		let after_bytes = sum_dir_bytes_skipping_desktop_ini(&bin_root);
		if before_bytes > (16 << 20) && after_bytes >= before_bytes {
			return Err(say!(
				"{upper}: ドライブのごみ箱を空にできませんでした。使用中か、ほかの利用者の物です",
				"The Recycle Bin of {upper}: could not be emptied. It is in use or belongs to another user"
			));
		}
		Ok(after_bytes)
	}
	#[cfg(not(windows))]
	{
		let _ = drive_or_root;
		let home_trash = if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
			xdg.join("Trash")
		} else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
			home.join(".local").join("share").join("Trash")
		} else {
			return Err(pick(
				"ごみ箱の場所が分かりません（XDG_DATA_HOME も HOME もありません）",
				"the Trash cannot be found: neither XDG_DATA_HOME nor HOME is set",
			)
			.to_owned());
		};
		for sub in ["files", "info"] {
			let dir = home_trash.join(sub);
			if dir.is_dir() {
				for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
					// What cannot be read completely stays.
					if let Some(seen) = Seen::look(&entry.path()) {
						let _ = remove_unit(&entry.path(), &seen);
					}
				}
			}
		}
		Ok(sum_dir_bytes_skipping_desktop_ini(&home_trash.join("files")))
	}
}

/// Parses a virtual WSL2 `.vhdx` node path into `(vhdx_host_path, linux_guest_path)`.
#[must_use]
pub fn parse_wsl_virtual_target(source_path: &str, tree_root_path: &str) -> Option<(PathBuf, String)> {
	let norm = source_path.replace('\\', "/");
	let (vhdx_str, guest_rel) = if let Some((lhs, rhs)) = norm.split_once("/[rootfs]/") {
		(lhs, rhs)
	} else if let Some((lhs, rhs)) = norm.split_once("::/") {
		(lhs, rhs)
	} else {
		return None;
	};
	if guest_rel.is_empty() || guest_rel.starts_with('[') {
		return None;
	}
	let vhdx_host = if vhdx_str.is_empty() {
		PathBuf::from(tree_root_path)
	} else {
		PathBuf::from(vhdx_str.replace('/', std::path::MAIN_SEPARATOR_STR))
	};
	let guest_path = format!("/{}", guest_rel.trim_start_matches('/'));
	Some((vhdx_host, guest_path))
}

/// Validates that a Linux guest path inside WSL2 is safe for user-confirmed cleanup
/// (blocks `/`, `/bin`, `/etc`, `/usr`, `/var`, `/mnt/*` host automounts, `/home/<user>` roots, and `.git`).
///
/// # Errors
/// Returns a descriptive reason if `guest_path` points to a protected Linux/host/VCS boundary.
pub fn validate_wsl_guest_delete_path(guest_path: &str) -> Result<(), String> {
	if !guest_path.starts_with('/') || guest_path.contains(['\0', '\n', '\r']) {
		return Err(say!(
			"WSL の中のパスとして正しくありません（`{guest_path}`）",
			"invalid WSL guest path `{guest_path}`"
		));
	}
	let segs: Vec<&str> = guest_path.split('/').filter(|s| !s.is_empty()).collect();
	if segs.is_empty() {
		return Err(say!("WSL の `/` そのものは片付けられません", "refusing cleanup on WSL `/` root"));
	}
	if segs.iter().any(|&s| matches!(s, "." | ".." | ".git" | ".svn" | ".hg")) {
		return Err(say!(
			"バージョン管理の中か、相対パスのため残しました（`{guest_path}`）",
			"refusing cleanup on protected VCS or relative WSL path `{guest_path}`"
		));
	}
	let top = segs[0];
	if matches!(
		top,
		"bin"
			| "boot"
			| "dev"
			| "etc"
			| "init"
			| "lib"
			| "lib32"
			| "lib64"
			| "libx32"
			| "lost+found"
			| "mnt"
			| "proc"
			| "run"
			| "sbin"
			| "snap"
			| "sys"
			| "usr"
			| "var"
			| "wsl"
	) {
		return Err(say!(
			"Linux のシステム領域のため残しました（`{guest_path}`）",
			"refusing cleanup inside protected Linux system/mount path `{guest_path}`"
		));
	}
	if segs.len() < 2 {
		return Err(say!(
			"WSL の最上位のフォルダーのため残しました（`{guest_path}`）",
			"refusing cleanup on top-level WSL directory `{guest_path}`"
		));
	}
	if top == "home" && segs.len() <= 2 {
		return Err(say!(
			"WSL の利用者フォルダーそのもののため残しました（`{guest_path}`）",
			"refusing cleanup on WSL user home root `{guest_path}`"
		));
	}
	Ok(())
}

/// The folder inside WSL2 that has to be idle for seven days before `guest_path` may go. `None` when nothing around it
/// is meant for temporary files. A folder in `/tmp` stays in one piece, whichever part of it was picked.
fn wsl_temp_around(guest_path: &str) -> Option<String> {
	let segs: Vec<&str> = guest_path.split('/').filter(|s| !s.is_empty()).collect();
	match segs[..] {
		["tmp", first, ..] => Some(format!("/tmp/{first}")),
		[.., last] if is_temp_name(last) => Some(guest_path.to_owned()),
		_ => None,
	}
}

/// `(disk image, DistributionName)` of every WSL2 distribution registered right now.
#[cfg(windows)]
fn registered_wsl_distros() -> Vec<(String, String)> {
	use std::os::windows::process::CommandExt;
	use std::process::Command;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;

	Command::new("reg")
		.args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss", "/s"])
		.creation_flags(CREATE_NO_WINDOW)
		.output()
		.map_or_else(|_| Vec::new(), |out| parse_wsl_registrations(&String::from_utf8_lossy(&out.stdout)))
}

/// Disk images are full paths in lowercase with `/`. A folder may hold other images, such as a copy made by the user.
#[cfg(any(windows, test))]
fn parse_wsl_registrations(reg_output: &str) -> Vec<(String, String)> {
	let mut list = Vec::new();
	for key in reg_output.split("HKEY_") {
		let value = |name: &str| {
			key.lines().find_map(|line| {
				let (found, value) = line.split_once("REG_SZ")?;
				(found.trim() == name).then(|| value.trim())
			})
		};
		let (Some(name), Some(base)) = (value("DistributionName"), value("BasePath")) else {
			continue;
		};
		let folder = base.trim_start_matches(r"\\?\").replace('\\', "/");
		let disk = format!("{}/{}", folder.trim_end_matches('/'), value("VhdFileName").unwrap_or("ext4.vhdx"));
		list.push((disk.to_ascii_lowercase(), name.to_owned()));
	}
	list
}

/// Names of the distributions running right now.
#[cfg(windows)]
fn running_wsl_distros() -> Result<Vec<String>, String> {
	use std::os::windows::process::CommandExt;
	use std::process::Command;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;

	let out = Command::new("wsl.exe")
		.args(["--list", "--running", "--quiet"])
		.env("WSL_UTF8", "1")
		.creation_flags(CREATE_NO_WINDOW)
		.output()
		.map_err(|e| say!("wsl.exe を起動できません: {e}", "failed to launch wsl.exe: {e}"))?;
	// Without running distributions this prints a localized sentence, so only registered names count.
	let listed = String::from_utf8_lossy(&out.stdout);
	let registered = registered_wsl_distros();
	Ok(listed
		.lines()
		.map(str::trim)
		.filter(|line| registered.iter().any(|(_, name)| name == line))
		.map(str::to_owned)
		.collect())
}

/// Stops `distro` and waits until nothing holds its disk any more.
///
/// All distributions share one virtual machine, which keeps every disk it has opened until it ends. It ends by itself
/// a minute after the last distribution. It is never shut down from here, because that would take every other
/// distribution with it, including one that could not be seen or has just started.
#[cfg(windows)]
fn release_wsl_disk(distro: &str, vhdx: &Path) -> Result<(), String> {
	use std::os::windows::fs::OpenOptionsExt;
	use std::os::windows::process::CommandExt;
	use std::process::Command;
	use std::time::{Duration, Instant};
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;
	const PATIENCE: Duration = Duration::from_secs(100);

	let wsl = |args: &[&str]| Command::new("wsl.exe").args(args).creation_flags(CREATE_NO_WINDOW).output();
	let others = |running: Vec<String>| running.into_iter().filter(|name| name != distro).collect::<Vec<_>>();
	let refuse = |names: &[String]| {
		Err(say!(
			"ほかの WSL 環境（{}）が動いているため、圧縮できません。その作業を終えて止めてから、もう一度試してください",
			"cannot compact while other WSL distributions are running ({}). Finish the work there, stop them, and try again",
			names.join("、")
		))
	};
	let busy = others(running_wsl_distros()?);
	if !busy.is_empty() {
		return refuse(&busy);
	}
	let _ = wsl(&["-d", distro, "-u", "root", "--exec", "fstrim", "/"]);
	let _ = wsl(&["--terminate", distro]);
	let started = Instant::now();
	loop {
		if fs::OpenOptions::new().read(true).write(true).share_mode(0).open(vhdx).is_ok() {
			return Ok(());
		}
		if started.elapsed() > PATIENCE {
			let busy = others(running_wsl_distros()?);
			return if busy.is_empty() {
				Err(say!(
					"仮想ディスクがまだ使われているため、圧縮できません。WSL をすべて終えてから試してください",
					"cannot compact because the virtual disk is still in use. Close everything in WSL and try again"
				))
			} else {
				refuse(&busy)
			};
		}
		std::thread::sleep(Duration::from_millis(500));
	}
}

/// Resolves the registered WSL2 `DistributionName` owning `vhdx_path` via `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`.
///
/// # Errors
/// Returns an error if `vhdx_path` cannot be matched to an installed WSL2 distribution.
pub fn resolve_wsl_distro_for_vhdx(vhdx_path: &Path) -> Result<String, String> {
	#[cfg(windows)]
	{
		let mappings = registered_wsl_distros();

		let norm_vhdx = vhdx_path
			.to_string_lossy()
			.trim_start_matches(r"\\?\")
			.replace('\\', "/")
			.to_ascii_lowercase();
		if let Some(distro) = match_wsl_distro(&mappings, &norm_vhdx)? {
			return Ok(distro);
		}
		Err(say!(
			"この `.vhdx` (`{}`) に紐づく登録済み WSL2 ディストリビューションが見つかりませんでした",
			"no registered WSL2 distribution uses this `.vhdx` (`{}`)",
			vhdx_path.display()
		))
	}
	#[cfg(not(windows))]
	{
		Err(format!(
			"WSL2 guest deletion is only supported on Windows hosts (`{}`)",
			vhdx_path.display()
		))
	}
}

/// Finds the distribution that runs from exactly the disk image `vhdx`.
#[cfg(any(windows, test))]
fn match_wsl_distro(mappings: &[(String, String)], vhdx: &str) -> Result<Option<String>, String> {
	let mut hits = mappings.iter().filter(|(disk, _)| disk == vhdx);
	match (hits.next(), hits.next()) {
		(Some((_, a)), Some((_, b))) => Err(say!(
			"`{vhdx}` に WSL 環境が複数（{a}、{b}）見つかったため、何もしていません",
			"more than one WSL distribution uses `{vhdx}` ({a}, {b}), so nothing was done"
		)),
		(hit, _) => Ok(hit.map(|(_, name)| name.clone())),
	}
}

/// Prologue of every change inside a distribution. Reads the date nothing may be newer than, `allow|refuse`
/// repositories, the reason to give, the folder that has to be unchanged, and the target from stdin. Then it runs its
/// first argument while it holds every build lock in and around the target, so a build started meanwhile waits.
#[cfg(any(windows, test))]
const WSL_GUARD: &str = r#"export LC_ALL=C
IFS= read -r CUTOFF
IFS= read -r REPOS
IFS= read -r WHY
IFS= read -r AROUND
IFS= read -r TARGET
export CUTOFF REPOS WHY AROUND TARGET
if [ -z "$TARGET" ] || [ ! -e "$TARGET" ] || [ -L "$TARGET" ]; then
	echo "@MISSING@: $TARGET" >&2
	exit 3
fi
LOCKS="$(
	UP="$TARGET"
	while [ "$UP" != / ]; do
		UP="$(dirname -- "$UP")"
		for LOCK in "$UP"/.cargo-lock "$UP"/.cargo-build-lock "$UP"/.cargo-artifact-lock; do
			[ ! -f "$LOCK" ] || echo "$LOCK"
		done
	done
	find "$TARGET" -type f \( -name .cargo-lock -o -name .cargo-build-lock -o -name .cargo-artifact-lock \) -print
)"
busy() {
	echo "@BUILDING@" >&2
	exit 6
}
set -- sh -e -c "$1"
while IFS= read -r LOCK; do
	[ -n "$LOCK" ] || continue
	[ -f "$LOCK" ] || busy
	set -- flock -n -E 9 "$LOCK" "$@"
done <<LIST
$LOCKS
LIST
CODE=0
"$@" || CODE=$?
case "$CODE" in
	9 | 6[4-9] | 7[0-8] | 126 | 127) busy ;;
	*) exit "$CODE" ;;
esac"#;

/// Refuses a target that changed or holds a repository. Runs under the locks, right before the change itself.
#[cfg(any(windows, test))]
const WSL_CHECK: &str = r#"# The second of the scan itself counts as later.
SINCE="@$((CUTOFF - 1)).999999999"
unchanged() {
	CHANGED="$(find "$AROUND" \( -newermt "$SINCE" -o -newerct "$SINCE" \) -print -quit)"
	if [ -n "$CHANGED" ]; then
		echo "$WHY: $CHANGED" >&2
		exit 4
	fi
}
unchanged
if [ "$REPOS" != allow ]; then
	REPO="$(find "$TARGET" \( -name .git -o -name .hg -o -name .svn \) -print -quit)"
	if [ -n "$REPO" ]; then
		echo "@HISTORY@: $REPO" >&2
		exit 5
	fi
fi
"#;

/// Looks at every entry once more right before it goes. Whatever comes, changes, or is swapped after the check gets a new
/// status date, which nobody can set back, and stays. Prints how many entries went, how many are there now, and their
/// bytes.
#[cfg(any(windows, test))]
const WSL_DELETE: &str = r#"W="$(mktemp -d -p /dev/shm 2>/dev/null || mktemp -d)"
trap 'rm -rf -- "$W"' EXIT
# When one name of a file goes, the status date of its other names changes, and so does that of a folder when something
# in it goes. Those are known by their numbers instead.
find "$TARGET" -xdev ! -type d -links +1 -printf '%i %p\0' > "$W/many"
# In reverse order, whatever lies in a folder comes before it.
find "$TARGET" -xdev -type d -printf '%i %p\0' | sort -z -r -k 2 > "$W/folders"
unchanged
cat > "$W/batch" <<'BATCH'
WHICH="$1"
shift
NUMBERS=-false
for E; do
	NUMBERS="$NUMBERS -o -inum ${E%% *}"
	shift
	set -- "$@" "${E#* }"
done
exec find "$@" -maxdepth 0 \( $NUMBERS \) $WHICH -delete -printf .
BATCH
take() {
	xargs -0 -r -n 128 sh "$W/batch" "$1" < "$2" || true
}
others() {
	find "$TARGET" -xdev ! -type d ! -name .cargo-lock ! -name .cargo-build-lock ! -name .cargo-artifact-lock "$@"
}
{
	others -links 1 ! -newermt "$SINCE" ! -newerct "$SINCE" -delete -printf . || true
	take "! -type d ! -newermt $SINCE" "$W/many"
	# Without its lock, a folder is open to the next build, so locks go last, and only when nothing else stayed.
	if [ -z "$(others -print -quit)" ]; then
		find "$TARGET" -xdev ! -type d ! -newermt "$SINCE" ! -newerct "$SINCE" -delete -printf . || true
	fi
	take "-type d -empty" "$W/folders"
} > "$W/gone" 2>/dev/null
GONE="$(wc -c < "$W/gone")"
if [ -e "$TARGET" ]; then
	echo "$GONE $(find "$TARGET" -xdev -printf . | wc -c) $(du -s -x -B1 -- "$TARGET" | cut -f1)"
else
	echo "$GONE 0 0"
fi"#;

/// Fills in what the scripts say. The texts end up between double quotes, so they hold nothing a shell would act on.
#[cfg(any(windows, test))]
fn with_reasons(script: &str) -> String {
	script
		.replace("@MISSING@", pick("無いか、リンクです", "missing, or a link"))
		.replace(
			"@BUILDING@",
			pick(
				"ビルド中か、確かめられないため残しました",
				"kept because a build is running or that cannot be told",
			),
		)
		.replace(
			"@HISTORY@",
			pick(
				"中にバージョン管理の履歴があるため残しました",
				"kept because it contains version history",
			),
		)
		.replace(
			"@FAR_TRASH@",
			pick(
				"WSL のごみ箱が別のファイルシステムにあるため残しました。完全な削除か、別のドライブへの移動を選んでください",
				"kept because the Trash of WSL is on another file system. Delete it permanently or move it to another drive",
			),
		)
}

/// Starts `action` inside `distro` behind [`WSL_GUARD`]. Its stdin stays open.
#[cfg(windows)]
fn start_guarded_wsl_script(
	distro: &str,
	guest_path: &str,
	scanned_at_unix_secs: i64,
	allow_repositories: bool,
	action: &str,
) -> Result<std::process::Child, String> {
	use std::os::windows::process::CommandExt;
	use std::process::{Command, Stdio};
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;

	validate_wsl_guest_delete_path(guest_path)?;
	if scanned_at_unix_secs <= 0 {
		return Err(crate::disposal::no_scan_time());
	}
	let (cutoff, why, around) = wsl_temp_around(guest_path).map_or_else(
		|| {
			(
				scanned_at_unix_secs,
				pick("走査の後に変わったため残しました", "kept because it changed after the scan"),
				guest_path.to_owned(),
			)
		},
		|around| {
			(
				scanned_at_unix_secs - TEMP_IDLE_SECS,
				pick("7日以内に使われたため残しました", "kept because it was used within the last 7 days"),
				around,
			)
		},
	);
	let mut child = Command::new("wsl.exe")
		.args(["-d", distro, "--exec", "/bin/sh", "-e", "-c", &with_reasons(WSL_GUARD), "sh"])
		.arg(with_reasons(&format!("{WSL_CHECK}{action}")))
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.creation_flags(CREATE_NO_WINDOW)
		.spawn()
		.map_err(|e| say!("wsl.exe を起動できません: {e}", "failed to launch wsl.exe: {e}"))?;
	let repos = if allow_repositories { "allow" } else { "refuse" };
	let told = child
		.stdin
		.as_mut()
		.map(|sin| write!(sin, "{cutoff}\n{repos}\n{why}\n{around}\n{guest_path}\n"));
	if let Some(Err(e)) = told {
		let _ = child.wait();
		return Err(say!(
			"wsl.exe へパスを渡せません: {e}",
			"failed to write path to wsl.exe stdin: {e}"
		));
	}
	Ok(child)
}

#[cfg(windows)]
fn finish_wsl_script(child: std::process::Child, distro: &str, guest_path: &str) -> Result<String, String> {
	// Closes stdin first.
	let out = child
		.wait_with_output()
		.map_err(|e| say!("wsl.exe の終わりを待てません: {e}", "failed waiting for wsl.exe: {e}"))?;
	if !out.status.success() {
		let err = String::from_utf8_lossy(&out.stderr);
		return Err(format!("WSL (`{distro}`) `{guest_path}`: {}", err.trim()));
	}
	Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Returns how many entries stayed and how many bytes they hold.
fn delete_wsl_guest_path_guarded(distro: &str, guest_path: &str, scanned_at_unix_secs: i64) -> Result<(usize, u64), String> {
	#[cfg(windows)]
	{
		let child = start_guarded_wsl_script(distro, guest_path, scanned_at_unix_secs, false, WSL_DELETE)?;
		let told = finish_wsl_script(child, distro, guest_path)?;
		let mut numbers = told.split_whitespace().map(|n| n.parse::<u64>().ok());
		let mut next = || numbers.next().flatten();
		let (Some(gone), Some(left), Some(bytes)) = (next(), next(), next()) else {
			return Err(say!(
				"WSL (`{distro}`) `{guest_path}`: どれだけ消えたか確かめられません。もう一度走査してください",
				"WSL (`{distro}`) `{guest_path}`: how much is gone cannot be told. Please scan again"
			));
		};
		if gone == 0 {
			return Err(say!(
				"`{guest_path}` は消せませんでした（{left} 件）",
				"`{guest_path}` could not be deleted ({left} left)"
			));
		}
		Ok((usize::try_from(left).unwrap_or(usize::MAX), bytes))
	}
	#[cfg(not(windows))]
	{
		let _ = (distro, guest_path, scanned_at_unix_secs);
		Err("WSL2 execution requires a Windows host".to_owned())
	}
}

/// Runs a single best-effort `fstrim /` inside `distro` so freed `ext4` blocks are marked unused.
///
/// Designed to be called once per distro at the end of a batch rather than after every deleted item.
pub fn trim_wsl_distro(distro: &str) {
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		use std::process::Command;
		const CREATE_NO_WINDOW: u32 = 0x0800_0000;

		let _ = Command::new("wsl.exe")
			.args(["-d", distro, "-u", "root", "--exec", "fstrim", "/"])
			.creation_flags(CREATE_NO_WINDOW)
			.output();
	}
	#[cfg(not(windows))]
	{
		let _ = distro;
	}
}

#[cfg(any(windows, test))]
const WSL_TRASH: &str = r#"DOT_LOCAL=".local"
TRASH="${XDG_DATA_HOME:-$HOME/$DOT_LOCAL/share}/Trash"
mkdir -p "$TRASH/files" "$TRASH/info"
# From one file system to another, `mv` copies and deletes without looking again.
if [ "$(stat -c %d -- "$TARGET")" != "$(stat -c %d -- "$TRASH/files")" ]; then
	echo "@FAR_TRASH@" >&2
	exit 7
fi
BASE="$(basename -- "$TARGET")"
STAMP="$(date +%s)"
NAME="${BASE}_${STAMP}_$$"
printf '[Trash Info]\nPath=%s\nDeletionDate=%s\n' "$TARGET" "$(date +%Y-%m-%dT%H:%M:%S)" > "$TRASH/info/$NAME.trashinfo"
mv -- "$TARGET" "$TRASH/files/$NAME""#;

fn trash_wsl_guest_path_guarded(distro: &str, guest_path: &str, scanned_at_unix_secs: i64) -> Result<(), String> {
	#[cfg(windows)]
	{
		let child = start_guarded_wsl_script(distro, guest_path, scanned_at_unix_secs, false, WSL_TRASH)?;
		finish_wsl_script(child, distro, guest_path).map(drop)
	}
	#[cfg(not(windows))]
	{
		let _ = (distro, guest_path, scanned_at_unix_secs);
		Err("WSL2 execution requires a Windows host".to_owned())
	}
}

/// Keeps builds in and around a folder inside WSL2 waiting until it is dropped.
struct GuestHold {
	#[cfg(windows)]
	child: std::process::Child,
}

#[cfg(windows)]
impl Drop for GuestHold {
	fn drop(&mut self) {
		drop(self.child.stdin.take());
		let _ = self.child.wait();
	}
}

/// Makes sure that nothing in `guest_path` changed after the scan and that no build runs there. Touches nothing.
fn hold_wsl_guest_path(distro: &str, guest_path: &str, scanned_at_unix_secs: i64) -> Result<GuestHold, String> {
	#[cfg(windows)]
	{
		use std::io::Read as _;

		const WAIT: &str = "printf R\nexec cat > /dev/null";
		let mut child = start_guarded_wsl_script(distro, guest_path, scanned_at_unix_secs, true, WAIT)?;
		let mut ready = [0_u8];
		if child.stdout.as_mut().is_some_and(|out| out.read_exact(&mut ready).is_ok()) {
			return Ok(GuestHold { child });
		}
		finish_wsl_script(child, distro, guest_path)?;
		Err(say!(
			"WSL (`{distro}`) `{guest_path}`: 確かめられないため残しました",
			"WSL (`{distro}`) `{guest_path}`: kept because it cannot be checked"
		))
	}
	#[cfg(not(windows))]
	{
		let _ = (distro, guest_path, scanned_at_unix_secs);
		Err("WSL2 execution requires a Windows host".to_owned())
	}
}

fn move_wsl_unc_to_archive(unc_src: &Path, dst_path: &Path, guest_path: &str, checked: &Seen) -> Result<Moved, String> {
	validate_wsl_guest_delete_path(guest_path)?;
	if fs::symlink_metadata(dst_path).is_ok() {
		return Err(format!("destination `{}` already exists", dst_path.display()));
	}
	prepare_archive(dst_path)?;
	move_by_copy(unc_src, dst_path, checked)
}

/// Outcome of compacting (shrinking) a `.vhdx` virtual disk file on the Windows host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VhdxCompactOutcome {
	pub vhdx_path: PathBuf,
	pub distro: Option<String>,
	pub before_bytes: u64,
	pub after_bytes: u64,
	pub reclaimed_bytes: u64,
}

/// Resolves the underlying host `.vhdx` file path from a `.vhdx` node, a `[vhdx-unreclaimed-slack]` node,
/// or a virtual guest path inside an expanded `.vhdx` subtree.
#[must_use]
pub fn resolve_vhdx_host_path(source_path: &str, tree_root_path: &str) -> Option<PathBuf> {
	let trimmed = source_path
		.strip_suffix(r"\[vhdx-unreclaimed-slack]")
		.or_else(|| source_path.strip_suffix("/[vhdx-unreclaimed-slack]"))
		.unwrap_or(source_path);
	if trimmed.to_ascii_lowercase().ends_with(".vhdx") {
		return Some(PathBuf::from(trimmed));
	}
	if let Some((vhdx, _)) = parse_wsl_virtual_target(source_path, tree_root_path) {
		return Some(vhdx);
	}
	if tree_root_path.to_ascii_lowercase().ends_with(".vhdx") {
		return Some(PathBuf::from(tree_root_path));
	}
	None
}

/// Compacts (shrinks) a WSL2 / Hyper-V `.vhdx` virtual disk file in place on Windows:
/// 1. Runs best-effort `fstrim /` inside the owning WSL2 distro so freed `ext4` blocks are marked unused.
/// 2. Refuses while any other distribution runs, because their shared virtual machine keeps the disk open. Otherwise
///    stops the distribution and the idle virtual machine, all before asking for elevation.
/// 3. Runs `Optimize-VHD -Mode Full` with automatic fallback to `diskpart.exe` (`compact vdisk`), requesting
///    standard Windows Administrator elevation (`-Verb RunAs` UAC consent) when the app is not elevated.
///    The elevated script travels on the command line, never through a file another process could replace.
///
/// # Errors
/// Returns a descriptive message if `vhdx_or_slack_path` is not a valid `.vhdx`, UAC is cancelled, or compaction fails.
#[allow(clippy::too_many_lines)]
pub fn compact_vhdx_file(vhdx_or_slack_path: &Path) -> Result<VhdxCompactOutcome, String> {
	if unstorage_core::protection::Protection::load().blocks(vhdx_or_slack_path, false) {
		return Err(say!("保護設定のため圧縮できません。", "Protected disk. Compaction cancelled."));
	}
	let raw_str = vhdx_or_slack_path.to_string_lossy();
	let vhdx_path = resolve_vhdx_host_path(&raw_str, "").unwrap_or_else(|| vhdx_or_slack_path.to_path_buf());
	if !vhdx_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("vhdx")) {
		return Err(say!(
			"`{}` は仮想ディスク (.vhdx) ではありません",
			"`{}` is not a `.vhdx` virtual disk file",
			vhdx_path.display()
		));
	}
	let meta =
		fs::symlink_metadata(&vhdx_path).map_err(|e| say!("`{}` を確かめられません: {e}", "cannot stat `{}`: {e}", vhdx_path.display()))?;
	if is_symlink_or_reparse(&meta) || !meta.is_file() {
		return Err(say!(
			"普通のファイルではないため圧縮しません（`{}`）",
			"refusing VHDX compaction on non-regular file `{}`",
			vhdx_path.display()
		));
	}
	let before_bytes = meta.len();
	let distro = resolve_wsl_distro_for_vhdx(&vhdx_path).ok();

	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		use std::process::Command;
		const CREATE_NO_WINDOW: u32 = 0x0800_0000;

		if let Some(name) = &distro {
			release_wsl_disk(name, &vhdx_path)?;
		}

		let vhdx_str = vhdx_path.to_string_lossy().into_owned();
		if vhdx_str.contains(['"', '\n', '\r']) {
			return Err(say!("仮想ディスクのパスに使えない文字があります", "invalid character in VHDX path"));
		}
		let out = Command::new("powershell")
			.args(["-NoProfile", "-NonInteractive", "-Command", COMPACT_LAUNCHER])
			.env("UNSTORAGE_WORKER", compaction_worker(&vhdx_str))
			.creation_flags(CREATE_NO_WINDOW)
			.output()
			.map_err(|e| say!("圧縮の処理を起動できません: {e}", "failed to invoke VHDX compaction launcher: {e}"))?;
		if !out.status.success() {
			let detail = match out.status.code() {
				Some(COMPACT_FAILED) => {
					say!(
						"ほかの WSL 環境やアプリが仮想ディスクを使っている可能性があります。閉じてから試してください",
						"another WSL distribution or app may be using the virtual disk. Close it and try again"
					)
				}
				_ => String::from_utf8_lossy(&out.stderr).trim().to_owned(),
			};
			return Err(say!(
				"VHDX を圧縮できませんでした（管理者の許可が無いか、使用中です）: {detail}",
				"the virtual disk could not be compacted (no administrator approval, or in use): {detail}"
			));
		}

		let after_bytes = fs::metadata(&vhdx_path).map_or(before_bytes, |m| m.len());
		let reclaimed_bytes = before_bytes.saturating_sub(after_bytes);
		Ok(VhdxCompactOutcome {
			vhdx_path,
			distro,
			before_bytes,
			after_bytes,
			reclaimed_bytes,
		})
	}
	#[cfg(not(windows))]
	{
		let _ = before_bytes;
		let _ = distro;
		Err("VHDX compaction requires a Windows host".to_owned())
	}
}

#[cfg(any(windows, test))]
const COMPACT_FAILED: i32 = 11;

/// Passes the worker as `-EncodedCommand`, elevating only when needed.
#[cfg(windows)]
const COMPACT_LAUNCHER: &str = r#"$ErrorActionPreference = 'Stop'
$ps = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($env:UNSTORAGE_WORKER))
$a = @('-NoProfile', '-NonInteractive', '-EncodedCommand', $enc)
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($admin) { & $ps @a; exit $LASTEXITCODE }
$p = Start-Process -FilePath $ps -ArgumentList $a -Verb RunAs -PassThru -Wait -WindowStyle Hidden
exit $p.ExitCode"#;

/// Elevated part of the compaction. `diskpart` needs a script file, so it is created by the elevated process itself in
/// the system temp directory under an unguessable name.
#[cfg(any(windows, test))]
fn compaction_worker(vhdx: &str) -> String {
	let quoted = vhdx.replace('\'', "''");
	format!(
		r#"$ErrorActionPreference='Stop'
$env:PSModulePath="$PSHOME\Modules"
$v='{quoted}'
if(Get-Command Optimize-VHD -EA 0){{try{{Optimize-VHD -Path $v -Mode Full;exit 0}}catch{{}}}}
$f="$env:SystemRoot\Temp\$([guid]::NewGuid()).txt"
try{{
Set-Content -LiteralPath $f -Encoding Default -Value "select vdisk file=`"$v`"","attach vdisk readonly","compact vdisk","detach vdisk"
& "$env:SystemRoot\System32\diskpart.exe" /s $f|Out-Null
if($LASTEXITCODE -eq 0){{exit 0}}
}}catch{{}}finally{{Remove-Item -LiteralPath $f -EA 0}}
exit {COMPACT_FAILED}"#
	)
}

/// What one completed removal did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovalReport {
	pub bytes: u64,
	/// Entries that could not be removed because another process holds them.
	pub locked_count: usize,
	/// Entries of a shared cache container deliberately left in place.
	pub kept_count: usize,
	pub trash_info_path: Option<PathBuf>,
}

/// Guarded, symlink-non-following direct deletion for GUI-confirmed cleanup items.
///
/// Safety Guarantees:
/// - Rejects root drives, OS directories (`Windows`, `Program Files`, `$Recycle.Bin`, `System Volume Information`,
///   `Recovery`, `/etc`, `/usr`, `/boot`), user home roots (`C:\Users\<name>`, `/home/<name>`), and VCS metadata (`.git`).
/// - Never traverses symbolic links or Windows reparse junctions (`fs::symlink_metadata`).
/// - Removes nothing when any entry is not as it was `scanned` or a repository lies inside.
/// - Preserves shared cache containers (`Temp`, `DXCache`, `CrashDumps`, ...) and judges their children one by one;
///   entries of `Temp` used within the last 7 days stay.
///
/// # Errors
/// Returns an error if `target` violates any safety guard, is a reparse point, or cannot be deleted.
pub fn delete_path_directly_guarded(target: &Path, scanned: &Scanned) -> Result<RemovalReport, String> {
	delete_part(target, scanned, Part::Whole)
}

fn delete_part(target: &Path, scanned: &Scanned, part: Part) -> Result<RemovalReport, String> {
	refuse_protected_path(target)?;
	let plan = plan_disposal(target, scanned, part)?;
	let mut report = RemovalReport {
		kept_count: plan.kept.len(),
		..RemovalReport::default()
	};
	let mut removed_any = false;
	for unit in &plan.units {
		let (freed, locked) = remove_unit(unit, &plan.seen);
		removed_any |= freed > 0 || locked == 0;
		report.bytes = report.bytes.saturating_add(freed);
		report.locked_count += locked;
	}
	if !removed_any {
		return Err(say!(
			"`{}` は使用中のため消せませんでした（{} 件）",
			"`{}` is in use and could not be deleted ({} left)",
			target.display(),
			report.locked_count
		));
	}
	Ok(report)
}

/// Rejects volume roots, OS and program folders, home folders, version-control metadata, and anything in custody.
pub(crate) fn refuse_protected_path(target: &Path) -> Result<(), String> {
	use std::path::Component;

	if !target.is_absolute() {
		return Err(say!(
			"相対パスのため残しました（`{}`）",
			"refusing direct delete on relative path `{}`",
			target.display()
		));
	}
	let normals: Vec<String> = target
		.components()
		.filter_map(|c| match c {
			Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
			_ => None,
		})
		.collect();
	if normals.is_empty() {
		return Err(say!(
			"ドライブそのもののため残しました（`{}`）",
			"refusing direct delete on volume root `{}`",
			target.display()
		));
	}
	for seg in &normals {
		let low = seg.to_ascii_lowercase();
		if matches!(low.as_str(), ".git" | ".svn" | ".hg") {
			return Err(say!(
				"バージョン管理の中のため残しました（`{}`）",
				"refusing direct delete inside protected VCS path `{}`",
				target.display()
			));
		}
		if seg == CUSTODY_DIR_NAME {
			return Err(say!("`{}` は預かり中の物です", "`{}` is held in custody", target.display()));
		}
	}
	let first_low = normals[0].to_ascii_lowercase();
	if matches!(
		first_low.as_str(),
		"windows"
			| "windowsapps"
			| "$recycle.bin"
			| "system volume information"
			| "recovery"
			| "boot"
			| "etc"
			| "proc"
			| "sys"
			| "dev"
			| "program files"
			| "program files (x86)"
			| "usr"
			| "sbin"
			| "bin"
			| "lib"
	) {
		return Err(say!(
			"システムかアプリの領域のため残しました（`{}`）",
			"refusing direct delete inside protected OS/program root `{}`",
			target.display()
		));
	}
	if normals.len() == 1 && !matches!(first_low.as_str(), "amd" | "nvidia" | "intel") {
		return Err(say!(
			"ドライブ直下のフォルダーのため残しました（`{}`）",
			"refusing direct delete on top-level directory `{}`",
			target.display()
		));
	}
	if unstorage_core::is_fixed_place(&target.to_string_lossy()) {
		return Err(say!(
			"利用者フォルダーそのもののため残しました（`{}`）",
			"refusing cleanup of a home folder as a whole `{}`",
			target.display()
		));
	}
	Ok(())
}

/// Moves `target` to the OS Trash / Recycle Bin without EVER falling back to permanent deletion.
///
/// # Errors
/// Returns a descriptive error string while leaving `target` untouched if anything inside changed after the scan, the
/// Recycle Bin cannot hold it, or the move fails.
pub fn move_path_to_system_trash(target: &Path, scanned: &Scanned) -> Result<RemovalReport, String> {
	trash_part(target, scanned, Part::Whole)
}

fn trash_part(target: &Path, scanned: &Scanned, part: Part) -> Result<RemovalReport, String> {
	refuse_protected_path(target)?;
	let mut plan = plan_disposal(target, scanned, part)?;
	let mut report = RemovalReport {
		bytes: plan.bytes,
		kept_count: plan.kept.len(),
		..RemovalReport::default()
	};

	#[cfg(windows)]
	{
		crate::disposal::ensure_recycle_bin_fits(target, plan.bytes)?;
		let sizes: Vec<u64> = plan
			.units
			.iter()
			.map(|u| crate::disposal::inspect(u, i64::MAX, true).unwrap_or(0))
			.collect();
		plan.inner_locks.clear();
		let failure = move_to_windows_recycle_bin(&plan.units).err();
		for (unit, size) in plan.units.iter().zip(sizes) {
			if fs::symlink_metadata(unit).is_ok() {
				report.locked_count += 1;
				report.bytes = report.bytes.saturating_sub(size);
			}
		}
		if report.locked_count == plan.units.len() {
			return Err(say!(
				"`{}` をごみ箱へ移せませんでした: {}",
				"`{}` could not be moved to the Recycle Bin: {}",
				target.display(),
				failure.unwrap_or_default()
			));
		}
	}
	#[cfg(not(windows))]
	{
		let trash_root = resolve_unix_trash_dir(target)?;
		plan.inner_locks.clear();
		for unit in &plan.units {
			report.trash_info_path = Some(move_to_freedesktop_trash_dir(
				unit,
				&trash_root,
				crate::disposal::current_unix_secs(),
			)?);
		}
	}
	Ok(report)
}

/// Sends every path to the Recycle Bin through one helper process. Paths travel over stdin, so no shell quoting applies.
#[cfg(windows)]
fn move_to_windows_recycle_bin(units: &[PathBuf]) -> Result<(), String> {
	use std::os::windows::process::CommandExt;
	use std::process::{Command, Stdio};
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;
	const SCRIPT: &str = r"$ErrorActionPreference='Stop'
Add-Type -AssemblyName Microsoft.VisualBasic
$fs=[Microsoft.VisualBasic.FileIO.FileSystem]
$in=New-Object IO.StreamReader([Console]::OpenStandardInput(),(New-Object Text.UTF8Encoding $false))
$failed=0
while($null -ne ($p=$in.ReadLine())){
	if((New-Object IO.DriveInfo $p.Substring(0,1)).DriveType -ne 'Fixed'){ [Console]::Error.WriteLine('no Recycle Bin on this drive'); exit 3 }
	try{
		if([IO.Directory]::Exists($p)){ $fs::DeleteDirectory($p,'OnlyErrorDialogs','SendToRecycleBin') }
		else{ $fs::DeleteFile($p,'OnlyErrorDialogs','SendToRecycleBin') }
	}catch{ $failed++; [Console]::Error.WriteLine($_.Exception.Message) }
}
exit [int]($failed -gt 0)";

	let mut list = String::new();
	for unit in units {
		let path = unit.to_str().filter(|p| !p.contains(['\n', '\r'])).ok_or_else(|| {
			say!(
				"名前に扱えない文字があります（`{}`）",
				"unsupported characters in `{}`",
				unit.display()
			)
		})?;
		list.push_str(path);
		list.push('\n');
	}
	let mut child = Command::new("powershell")
		.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
		.stdin(Stdio::piped())
		.stdout(Stdio::null())
		.stderr(Stdio::piped())
		.creation_flags(CREATE_NO_WINDOW)
		.spawn()
		.map_err(|e| say!("ごみ箱へ移す処理を起動できません: {e}", "failed to invoke Recycle Bin helper: {e}"))?;
	let feeder = child
		.stdin
		.take()
		.map(|mut sin| std::thread::spawn(move || sin.write_all(list.as_bytes())));
	let out = child.wait_with_output().map_err(|e| {
		say!(
			"ごみ箱へ移す処理の終わりを待てません: {e}",
			"failed waiting for Recycle Bin helper: {e}"
		)
	})?;
	if let Some(feeder) = feeder {
		let _ = feeder.join();
	}
	if out.status.success() {
		Ok(())
	} else {
		Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
	}
}

#[cfg(not(windows))]
fn resolve_unix_trash_dir(target: &Path) -> Result<PathBuf, String> {
	use std::os::unix::fs::MetadataExt;

	let target_dev = fs::symlink_metadata(target)
		.map_err(|e| say!("`{}` を確かめられません: {e}", "cannot stat `{}`: {e}", target.display()))?
		.dev();

	let home_trash = if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
		xdg.join("Trash")
	} else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
		home.join(".local").join("share").join("Trash")
	} else {
		return Err(pick(
			"ごみ箱の場所が分かりません（XDG_DATA_HOME も HOME もありません）",
			"the Trash cannot be found: neither XDG_DATA_HOME nor HOME is set",
		)
		.to_owned());
	};

	fs::create_dir_all(home_trash.join("info")).map_err(|e| say!("ごみ箱を作れません: {e}", "the Trash cannot be made: {e}"))?;
	fs::create_dir_all(home_trash.join("files")).map_err(|e| say!("ごみ箱を作れません: {e}", "the Trash cannot be made: {e}"))?;

	let trash_dev = fs::metadata(&home_trash)
		.map_err(|e| say!("ごみ箱を確かめられません: {e}", "the Trash cannot be checked: {e}"))?
		.dev();
	if trash_dev != target_dev {
		return Err(pick(
			"ごみ箱とは別のドライブにあるため、ごみ箱へは移せません。7日間預けるか、完全に削除してください",
			"it is on another drive than the Trash, so it cannot be moved there. Hold it for seven days or delete it permanently",
		)
		.to_owned());
	}
	Ok(home_trash)
}

/// Pure Safe Rust implementation of the **`FreeDesktop.org` Trash Specification v1.0**:
/// 1. Atomically creates `<trash_dir>/info/<unique>.trashinfo` with `O_CREAT | O_EXCL` (`File::create_new`).
/// 2. Atomically renames `target` into `<trash_dir>/files/<unique>` (cleaning up `.trashinfo` if `rename` fails).
///
/// # Errors
/// Returns an error while leaving `target` untouched if `.trashinfo` creation or atomic `fs::rename` fails.
pub fn move_to_freedesktop_trash_dir(target: &Path, trash_dir: &Path, now_unix_secs: i64) -> Result<PathBuf, String> {
	let info_dir = trash_dir.join("info");
	let files_dir = trash_dir.join("files");
	fs::create_dir_all(&info_dir).map_err(|e| say!("`{}` を作れません: {e}", "cannot create `{}`: {e}", info_dir.display()))?;
	fs::create_dir_all(&files_dir).map_err(|e| say!("`{}` を作れません: {e}", "cannot create `{}`: {e}", files_dir.display()))?;

	let abs_target = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
	let base_name = target
		.file_name()
		.and_then(|s| s.to_str())
		.filter(|s| !s.is_empty())
		.ok_or_else(|| format!("invalid filename for Trash: `{}`", target.display()))?;

	let deletion_date = local_iso8601(now_unix_secs);
	let encoded_path = percent_encode_trash_path(&abs_target.to_string_lossy());
	let info_payload = format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n");

	for attempt in 0..10_000_u32 {
		let candidate_name = if attempt == 0 {
			base_name.to_owned()
		} else {
			format!("{base_name}_{attempt}")
		};
		let info_path = info_dir.join(format!("{candidate_name}.trashinfo"));
		let dest_file_path = files_dir.join(&candidate_name);
		if dest_file_path.exists() {
			continue;
		}
		match fs::File::create_new(&info_path) {
			Ok(mut f) => {
				if let Err(w_err) = f.write_all(info_payload.as_bytes()) {
					let _ = fs::remove_file(&info_path);
					return Err(say!("ごみ箱に書けません: {w_err}", "the Trash cannot be written to: {w_err}"));
				}
				drop(f);
				if let Err(ren_err) = fs::rename(target, &dest_file_path) {
					let _ = fs::remove_file(&info_path);
					return Err(say!("ごみ箱へ移せません: {ren_err}", "it cannot be moved to the Trash: {ren_err}"));
				}
				return Ok(info_path);
			}
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
			Err(e) => {
				return Err(say!("`{}` を作れません: {e}", "cannot create `{}`: {e}", info_path.display()));
			}
		}
	}
	Err("exhausted unique Trash entry attempts".to_owned())
}

/// Check existing parents before creating any missing directories.
fn prepare_archive(destination: &Path) -> Result<(), String> {
	let invalid = || {
		say!(
			"退避先を確認できません。移動先を選び直してください。",
			"Cannot verify archive destination. Choose the destination again."
		)
	};
	let parent = destination.parent().ok_or_else(invalid)?;
	if !destination.is_absolute() || destination.components().any(|c| c == std::path::Component::ParentDir) {
		return Err(invalid());
	}
	let mut missing = Vec::new();
	for path in parent.ancestors() {
		match fs::symlink_metadata(path) {
			Ok(_) => {
				crate::organize::plain_folder(path)?;
				break;
			}
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing.push(path),
			Err(e) => return Err(e.to_string()),
		}
	}
	for path in missing.into_iter().rev() {
		fs::create_dir(path).map_err(|e| e.to_string())?;
	}
	crate::organize::plain_folder(parent)
}

fn move_path_to_archive(source: &Path, destination: &Path, checked: &Seen) -> Result<Moved, String> {
	let different = query_volume_identity(source)
		.zip(query_volume_identity(destination))
		.is_some_and(|(a, b)| !a.eq_ignore_ascii_case(&b));
	if !different {
		return Err(say!(
			"別ドライブへの退避を確認できません。",
			"Cannot verify a different archive volume."
		));
	}
	prepare_archive(destination)?;
	move_by_copy(source, destination, checked)
}

fn move_by_copy(source: &Path, destination: &Path, checked: &Seen) -> Result<Moved, String> {
	let copy = copy_and_verify(source, destination, checked)?;
	let moved = copy.remove_original();
	if moved.left_count == copy.len() {
		return Err(say!(
			"`{}` へ写しましたが、使用中か、写した後に変わったため、元はすべて残っています",
			"it was copied to `{}`, but the original is in use or changed afterwards, so all of it is still there",
			destination.display()
		));
	}
	Ok(moved)
}

fn percent_encode_trash_path(raw: &str) -> String {
	let normalized = raw.replace('\\', "/");
	let mut out = String::with_capacity(normalized.len() + 16);
	for b in normalized.bytes() {
		if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
			out.push(char::from(b));
		} else {
			let _ = std::fmt::Write::write_fmt(&mut out, format_args!("%{b:02X}"));
		}
	}
	out
}

/// The Trash specification asks for local time, which `date` knows and the standard library does not.
fn local_iso8601(unix_secs: i64) -> String {
	#[cfg(unix)]
	if let Ok(out) = std::process::Command::new("date")
		.args(["-d", &format!("@{unix_secs}"), "+%Y-%m-%dT%H:%M:%S"])
		.output()
		&& out.status.success()
		&& let Ok(text) = String::from_utf8(out.stdout)
		&& text.trim().len() == 19
	{
		return text.trim().to_owned();
	}
	format_iso8601_utc(unix_secs)
}

/// Pure arithmetic UTC `YYYY-MM-DDTHH:MM:SS` formatter (Howard Hinnant civil-from-days algorithm, zero external deps).
fn format_iso8601_utc(unix_secs: i64) -> String {
	let secs = unix_secs.max(0);
	let days = secs.div_euclid(86_400);
	let sod = secs.rem_euclid(86_400);
	let hour = sod / 3600;
	let minute = (sod % 3600) / 60;
	let second = sod % 60;

	let z = days + 719_468;
	let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
	let doe = z - era * 146_097;
	let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
	let mut year = yoe + era * 400;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let day = doy - (153 * mp + 2) / 5 + 1;
	let month = if mp < 10 { mp + 3 } else { mp - 9 };
	if month <= 2 {
		year += 1;
	}
	format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

#[must_use]
pub fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
	#[cfg(windows)]
	let is_reparse_point = {
		use std::os::windows::fs::MetadataExt;
		const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
		(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
	};
	#[cfg(not(windows))]
	let is_reparse_point = false;
	meta.file_type().is_symlink() || is_reparse_point
}

fn extract_mtime_secs(meta: &fs::Metadata) -> i64 {
	meta.modified()
		.ok()
		.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
		.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
	use unstorage_core::StagedCandidate;

	use super::*;
	use crate::{ScanOptions, scan_directory_with_options};

	#[test]
	fn the_scripts_for_wsl_say_plain_words() {
		for script in [WSL_GUARD, WSL_CHECK, WSL_DELETE, WSL_TRASH] {
			let filled = with_reasons(script);
			assert!(!filled.contains("echo \"@"), "{filled}");
			for (before, after) in script.lines().zip(filled.lines()).filter(|(before, after)| before != after) {
				// Nothing in a reason may mean anything to the shell.
				let special = |line: &str| line.matches(['"', '$', '`', '\\']).count();
				assert_eq!(special(before), special(after), "{after}");
			}
		}
	}

	#[test]
	fn freedesktop_trash_spec_creates_trashinfo_handles_collisions_and_preserves_files() {
		let base = crate::test_dir().join(format!("unstorage_trash_test_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let work = base.join("work");
		let trash = base.join("Trash");
		fs::create_dir_all(&work).unwrap();

		let f1 = work.join("cache blob.bin");
		fs::write(&f1, vec![0xAB_u8; 4096]).unwrap();
		let info1 = move_to_freedesktop_trash_dir(&f1, &trash, 1_797_811_200).unwrap();
		assert!(!f1.exists());
		assert!(trash.join("files").join("cache blob.bin").exists());
		let info_txt = fs::read_to_string(&info1).unwrap();
		assert!(info_txt.starts_with("[Trash Info]\nPath="));
		assert!(info_txt.contains("cache%20blob.bin"));
		assert_eq!(format_iso8601_utc(1_797_811_200), "2026-12-21T00:00:00");
		assert!(info_txt.contains(&format!("DeletionDate={}", local_iso8601(1_797_811_200))));

		// Second file with identical name must not overwrite the first trashed item!
		fs::write(&f1, vec![0xCD_u8; 2048]).unwrap();
		let info2 = move_to_freedesktop_trash_dir(&f1, &trash, 1_797_811_205).unwrap();
		assert_ne!(info1, info2);
		assert!(trash.join("files").join("cache blob.bin_1").exists());

		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn protection_after_preflight_stops_old_plans() {
		use unstorage_core::protection::{Protection, Rule};
		let root = crate::test_dir().join(format!("protected-{}", std::process::id()));
		fs::create_dir_all(crate::test_dir()).unwrap();
		fs::create_dir(&root).unwrap();
		if std::env::var_os("STORAGE_RULE_TEST").is_none() {
			let config = root.join("config");
			let status = std::process::Command::new(std::env::current_exe().unwrap())
				.args(["--exact", "executor::tests::protection_after_preflight_stops_old_plans"])
				.env("STORAGE_RULE_TEST", &config)
				.env("LOCALAPPDATA", &config)
				.env("XDG_CONFIG_HOME", &config)
				.status()
				.unwrap();
			assert!(status.success() && config.join("UNStorage/protection.json").exists());
			fs::remove_dir_all(root).unwrap();
			return;
		}
		let isolated = std::env::var_os("STORAGE_RULE_TEST").unwrap();
		assert_eq!(std::env::var_os("LOCALAPPDATA").unwrap(), isolated);
		assert_eq!(std::env::var_os("XDG_CONFIG_HOME").unwrap(), isolated);
		assert!(Path::new(&isolated).starts_with(crate::test_dir()));
		let file = root.join("image.jpg");
		fs::write(&file, vec![7; 16384]).unwrap();
		let mut report = scan_directory_with_options(&root, &ScanOptions::default()).unwrap();
		report.tree.scanned_at_unix_secs = i64::MAX;
		let tree = &report.tree;
		let node = tree.children_of(unstorage_core::NodeId(0)).next().unwrap();
		let candidate = StagedCandidate {
			node,
			action: PlannedAction::MoveToTrash,
			reclaimable_bytes: 16384,
			reason: "test".into(),
			proposed_by_mcp: false,
		};
		let mut basket = CleanupBasket::new();
		basket.stage(tree, candidate.clone()).unwrap();
		let plan = preflight_live_basket(tree, &basket);
		assert!(plan.items[0].is_executable());
		Protection::set(&root, None, Some(Rule::ReadOnly)).unwrap();
		assert!(CleanupBasket::new().stage(tree, candidate).is_err());
		assert!(!preflight_live_basket(tree, &basket).items[0].is_executable());
		for mode in [ExecutionMode::ExecuteDirectDelete, ExecutionMode::HoldInCustody] {
			let summary = execute_cleanup_plan(&plan, tree, mode);
			assert!(matches!(summary.outcomes.as_slice(), [ItemOutcome::SkippedBlocked { .. }]));
			assert_eq!(fs::read(&file).unwrap(), vec![7; 16384]);
		}
		fs::remove_dir_all(root).unwrap();
	}
	#[test]
	fn changed_file_is_excluded_from_live_estimate_even_with_an_older_timestamp() {
		let root = crate::test_dir().join(format!("live_estimate_{}", std::process::id()));
		fs::create_dir_all(&root).unwrap();
		let file = root.join("clip.mp4");
		fs::write(&file, vec![0_u8; 16384]).unwrap();
		let mut report = scan_directory_with_options(&root, &ScanOptions::default()).unwrap();
		report.tree.scanned_at_unix_secs = i64::MAX;
		let tree = &report.tree;
		let node = tree
			.children_of(unstorage_core::NodeId(0))
			.find(|&n| tree.node_name(n) == "clip.mp4")
			.unwrap();
		let mut basket = CleanupBasket::new();
		basket
			.stage(
				tree,
				StagedCandidate {
					node,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: 16384,
					reason: "test".into(),
					proposed_by_mcp: false,
				},
			)
			.unwrap();
		assert!(preflight_live_basket(tree, &basket).items[0].is_executable());
		fs::write(file, b"changed").unwrap();
		let plan = preflight_live_basket(tree, &basket);
		assert!(!plan.items[0].is_executable());
		assert_eq!(plan.executable_trash_bytes, 0);
		fs::remove_dir_all(root).unwrap();
	}

	#[test]
	fn archive_requires_plain_parents() {
		let base = crate::test_dir().join(format!("archive-parents-{}", std::process::id()));
		fs::create_dir_all(&base).unwrap();
		assert!(prepare_archive(&base.join("a/../b/item")).is_err());
		assert!(!base.join("a").exists());
		prepare_archive(&base.join("a/b/item")).unwrap();
		#[cfg(unix)]
		{
			std::os::unix::fs::symlink(base.join("a"), base.join("redirect")).unwrap();
			assert!(prepare_archive(&base.join("redirect/c/item")).is_err());
			assert!(!base.join("a/c").exists());
		}
		fs::remove_dir_all(base).unwrap();
	}
	#[test]
	fn preflight_detects_same_volume_archive_trap_and_toctou_modification() {
		let base = crate::test_dir().join(format!("unstorage_preflight_test_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let src_root = base.join("workspace");
		let same_vol_archive = base.join("same_drive_archive");
		fs::create_dir_all(src_root.join("proj").join("target")).unwrap();
		fs::write(src_root.join("proj").join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
		fs::write(src_root.join("proj").join("target").join("art.rlib"), vec![0_u8; 16_384]).unwrap();

		let mut report = scan_directory_with_options(&src_root, &ScanOptions::default()).unwrap();
		let target_node = (0..report.tree.len())
			.map(|i| unstorage_core::NodeId(u32::try_from(i).unwrap()))
			.find(|&id| report.tree.node_name(id) == "target")
			.unwrap();

		let mut basket = CleanupBasket::new();
		basket
			.stage(
				&report.tree,
				StagedCandidate {
					node: target_node,
					action: PlannedAction::MoveToArchive {
						destination_root: same_vol_archive.to_string_lossy().into_owned(),
					},
					reclaimable_bytes: report.tree.allocated_bytes[target_node.0 as usize],
					reason: "archive test".to_owned(),
					proposed_by_mcp: false,
				},
			)
			.unwrap();

		report.tree.logical_bytes[target_node.0 as usize] = u64::MAX;
		// Force snapshot timestamp slightly into the past so current disk mtime triggers TOCTOU guard too
		report.tree.scanned_at_unix_secs = 1_000_000;
		let plan = preflight_cleanup_basket(&report.tree, &basket, PreflightOptions::default());
		assert_eq!(plan.blocked_item_count, 1);
		assert_eq!(plan.executable_immediate_freed_bytes, 0);
		assert!(plan.items[0].issues.iter().any(|i| matches!(
			i.kind,
			PlanIssueKind::InsufficientDestinationSpace {
				required_bytes: u64::MAX,
				..
			}
		)));
		let kinds: Vec<_> = plan.items[0].issues.iter().map(|i| &i.kind).collect();
		assert!(kinds.iter().any(|k| matches!(k, PlanIssueKind::SameVolumeArchiveZeroGain { .. })));
		assert!(kinds.iter().any(|k| matches!(k, PlanIssueKind::ModifiedSinceSnapshot { .. })));

		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn direct_delete_refuses_protected_roots_and_preserves_shared_temp_container() {
		let nothing = Scanned::on_disk(Path::new("nowhere"), i64::MAX);
		assert!(delete_path_directly_guarded(Path::new(r"C:\Windows\Temp"), &nothing).is_err());
		assert!(delete_path_directly_guarded(Path::new(r"C:\Users\alice"), &nothing).is_err());
		assert!(delete_path_directly_guarded(Path::new(r"C:\Program Files\App"), &nothing).is_err());

		let base = crate::test_dir().join(format!("unstorage_direct_del_test_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let fake_temp = base.join("DXCache");
		let build_target = base.join("proj").join("target");
		fs::create_dir_all(fake_temp.join("sub")).unwrap();
		fs::create_dir_all(&build_target).unwrap();
		fs::write(fake_temp.join("a.tmp"), vec![1_u8; 2048]).unwrap();
		fs::write(fake_temp.join("sub").join("b.tmp"), vec![2_u8; 4096]).unwrap();
		fs::write(build_target.join("crate.rlib"), vec![3_u8; 8192]).unwrap();

		// Container `DXCache` itself stays alive while all contents inside are swept!
		let temp_done = delete_path_directly_guarded(&fake_temp, &Scanned::on_disk(&fake_temp, i64::MAX)).unwrap();
		assert_eq!(temp_done.bytes, 6144);
		assert_eq!(temp_done.locked_count, 0);
		assert!(fake_temp.is_dir());
		assert_eq!(fs::read_dir(&fake_temp).unwrap().count(), 0);

		// Standalone `target` directory is completely removed along with its contents!
		let tgt_done = delete_path_directly_guarded(&build_target, &Scanned::on_disk(&build_target, i64::MAX)).unwrap();
		assert_eq!(tgt_done.bytes, 8192);
		assert_eq!(tgt_done.locked_count, 0);
		assert!(!build_target.exists());

		// Nested `apps/windows/target/debug/incremental` must NOT be falsely blocked as an OS `Windows` root!
		let nested_win = base.join("apps").join("windows").join("target").join("debug").join("incremental");
		fs::create_dir_all(&nested_win).unwrap();
		fs::write(nested_win.join("dep.o"), vec![4_u8; 4096]).unwrap();
		let win_done = delete_path_directly_guarded(&nested_win, &Scanned::on_disk(&nested_win, i64::MAX)).unwrap();
		assert_eq!(win_done.bytes, 4096);
		assert_eq!(win_done.locked_count, 0);
		assert!(!nested_win.exists());

		#[cfg(not(windows))]
		assert!(delete_path_directly_guarded(Path::new("/etc/passwd"), &nothing).is_err());

		let _ = fs::remove_dir_all(&base);
	}

	/// Run on purpose with `cargo test -- --ignored recycle_bin`; it leaves one tiny folder in the user's Recycle Bin.
	#[cfg(windows)]
	#[test]
	#[ignore = "moves a real folder into the Recycle Bin"]
	fn recycle_bin_receives_the_whole_folder() {
		let base = crate::test_dir().join(format!("unstorage_bin_test_{}", std::process::id()));
		let item = base.join("it's a 試験 $dir");
		fs::create_dir_all(&item).unwrap();
		fs::write(item.join("a.txt"), "12345").unwrap();
		let done = move_path_to_system_trash(&item, &Scanned::on_disk(&item, i64::MAX)).unwrap();
		assert_eq!((done.bytes, done.locked_count), (5, 0));
		assert!(!item.exists());
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn temporary_files_inside_wsl_need_seven_idle_days() {
		assert_eq!(wsl_temp_around("/tmp/job/out/a.o").as_deref(), Some("/tmp/job"));
		assert_eq!(wsl_temp_around("/home/me/app/tmp").as_deref(), Some("/home/me/app/tmp"));
		assert_eq!(wsl_temp_around("/home/me/app/target"), None);
	}

	#[test]
	fn wsl_distro_is_matched_by_exact_folder() {
		let map = [
			("c:/wsl/ubuntu/ext4.vhdx".to_owned(), "Ubuntu".to_owned()),
			("c:/wsl/ubuntu-22.04/ext4.vhdx".to_owned(), "Ubuntu-22.04".to_owned()),
		];
		let find = |p: &str| match_wsl_distro(&map, p).unwrap();
		assert_eq!(find("c:/wsl/ubuntu-22.04/ext4.vhdx").as_deref(), Some("Ubuntu-22.04"));
		assert_eq!(find("c:/wsl/ubuntu/ext4.vhdx").as_deref(), Some("Ubuntu"));
		assert_eq!(find("c:/wsl/ubuntu-24.04/ext4.vhdx"), None);
		// A copy next to the disk belongs to nobody.
		assert_eq!(find("c:/wsl/ubuntu/ext4-backup.vhdx"), None);
		let twice = [map[0].clone(), ("c:/wsl/ubuntu/ext4.vhdx".to_owned(), "Copy".to_owned())];
		assert!(match_wsl_distro(&twice, "c:/wsl/ubuntu/ext4.vhdx").is_err());
	}

	#[test]
	fn a_registration_names_its_disk_image() {
		let text = "HKEY_CURRENT_USER\\X\\{1}\r\n    DistributionName    REG_SZ    My Linux\r\n    BasePath    REG_SZ    \\\\?\\C:\\WSL\\One\r\n\
			HKEY_CURRENT_USER\\X\\{2}\r\n    VhdFileName    REG_SZ    data.vhdx\r\n    DistributionName    REG_SZ    Two\r\n    BasePath    REG_SZ    D:\\Two\r\n\
			HKEY_CURRENT_USER\\X\\{3}\r\n    BasePath    REG_SZ    D:\\Nameless\r\n";
		assert_eq!(
			parse_wsl_registrations(text),
			[
				("c:/wsl/one/ext4.vhdx".to_owned(), "My Linux".to_owned()),
				("d:/two/data.vhdx".to_owned(), "Two".to_owned())
			]
		);
	}

	#[test]
	fn compaction_worker_quotes_the_path_and_never_stops_all_of_wsl() {
		let script = compaction_worker(r"C:\it's here\ext4.vhdx");
		assert!(script.contains(r"$v='C:\it''s here\ext4.vhdx'"));
		assert!(!script.contains("--shutdown"));
		assert!(WSL_CHECK.contains("-newerct"));
	}

	#[test]
	fn plan_refuses_a_cargo_target_that_holds_other_files() {
		let base = crate::test_dir().join(format!("unstorage_foreign_test_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let target = base.join("app").join("target");
		fs::create_dir_all(target.join("debug").join("deps")).unwrap();
		fs::create_dir_all(target.join("tmp")).unwrap();
		fs::write(base.join("app").join("Cargo.toml"), "[package]").unwrap();
		fs::write(target.join("debug").join(".cargo-lock"), "").unwrap();
		fs::write(target.join("debug").join("deps").join("a.rlib"), vec![0_u8; 8192]).unwrap();
		fs::write(target.join("tmp").join("exported.unavatar"), vec![0_u8; 8192]).unwrap();
		let report = scan_directory_with_options(&base, &ScanOptions::default()).unwrap();
		let node = report.tree.resolve_subpath("app/target").unwrap();
		let mut basket = CleanupBasket::new();
		basket
			.stage(
				&report.tree,
				StagedCandidate {
					node,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: 16_384,
					reason: "test".to_owned(),
					proposed_by_mcp: false,
				},
			)
			.unwrap();
		let plan = preflight_cleanup_basket(
			&report.tree,
			&basket,
			PreflightOptions {
				allow_modified_since_scan: true,
			},
		);
		let done = execute_cleanup_plan(&plan, &report.tree, ExecutionMode::ExecuteDirectDelete);
		assert_eq!((done.succeeded_count, done.direct_freed_bytes), (0, 0));
		assert!(target.join("tmp").join("exported.unavatar").exists());
		let _ = fs::remove_dir_all(&base);
	}
}

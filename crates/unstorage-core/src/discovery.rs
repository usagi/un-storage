//! Transparent, non-presumptuous 3-tier Tidying Discovery & Surgical Rust `target/` Trim Engine.
//!
//! Design Philosophy:
//! - Never label user documents, media, saves, or unplayed backlog games as "Junk (ゴミ)".
//! - Separate every suggestion into 3 explicit [`TrustTier`]s:
//!   1. [`TrustTier::DirectBasketSafe`]: Mechanically regenerable caches (with granular Rust `target/` surgical options).
//!   2. [`TrustTier::HumanReviewTray`]: Never auto-staged for deletion! Surfaces hard-to-notice items (`Downloads`
//!      installers / extracted-sibling archives / scattered PDFs & spreadsheets, `Documents` game screenshot folders,
//!      unusually large protected `AppData` `Saves/`, sequential experiment run series, model weight checkpoints, and linked Git worktrees).
//!   3. [`TrustTier::ExternalToolHandoff`]: Managed by external launchers/tools (`rustup`, `conda`/`mamba`, `Steam` etc.).
//! - Every [`DiscoveryInsight`] includes a stable `rule_id`, explicit `target_nodes` / `excluded_nodes`, deduplicated
//!   `allocated_bytes` vs `reclaimable_bytes` (`is_estimated`), and a plain-language `detection_recipe` proving that
//!   **zero file contents were read**.

use std::collections::{HashMap, HashSet};

use crate::cargo_output::analyze_cargo_output;
use crate::temp::{idle_temp_parts, removable_bytes};
use crate::{ArenaTree, ClassificationEvidence, NodeFlags, NodeId, ReclaimCategory, format_bytes};
use crate::{pick, say};

/// Below this, idle temporary files are not worth a row.
const MIN_IDLE_TEMP_BYTES: u64 = 16 << 20;

/// Explicit trust boundary separating auto-safe caches from human review trays and external tool handoffs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrustTier {
	/// Pure regenerable cache or virtual-disk slack safe to stage into [`crate::CleanupBasket`].
	DirectBasketSafe,
	/// Human review & tidying tray (never auto-staged for deletion; user chooses whether to open, move, or stage).
	HumanReviewTray,
	/// Managed by an official external launcher or CLI tool; hand off rather than deleting files directly.
	ExternalToolHandoff,
}

impl TrustTier {
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::DirectBasketSafe => "direct_basket_safe",
			Self::HumanReviewTray => "human_review_tray",
			Self::ExternalToolHandoff => "external_tool_handoff",
		}
	}
}

/// Specific discovery pattern category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InsightKind {
	SystemRecycleBin,
	WindowsUpdateAndSystemTemp,
	GpuDriverInstallerAndCache,
	SystemStorageFootprintGuide,
	RustTargetSurgical,
	RegenerableBuildOrAppCache,
	DownloadsInstallers,
	DownloadsExtractedArchive,
	DownloadsLargeFiles,
	DownloadsDocumentBundle,
	GameMediaInDocuments,
	AppDataOversizedProtected,
	SequentialRunSeries,
	DerivedGitWorktree,
	ModelWeightsCluster,
	ToolchainMultipleVersions,
	CondaEnvironmentHandoff,
}

/// A single transparent, fact-based storage suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryInsight {
	/// Stable machine-readable rule identifier (for UI inspection & MCP filtering).
	pub rule_id: &'static str,
	pub tier: TrustTier,
	pub kind: InsightKind,
	pub node: Option<NodeId>,
	pub path: String,
	/// Physical occupied bytes on disk (deduplicated).
	pub allocated_bytes: u64,
	/// Estimated or exact reclaimable bytes (`0` when protected or purely organizational review).
	pub reclaimable_bytes: u64,
	/// `true` when `reclaimable_bytes` is a conservative estimate or depends on user/option selection.
	pub is_estimated: bool,
	pub item_count: u32,
	/// Primary candidate nodes covered by this insight.
	pub target_nodes: Vec<NodeId>,
	/// Explicitly excluded sibling/child nodes and their protection reasons.
	pub excluded_nodes: Vec<(NodeId, &'static str)>,
	/// Neutral, factual description (never calls user files "junk").
	pub factual_title: String,
	/// 1-line explanation of *how* this was detected (including confirmation that file contents were not read).
	pub detection_recipe: String,
	/// Recommended next action or surgical option summary.
	pub suggested_action: String,
}

/// The default interaction allowed from a suggestion. A size estimate never grants an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guidance {
	Rebuild,
	Download,
	Move,
	Inspect,
	Manager,
	Protected,
}
impl Guidance {
	#[must_use]
	pub const fn key(self) -> &'static str {
		match self {
			Self::Rebuild => "rebuild",
			Self::Download => "download",
			Self::Move => "move",
			Self::Inspect => "inspect",
			Self::Manager => "manager",
			Self::Protected => "protected",
		}
	}
	#[must_use]
	pub const fn label(self, ja: bool) -> &'static str {
		let (j, e) = match self {
			Self::Rebuild => ("再生成", "Rebuild"),
			Self::Download => ("再取得に注意", "May download again"),
			Self::Move => ("退避を検討", "Consider moving"),
			Self::Inspect => ("内容を確認", "Inspect"),
			Self::Manager => ("管理元で確認", "Use manager"),
			Self::Protected => ("保護", "Protected"),
		};
		if ja { j } else { e }
	}
}
impl DiscoveryInsight {
	#[must_use]
	pub fn guidance(&self, tree: &ArenaTree) -> Guidance {
		use ClassificationEvidence as E;
		use InsightKind as K;
		if self.tier == TrustTier::ExternalToolHandoff || self.kind == K::SystemRecycleBin {
			return Guidance::Manager;
		}
		if self.kind == K::AppDataOversizedProtected {
			return Guidance::Protected;
		}
		if self.target_nodes.iter().any(|n| tree.flags[n.0 as usize].covers_managed_data()) {
			return Guidance::Protected;
		}
		if matches!(
			self.kind,
			K::GameMediaInDocuments
				| K::ModelWeightsCluster
				| K::DownloadsInstallers
				| K::DownloadsExtractedArchive
				| K::DownloadsLargeFiles
		) {
			return Guidance::Move;
		}
		if self.kind == K::RegenerableBuildOrAppCache
			&& let Some(n) = self.node
		{
			match tree.evidence[n.0 as usize] {
				E::VrchatDownloadCache | E::NodeModulesWithPackageJson | E::CargoRegistryExtractedSrc => return Guidance::Download,
				E::PythonVirtualEnv if self.tier == TrustTier::HumanReviewTray => return Guidance::Inspect,
				E::BuildToolCache if !matches!(tree.node_name(n), ".next" | ".nuxt" | ".turbo" | "CMakeFiles") => return Guidance::Inspect,
				E::PythonToolCache if tree.node_name(n) == ".tox" => return Guidance::Download,
				_ => {}
			}
		}
		if self.tier == TrustTier::DirectBasketSafe && self.reclaimable_bytes > 0 {
			Guidance::Rebuild
		} else {
			Guidance::Inspect
		}
	}
}

/// Explicit retention reason for a kept Rust `target/<profile>` directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptProfileReason {
	pub profile_name: String,
	pub allocated_bytes: u64,
	pub reason: String,
}

/// Three-granularity surgical cleanup breakdown for a Rust `target/` (or Cargo `CARGO_TARGET_DIR`) directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustTargetTrimPlan {
	pub target_node: NodeId,
	pub target_path: String,
	/// Option 1: Everything Cargo wrote (`cargo clean` equivalent that leaves foreign files in place).
	pub full_clean_bytes: u64,
	pub full_clean_nodes: Vec<NodeId>,
	pub full_clean_impact: &'static str,
	/// Option 2: Everything except built programs and the libraries next to them, in every profile.
	pub intermediate_bytes: u64,
	pub intermediate_nodes: Vec<NodeId>,
	pub intermediate_impact: &'static str,
	pub program_nodes: Vec<NodeId>,
	pub program_bytes: u64,
	/// Automatic choice between options 1 and 2: profiles untouched for `active_window_days` keep only their programs,
	/// the others lose only their incremental caches.
	pub dormant_profiles_bytes: u64,
	pub dormant_profile_nodes: Vec<NodeId>,
	pub kept_active_profiles: Vec<String>,
	pub kept_profile_reasons: Vec<KeptProfileReason>,
	pub dormant_profiles_impact: &'static str,
	/// Option 3: Remove only `*/incremental` caches while keeping `deps/`, `build/`, and binaries intact.
	pub incremental_only_bytes: u64,
	pub incremental_nodes: Vec<NodeId>,
	pub incremental_only_impact: &'static str,
	/// Entries Cargo did not demonstrably create. No option ever includes them.
	pub foreign_nodes: Vec<NodeId>,
	pub foreign_bytes: u64,
}

impl RustTargetTrimPlan {
	/// What to take when the user ticks the folder without choosing an option. Never includes a built program.
	#[must_use]
	pub fn default_nodes(&self) -> (&[NodeId], u64, &'static str) {
		if self.dormant_profiles_bytes > 0 {
			(
				&self.dormant_profile_nodes,
				self.dormant_profiles_bytes,
				self.dormant_profiles_impact,
			)
		} else {
			(&self.intermediate_nodes, self.intermediate_bytes, self.intermediate_impact)
		}
	}

	/// Whether nobody built here for `active_window_days`.
	#[must_use]
	pub fn is_idle(&self) -> bool {
		self.kept_active_profiles.is_empty()
	}
}

/// Thresholds for [`discover_insights`].
#[derive(Debug, Clone, Copy)]
pub struct DiscoveryOptions {
	pub now_unix_secs: i64,
	/// Days within which a Rust `target/<profile>` is considered actively warm (default: 7 days).
	pub active_profile_days: u32,
	/// Minimum size for an `AppData` `Saves`/`profiles` directory to trigger an oversized spotlight (default: 2 GiB).
	pub appdata_save_anomaly_bytes: u64,
	/// Minimum sibling count to group numbered/dated trial directories as a series (default: 5).
	pub min_series_siblings: usize,
	/// Exclude dot-prefixed directories (`.local`, `.target`, `.cargo`, `.venv`, `.next`, etc.) from automatic
	/// discovery suggestions by default. Linux XDG `~/.local/share/Trash` and read-only protected handoffs remain visible.
	pub exclude_dot_dirs: bool,
	/// Maximum insights returned (default: 60).
	pub limit: usize,
}

impl Default for DiscoveryOptions {
	fn default() -> Self {
		Self {
			now_unix_secs: 0,
			active_profile_days: 7,
			appdata_save_anomaly_bytes: 2 * 1024 * 1024 * 1024,
			min_series_siblings: 5,
			exclude_dot_dirs: true,
			limit: 250,
		}
	}
}

/// Analyzes a Rust `target/` (or detached Cargo build) node into 3 strictly nested cleanup stages
/// (`Stage 1: incremental_only` ⊆ `Stage 2: intermediate` ⊆ `Stage 3: full_clean`):
/// - **Stage 1 (`incremental_only_*`)**: Only `*/incremental` caches (smallest, fastest rebuild).
/// - **Stage 2 (`intermediate_*`)**: Stage 1 **plus** everything a built program does not need in order to run.
/// - **Stage 3 (`full_clean_*`)**: Every Cargo-owned entry including `release` and active `deps` (maximum space).
///
/// Files that Cargo did not demonstrably create are listed in `foreign_nodes` and excluded from every stage.
#[must_use]
pub fn analyze_rust_target_trim(tree: &ArenaTree, target_node: NodeId, now_unix_secs: i64, active_window_days: u32) -> RustTargetTrimPlan {
	let active_cutoff_secs = i64::from(active_window_days) * 86_400;

	let output = analyze_cargo_output(tree, target_node);
	let size_of = |nodes: &[NodeId]| {
		nodes
			.iter()
			.fold(0_u64, |sum, n| sum.saturating_add(tree.allocated_bytes[n.0 as usize]))
	};
	let mut dormant_profile_nodes = Vec::new();
	let mut kept_active_profiles = Vec::new();
	let mut kept_profile_reasons = Vec::new();
	let mut incremental_nodes = Vec::new();
	let mut intermediate_nodes = Vec::new();
	let mut program_nodes = Vec::new();

	for profile in &output.profiles {
		let p_idx = profile.node.0 as usize;
		let removable = profile.removable_nodes();
		if size_of(&removable) == 0 {
			continue;
		}
		let incremental: Vec<NodeId> = profile
			.owned
			.iter()
			.copied()
			.filter(|&n| tree.node_name(n) == "incremental" && tree.allocated_bytes[n.0 as usize] > 0)
			.collect();
		incremental_nodes.extend_from_slice(&incremental);
		let intermediate = profile.intermediate_nodes(tree);
		intermediate_nodes.extend_from_slice(&intermediate);
		program_nodes.extend(profile.program_nodes(tree));

		let mtime = tree.mtime_unix_secs[p_idx];
		let keep_reason = if now_unix_secs <= 0 || mtime <= 0 {
			Some(say!(
				"最終更新時刻が不明なため安全側で温存",
				"kept to be safe because its date is unknown"
			))
		} else if now_unix_secs.saturating_sub(mtime) <= active_cutoff_secs {
			Some(say!(
				"直近 {active_window_days} 日以内に更新あり（deps・実行ファイルを温存）",
				"changed within the last {active_window_days} days (deps and programs stay)"
			))
		} else {
			None
		};
		if let Some(reason) = keep_reason {
			kept_active_profiles.push(profile.label.clone());
			// A profile in use keeps its `deps`, so that the next build stays fast.
			kept_profile_reasons.push(KeptProfileReason {
				profile_name: profile.label.clone(),
				allocated_bytes: tree.allocated_bytes[p_idx].saturating_sub(size_of(&incremental)),
				reason,
			});
			dormant_profile_nodes.extend(incremental);
		} else {
			dormant_profile_nodes.extend(intermediate);
		}
	}

	let full_clean_nodes = output.removable_nodes(target_node);
	let foreign_nodes = output.foreign_nodes();
	RustTargetTrimPlan {
		target_node,
		target_path: tree.node_path(target_node),
		full_clean_bytes: size_of(&full_clean_nodes),
		full_clean_nodes,
		full_clean_impact: if foreign_nodes.is_empty() {
			pick(
				"release バイナリも含め target 全体を整理（次回はフルビルド）",
				"Clears all of target, release programs included (the next build is a full one)",
			)
		} else {
			pick(
				"release を含む cargo の生成物だけを整理し、ほかのファイルは残す（次回はフルビルド）",
				"Clears only what Cargo made, release included, and keeps other files (the next build is a full one)",
			)
		},
		intermediate_bytes: size_of(&intermediate_nodes),
		intermediate_nodes,
		intermediate_impact: pick(
			"ビルド済みの実行ファイルを残し、途中の物をすべて整理（次回はフルビルド）",
			"Keeps the finished programs and clears everything in between (the next build is a full one)",
		),
		program_bytes: size_of(&program_nodes),
		program_nodes,
		dormant_profiles_bytes: size_of(&dormant_profile_nodes),
		dormant_profile_nodes,
		kept_active_profiles,
		kept_profile_reasons,
		dormant_profiles_impact: pick(
			"増分キャッシュと、しばらく使っていないビルドの途中の物を整理（実行ファイルは残します）",
			"Clears incremental caches and the intermediate files of builds not used lately (programs stay)",
		),
		incremental_only_bytes: size_of(&incremental_nodes),
		incremental_nodes,
		incremental_only_impact: pick(
			"増分キャッシュのみ整理（実行バイナリと外部クレート deps はすべて温存）",
			"Clears incremental caches only (programs and dependencies stay)",
		),
		foreign_bytes: size_of(&foreign_nodes),
		foreign_nodes,
	}
}

/// Scans an [`ArenaTree`] for transparent 3-tier discovery insights without reading any file contents.
#[must_use]
pub fn discover_insights(tree: &ArenaTree, options: DiscoveryOptions) -> Vec<DiscoveryInsight> {
	let Some(root) = tree.root_id() else {
		return Vec::new();
	};
	let now = if options.now_unix_secs > 0 {
		options.now_unix_secs
	} else {
		tree.scanned_at_unix_secs
	};
	let opts = DiscoveryOptions {
		now_unix_secs: now,
		..options
	};

	let mut out = Vec::new();
	walk_discovery(tree, root, false, false, opts, &mut out);
	// Temporary files count only as far as nobody uses them.
	let rules = crate::protection::Protection::load();
	out.retain_mut(|insight| {
		if rules.active()
			&& (if insight.target_nodes.is_empty() {
				rules.blocks(std::path::Path::new(&insight.path), false)
			} else {
				insight
					.target_nodes
					.iter()
					.any(|n| rules.blocks(std::path::Path::new(&tree.node_path(*n)), false))
			}) {
			return false;
		}
		if insight.target_nodes.iter().any(|n| tree.flags[n.0 as usize].covers_managed_data())
			|| (insight.target_nodes.is_empty()
				&& insight
					.node
					.is_some_and(|n| tree.flags[n.0 as usize].covers_managed_data() && insight.reclaimable_bytes > 0))
		{
			return false;
		}
		let Some(node) = insight.node.filter(|&n| idle_temp_parts(tree, n).is_some()) else {
			return true;
		};
		insight.reclaimable_bytes = insight.reclaimable_bytes.min(removable_bytes(tree, node));
		insight.reclaimable_bytes >= MIN_IDLE_TEMP_BYTES
	});

	for item in &mut out {
		match item.guidance(tree) {
			Guidance::Download => {
				item.tier = TrustTier::HumanReviewTray;
				item.suggested_action = say!(
					"再取得や環境の再構築が必要になる場合があります。管理元と中身を確認してください。",
					"May require downloading files or rebuilding the environment. Check the contents and the application first."
				);
			}
			Guidance::Inspect | Guidance::Protected if item.tier != TrustTier::ExternalToolHandoff => {
				item.tier = TrustTier::HumanReviewTray;
				item.reclaimable_bytes = 0;
				if item.kind == InsightKind::RegenerableBuildOrAppCache {
					item.suggested_action = say!(
						"再生成できるかは未確認です。中身を確認してください。",
						"Rebuildability is unverified. Inspect the contents."
					);
				}
			}
			_ => {}
		}
	}
	out.sort_by(|a, b| {
		b.allocated_bytes
			.cmp(&a.allocated_bytes)
			.then_with(|| b.item_count.cmp(&a.item_count))
	});

	// Category-fair cap: never let hundreds of `RustTargetSurgical` / `RegenerableBuildOrAppCache` entries
	// evict OS Recycle Bin, Windows Update / Windows.old, GPU Driver leftovers, Downloads, or System Footprint guides!
	if out.len() > opts.limit {
		let mut essential = Vec::new();
		let mut bulk_caches = Vec::new();
		for item in out {
			if matches!(item.kind, InsightKind::RustTargetSurgical | InsightKind::RegenerableBuildOrAppCache) {
				bulk_caches.push(item);
			} else {
				essential.push(item);
			}
		}
		let remaining_budget = opts.limit.saturating_sub(essential.len());
		bulk_caches.truncate(remaining_budget);
		essential.extend(bulk_caches);
		essential.sort_by(|a, b| {
			b.allocated_bytes
				.cmp(&a.allocated_bytes)
				.then_with(|| b.item_count.cmp(&a.item_count))
		});
		return essential;
	}
	out
}

/// Returns `true` for caches recognized by a marker file whose directory commonly also holds hand-placed files.
pub(crate) fn may_hold_user_files(tree: &ArenaTree, node: NodeId) -> bool {
	let child_names = || tree.children_of(node).map(|c| tree.node_name(c));
	match tree.evidence[node.0 as usize] {
		ClassificationEvidence::BuildToolCache => child_names().any(|n| n == "CMakeCache.txt"),
		ClassificationEvidence::NodeModulesStandalone | ClassificationEvidence::VrchatDownloadCache => true,
		ClassificationEvidence::PythonVirtualEnv => child_names().any(|n| {
			!matches!(
				n.to_ascii_lowercase().as_str(),
				"pyvenv.cfg"
					| "lib"
					| "lib64"
					| "bin"
					| "scripts"
					| "include"
					| "share"
					| "etc"
					| "man"
					| "cachedir.tag"
					| ".gitignore"
					| ".lock"
			)
		}),
		_ => false,
	}
}

#[allow(clippy::too_many_lines)]
fn walk_discovery(
	tree: &ArenaTree,
	node: NodeId,
	in_appdata: bool,
	in_documents: bool,
	opts: DiscoveryOptions,
	out: &mut Vec<DiscoveryInsight>,
) {
	let idx = node.0 as usize;
	let flags = tree.flags[idx];
	if flags.contains(NodeFlags::IS_OWNED)
		|| flags.contains(NodeFlags::IS_PLAYER_DATA)
		|| flags.contains(NodeFlags::ACCESS_DENIED)
		|| flags.contains(NodeFlags::IS_SENSITIVE_DIR)
	{
		return;
	}

	let name = tree.node_name(node);
	let bytes = tree.allocated_bytes[idx];
	let parent = tree.parent.get(idx).copied().unwrap_or(NodeId::NONE);
	let parent_name = if parent.is_some() { tree.node_name(parent) } else { "" };
	let grandparent = if parent.is_some() {
		tree.parent.get(parent.0 as usize).copied().unwrap_or(NodeId::NONE)
	} else {
		NodeId::NONE
	};
	let grandparent_name = if grandparent.is_some() { tree.node_name(grandparent) } else { "" };
	let is_root_child = parent == NodeId(0);

	// Non-directory special system/virtual-disk nodes (`hiberfil.sys`, `MEMORY.DMP`, `[vhdx-unreclaimed-slack]`)
	if !flags.contains(NodeFlags::IS_DIR) {
		if name == "[vhdx-unreclaimed-slack]" && bytes >= 64 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "system.vhdx_slack",
				tier: TrustTier::ExternalToolHandoff,
				kind: InsightKind::SystemStorageFootprintGuide,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: false,
				item_count: 1,
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"WSL2 仮想ディスクの未回収余白 (VHDX スラック)",
					"Unused space in a WSL2 virtual disk (VHDX slack)"
				),
				detection_recipe: say!(
					"検出根拠: VHDX ホスト割当量と WSL2 ゲスト ext4 実使用量の差分（中身未読取）",
					"Found by: size of the VHDX on the host minus what ext4 uses inside (contents not read)"
				),
				suggested_action: say!(
					"ファイルを1つも消さず、仮想ディスクを縮めるだけで回収できます",
					"Comes back by shrinking the virtual disk, without deleting a single file"
				),
			});
		} else if is_root_child && name.eq_ignore_ascii_case("hiberfil.sys") && bytes >= 512 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "system.hiberfil",
				tier: TrustTier::ExternalToolHandoff,
				kind: InsightKind::SystemStorageFootprintGuide,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: true,
				item_count: 1,
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!("Windows 休止状態ファイル (hiberfil.sys)", "Windows hibernation file (hiberfil.sys)"),
				detection_recipe: say!(
					"検出根拠: システムドライブ直下の休止状態予約ファイルサイズのみ",
					"Found by: size of the hibernation file at the top of the system drive"
				),
				suggested_action: say!(
					"休止状態を使わないデスクトップ機なら、管理者ターミナルで `powercfg /h off` を実行すると即座にこの容量が空きます",
					"On a desktop PC that never hibernates, `powercfg /h off` in an administrator terminal frees this space at once"
				),
			});
		} else if parent_name.eq_ignore_ascii_case("Windows") && name.eq_ignore_ascii_case("MEMORY.DMP") && bytes >= 64 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "system.windows_memory_dmp",
				tier: TrustTier::ExternalToolHandoff,
				kind: InsightKind::WindowsUpdateAndSystemTemp,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: false,
				item_count: 1,
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"Windows カーネルメモリダンプ (MEMORY.DMP)",
					"Windows kernel memory dump (MEMORY.DMP)"
				),
				detection_recipe: say!(
					"検出根拠: Windows 直下のブルースクリーン診断ダンプファイル",
					"Found by: blue screen dump file in the Windows folder"
				),
				suggested_action: say!(
					"Windows 標準の「一時ファイル削除」設定またはディスククリーンアップから安全に削除できます",
					"Safe to remove with \"Temporary files\" in Windows Settings or with Disk Cleanup"
				),
			});
		}
		return;
	}

	// Protected dot-directories: never descend into `.target/` (e.g. SDKs/activation) or project `.local/`
	// (distinct from Linux XDG `~/.local/share/Trash`).
	if name.eq_ignore_ascii_case(".target") || name == crate::CUSTODY_DIR_NAME {
		return;
	}
	if name == ".local" {
		let has_xdg_share = tree
			.children_of(node)
			.any(|child| tree.flags[child.0 as usize].contains(NodeFlags::IS_DIR) && tree.node_name(child) == "share");
		if !has_xdg_share {
			return;
		}
	}
	if name == "registry" && parent_name.eq_ignore_ascii_case(".cargo") {
		if bytes >= 256 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "toolchain.cargo_registry_shared",
				tier: TrustTier::ExternalToolHandoff,
				kind: InsightKind::ToolchainMultipleVersions,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: 0,
				is_estimated: true,
				item_count: tree.descendant_count[idx],
				target_nodes: Vec::new(),
				excluded_nodes: vec![(node, "shared Cargo crate registry protected against automatic cleanup")],
				factual_title: say!("共有 Cargo クレートキャッシュ (.cargo/registry · {})", "Shared Cargo crate cache (.cargo/registry · {})", format_bytes(bytes)),
				detection_recipe: say!("検出根拠: .cargo/registry 配下の共有クレート保管領域（中身未読取）", "Found by: shared crate storage under .cargo/registry (contents not read)"),
				suggested_action:
					say!("削除すると稼働中・オフラインの Cargo ビルドが失敗するため自動掃除から保護済みです（整理する場合は全ビルド停止後に `cargo cache` 等で確認）", "Kept out of automatic cleanup, because running or offline builds would fail without it (to clear it, stop all builds and use a tool such as `cargo cache`)"),
			});
		}
		return;
	}

	// Default-ON dot-directory exclusion: skip `.venv`, `.next`, `.gradle`, `.cache`, `.config`, etc.
	// Only follow the exact safe read-only / XDG Trash exceptions (`~/.local/share/Trash`, `.cargo/registry`, `.rustup/toolchains`).
	if opts.exclude_dot_dirs && name.starts_with('.') {
		if name == ".local" {
			for child in tree.children_of(node) {
				if tree.flags[child.0 as usize].contains(NodeFlags::IS_DIR) && tree.node_name(child) == "share" {
					for sub in tree.children_of(child) {
						if tree.flags[sub.0 as usize].contains(NodeFlags::IS_DIR) && tree.node_name(sub) == "Trash" {
							walk_discovery(tree, sub, in_appdata, in_documents, opts, out);
						}
					}
				}
			}
		} else if name.eq_ignore_ascii_case(".cargo") {
			for child in tree.children_of(node) {
				if tree.flags[child.0 as usize].contains(NodeFlags::IS_DIR) && tree.node_name(child) == "registry" {
					walk_discovery(tree, child, in_appdata, in_documents, opts, out);
				}
			}
		} else if name == ".rustup" {
			for child in tree.children_of(node) {
				if tree.flags[child.0 as usize].contains(NodeFlags::IS_DIR) && tree.node_name(child) == "toolchains" {
					inspect_rustup_toolchains(tree, child, out);
				}
			}
		}
		return;
	}

	// 0a. OS Recycle Bin / XDG FreeDesktop Trash (`$Recycle.Bin`, `share/Trash`)
	let is_windows_recycle_bin = is_root_child && name.eq_ignore_ascii_case("$Recycle.Bin");
	let is_unix_trash = name == "Trash" && parent_name == "share" && grandparent_name == ".local";
	if (is_windows_recycle_bin || is_unix_trash) && bytes >= 1024 * 1024 {
		out.push(DiscoveryInsight {
			rule_id: "system.recycle_bin",
			tier: TrustTier::DirectBasketSafe,
			kind: InsightKind::SystemRecycleBin,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: false,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"ごみ箱に溜まっている削除済みデータ ({name})",
				"Deleted data in the Recycle Bin ({name})"
			),
			detection_recipe: say!(
				"検出根拠: OS ごみ箱フォルダの物理占有サイズ合計のみ（ファイル中身は未読取）",
				"Found by: total size of the Recycle Bin folder (contents not read)"
			),
			suggested_action: say!(
				"「ごみ箱を空にする」を押すと、今すぐこの容量すべてがドライブの空き容量として回復します",
				"Emptying the Recycle Bin gives all of this space back at once"
			),
		});
		return;
	}

	// 0b. Old Windows installations & Windows Update temporary staging (`Windows.old`, `$WINDOWS.~BT`, `SoftwareDistribution\Download`, `DeliveryOptimization`)
	if is_root_child
		&& matches!(
			name.to_ascii_lowercase().as_str(),
			"windows.old" | "$windows.~bt" | "$windows.~ws" | "$winreagent"
		)
		&& bytes >= 16 * 1024 * 1024
	{
		out.push(DiscoveryInsight {
			rule_id: "system.windows_old",
			tier: TrustTier::ExternalToolHandoff,
			kind: InsightKind::WindowsUpdateAndSystemTemp,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: false,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"旧 Windows アップデートバックアップ・一時展開領域 ({name})",
				"Backup or temporary files of an earlier Windows update ({name})"
			),
			detection_recipe: say!(
				"検出根拠: ドライブ直下の Windows 大型更新バックアップディレクトリ名とサイズのみ",
				"Found by: name and size of the update backup folder at the top of the drive"
			),
			suggested_action: say!(
				"Windows 標準「ストレージ → 一時ファイル」（またはディスククリーンアップ）から安全に削除できます",
				"Safe to remove with \"Storage > Temporary files\" in Windows Settings (or with Disk Cleanup)"
			),
		});
		return;
	}
	if name.eq_ignore_ascii_case("Download")
		&& parent_name.eq_ignore_ascii_case("SoftwareDistribution")
		&& grandparent_name.eq_ignore_ascii_case("Windows")
		&& bytes >= 16 * 1024 * 1024
	{
		out.push(DiscoveryInsight {
			rule_id: "system.windows_update_cache",
			tier: TrustTier::ExternalToolHandoff,
			kind: InsightKind::WindowsUpdateAndSystemTemp,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: false,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Windows Update ダウンロード済み更新キャッシュ (SoftwareDistribution\\Download)",
				"Downloaded Windows updates (SoftwareDistribution\\Download)"
			),
			detection_recipe: say!(
				"検出根拠: Windows Update パッケージ一時保管フォルダの占有サイズのみ",
				"Found by: size of the folder for downloaded update packages"
			),
			suggested_action: say!(
				"Windows 標準「一時ファイル削除」設定を起動して安全にクリーンアップできます",
				"Safe to remove with \"Temporary files\" in Windows Settings"
			),
		});
		return;
	}
	if name.eq_ignore_ascii_case("DeliveryOptimization") && parent_name.eq_ignore_ascii_case("Windows") && bytes >= 16 * 1024 * 1024 {
		out.push(DiscoveryInsight {
			rule_id: "system.windows_delivery_opt",
			tier: TrustTier::ExternalToolHandoff,
			kind: InsightKind::WindowsUpdateAndSystemTemp,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: false,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Windows Update 配信最適化キャッシュ (DeliveryOptimization)",
				"Windows Update delivery cache (DeliveryOptimization)"
			),
			detection_recipe: say!(
				"検出根拠: Windows Update 配信最適化キャッシュフォルダの占有サイズのみ",
				"Found by: size of the Delivery Optimization cache folder"
			),
			suggested_action: say!(
				"Windows 標準「一時ファイル削除」設定からワンクリックで削除できます",
				"One click removes it in \"Temporary files\" in Windows Settings"
			),
		});
		return;
	}
	if ((parent_name.eq_ignore_ascii_case("Windows")
		&& matches!(name.to_ascii_lowercase().as_str(), "temp" | "livekernelreports" | "minidump"))
		|| (name.eq_ignore_ascii_case("WER") && parent_name.eq_ignore_ascii_case("Windows")))
		&& bytes >= 32 * 1024 * 1024
	{
		out.push(DiscoveryInsight {
			rule_id: "system.windows_temp_or_wer",
			tier: TrustTier::ExternalToolHandoff,
			kind: InsightKind::WindowsUpdateAndSystemTemp,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: false,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Windows システム一時・エラー診断レポート ({name})",
				"Windows temporary files and error reports ({name})"
			),
			detection_recipe: say!(
				"検出根拠: OS 一時・診断レポート保管フォルダのサイズ統計のみ",
				"Found by: size of the folders for temporary files and error reports"
			),
			suggested_action: say!(
				"Windows 標準「一時ファイル削除」設定から安全にクリーンアップできます",
				"Safe to remove with \"Temporary files\" in Windows Settings"
			),
		});
		return;
	}

	// 0c. Directly cleanable User / App Temp, CrashDumps, Updater leftovers (`AppData\Local\Temp`, `CrashDumps`, `iTunes\* Temporary Files`)
	let is_vhdx_guest_early = tree.is_virtual_guest_node(node);
	if !is_vhdx_guest_early {
		if name.eq_ignore_ascii_case("Temp")
			&& parent_name.eq_ignore_ascii_case("Local")
			&& grandparent_name.eq_ignore_ascii_case("AppData")
			&& bytes >= 16 * 1024 * 1024
		{
			out.push(DiscoveryInsight {
				rule_id: "system.user_temp",
				tier: TrustTier::DirectBasketSafe,
				kind: InsightKind::WindowsUpdateAndSystemTemp,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: true,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"ユーザー一時ファイル (AppData\\Local\\Temp)",
					"Your temporary files (AppData\\Local\\Temp)"
				),
				detection_recipe: say!(
					"検出根拠: Windows 標準のユーザー一時フォルダ (%TEMP%) の占有サイズ",
					"Found by: size of the standard folder for temporary files (%TEMP%)"
				),
				suggested_action: say!(
					"7日以上使われていない物だけを片付けます（使用中・最近の物は残します）",
					"Clears only what was not used for 7 days (recent files and files in use stay)"
				),
			});
			return;
		}
		if matches!(name.to_ascii_lowercase().as_str(), "crashdumps" | "squirreltemp")
			&& parent_name.eq_ignore_ascii_case("Local")
			&& bytes >= 16 * 1024 * 1024
		{
			out.push(DiscoveryInsight {
				rule_id: "system.user_crashdumps",
				tier: TrustTier::DirectBasketSafe,
				kind: InsightKind::WindowsUpdateAndSystemTemp,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: false,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"アプリのクラッシュダンプ・更新一時残り ({name})",
					"Crash dumps and update leftovers of apps ({name})"
				),
				detection_recipe: say!(
					"検出根拠: AppData\\Local 配下のダンプ・更新一時フォルダの占有サイズ",
					"Found by: size of dump and update folders under AppData\\Local"
				),
				suggested_action: say!(
					"アプリの通常動作には不要な過去ログ・一時データのため、削除して空きを増やせます",
					"Old logs and temporary data that apps do not need to run; deleting them frees space"
				),
			});
			return;
		}
		if matches!(
			name.to_ascii_lowercase().as_str(),
			"ipad temporary files" | "iphone temporary files" | "ipod temporary files"
		) && bytes >= 32 * 1024 * 1024
		{
			out.push(DiscoveryInsight {
				rule_id: "system.apple_update_temp",
				tier: TrustTier::DirectBasketSafe,
				kind: InsightKind::WindowsUpdateAndSystemTemp,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: false,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"iTunes / iOS 更新の一時ファームウェア残り ({name})",
					"Firmware left over from iTunes / iOS updates ({name})"
				),
				detection_recipe: say!(
					"検出根拠: iTunes が端末更新時に展開した一時イメージ保管フォルダ（中身未読取）",
					"Found by: folder in which iTunes unpacks update images (contents not read)"
				),
				suggested_action: say!(
					"バックアップデータではなく更新用の一時展開ファイルの残りのため、削除して空きを回復できます",
					"These are leftovers of updates, not backups; deleting them frees space"
				),
			});
			return;
		}

		// 0d. AMD / NVIDIA / Intel GPU & Chipset Driver Installer Leftovers + Shader Caches!
		if is_root_child
			&& matches!(name.to_ascii_lowercase().as_str(), "amd" | "nvidia" | "intel")
			&& bytes >= 32 * 1024 * 1024
			&& looks_like_root_driver_extractor_dir(tree, node)
		{
			out.push(DiscoveryInsight {
				rule_id: "driver.extracted_root_installer",
				tier: TrustTier::DirectBasketSafe,
				kind: InsightKind::GpuDriverInstallerAndCache,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: false,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"{name} ドライバーインストーラーの展開残り ({})",
					"Unpacked {name} driver installer ({})",
					tree.node_path(node)
				),
				detection_recipe: say!(
					"検出根拠: ドライブ直下にドライバー導入ツールが展開した一時パッケージフォルダ（Git等の開発資産なしを確認）",
					"Found by: folder that a driver installer unpacked at the top of the drive (no Git or other project files in it)"
				),
				suggested_action: say!(
					"導入完了済みのドライバー本体 (Program Files / Windows) には影響せず、削除して空きを増やせます",
					"Installed drivers (Program Files / Windows) are not affected; deleting it frees space"
				),
			});
			return;
		}
		if name.eq_ignore_ascii_case("Downloader") && parent_name.eq_ignore_ascii_case("NVIDIA Corporation") && bytes >= 32 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "driver.nvidia_downloader",
				tier: TrustTier::DirectBasketSafe,
				kind: InsightKind::GpuDriverInstallerAndCache,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: false,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"NVIDIA ドライバー更新のダウンロード済みパッケージ (NVIDIA\\Downloader)",
					"Downloaded NVIDIA driver packages (NVIDIA\\Downloader)"
				),
				detection_recipe: say!(
					"検出根拠: NVIDIA 更新ツールのインストーラーキャッシュフォルダ",
					"Found by: installer cache folder of the NVIDIA updater"
				),
				suggested_action: say!(
					"適用済みの旧ドライバーインストーラーを整理して空き容量を回復できます",
					"Clearing installers of drivers already applied frees space"
				),
			});
			return;
		}
		if name.eq_ignore_ascii_case("Installer2") && parent_name.eq_ignore_ascii_case("NVIDIA Corporation") && bytes >= 32 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "driver.nvidia_installer2",
				tier: TrustTier::ExternalToolHandoff,
				kind: InsightKind::GpuDriverInstallerAndCache,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: true,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"NVIDIA ドライバーのインストーラー履歴保管領域 (Installer2)",
					"Stored NVIDIA driver installers (Installer2)"
				),
				detection_recipe: say!(
					"検出根拠: Program Files\\NVIDIA Corporation\\Installer2 の占有サイズ",
					"Found by: size of Program Files\\NVIDIA Corporation\\Installer2"
				),
				suggested_action: say!(
					"Program Files 配下（管理者権限保護）のため場所を開いて確認できます",
					"It lies under Program Files, which needs administrator rights; open the folder to look at it"
				),
			});
			return;
		}
		if matches!(
			name.to_ascii_lowercase().as_str(),
			"dxcache" | "d3dscache" | "glcache" | "nv_cache" | "optixcache" | "dxccache" | "vkcache"
		) && bytes >= 32 * 1024 * 1024
		{
			let vendor = if parent_name.is_empty() || parent_name.eq_ignore_ascii_case("Local") {
				name.to_owned()
			} else {
				format!("{parent_name} / {name}")
			};
			out.push(DiscoveryInsight {
				rule_id: "driver.gpu_shader_cache",
				tier: TrustTier::DirectBasketSafe,
				kind: InsightKind::GpuDriverInstallerAndCache,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: true,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: say!("GPU シェーダーコンパイルキャッシュ ({vendor})", "GPU shader cache ({vendor})"),
				detection_recipe: say!(
					"検出根拠: DirectX / OpenGL / Vulkan ドライバーのシェーダーキャッシュフォルダ",
					"Found by: shader cache folder of the DirectX / OpenGL / Vulkan driver"
				),
				suggested_action: say!(
					"削除してもゲーム・3Dアプリ起動時に自動再生成されます（現在使用中のファイルは自動スキップ）",
					"Games and 3D apps make it again when they start (files in use are skipped)"
				),
			});
			return;
		}
		if name.eq_ignore_ascii_case("Package Cache") && parent_name.eq_ignore_ascii_case("ProgramData") && bytes >= 256 * 1024 * 1024 {
			out.push(DiscoveryInsight {
				rule_id: "system.package_cache",
				tier: TrustTier::ExternalToolHandoff,
				kind: InsightKind::SystemStorageFootprintGuide,
				node: Some(node),
				path: tree.node_path(node),
				allocated_bytes: bytes,
				reclaimable_bytes: 0,
				is_estimated: true,
				item_count: tree.descendant_count[idx],
				target_nodes: Vec::new(),
				excluded_nodes: vec![(node, "MSI/Visual Studio uninstaller & repair cache protected")],
				factual_title: say!(
					"Visual Studio / アプリ修復用パッケージキャッシュ (ProgramData\\Package Cache)",
					"Packages for repairing Visual Studio and other apps (ProgramData\\Package Cache)"
				),
				detection_recipe: say!(
					"検出根拠: Windows インストーラー修復用キャッシュフォルダのサイズ統計のみ",
					"Found by: size of the installer repair cache folder"
				),
				suggested_action: say!(
					"直接消すとアプリのアンインストール時にエラーになるため保護済みです（不要コンポーネントは Visual Studio Installer 等から削除）",
					"Protected, because apps could not be uninstalled without it (remove unneeded components in the Visual Studio Installer)"
				),
			});
			return;
		}
	}
	let now_in_appdata = in_appdata || name.eq_ignore_ascii_case("AppData") || name.eq_ignore_ascii_case("LocalLow");
	let now_in_documents = in_documents || name.eq_ignore_ascii_case("Documents") || name.eq_ignore_ascii_case("My Games");

	// Tier 3a: Conda / Mamba environment handoff (never auto-deleted as a raw cache!)
	if tree.evidence[idx] == ClassificationEvidence::CondaEnvironment && bytes >= 64 * 1024 * 1024 {
		out.push(DiscoveryInsight {
			rule_id: "env.conda.handoff",
			tier: TrustTier::ExternalToolHandoff,
			kind: InsightKind::CondaEnvironmentHandoff,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: true,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: Vec::new(),
			factual_title: say!("Conda / Mamba 仮想環境 ({name})", "Conda / Mamba environment ({name})"),
			detection_recipe: say!(
				"検出根拠: 直下に conda-meta ディレクトリが存在する環境構造のみ（ファイル内容は未読取）",
				"Found by: a conda-meta folder directly inside (contents not read)"
			),
			suggested_action: say!(
				"公式ツール委譲: 直接フォルダ削除はせず、`conda env list` を確認の上で不要環境は `conda env remove -p <path>` で整理できます",
				"Use the official tool: check `conda env list`, then remove environments you do not need with `conda env remove -p <path>`"
			),
		});
		return;
	}

	// Tier 1: Regenerable Caches (including WSL2 `.vhdx` user build/app caches, excluding Linux system `/var`/`/usr` paths)
	if tree.category[idx] == ReclaimCategory::RegenerableCache && bytes >= 32 * 1024 * 1024 {
		let ev = tree.evidence[idx];
		let is_vhdx_guest = tree.is_virtual_guest_node(node);
		let raw_path = tree.node_path(node);
		let is_wsl_sys_path = is_vhdx_guest
			&& crate::split_virtual_guest_path(&raw_path).is_some_and(|(_, gp)| {
				gp.starts_with("/var/")
					|| gp.starts_with("/usr/")
					|| gp.starts_with("/etc/")
					|| gp.starts_with("/lib")
					|| gp.starts_with("/opt/")
			});
		let needs_review = may_hold_user_files(tree, node);
		let tier = if is_wsl_sys_path {
			TrustTier::ExternalToolHandoff
		} else if needs_review {
			TrustTier::HumanReviewTray
		} else {
			TrustTier::DirectBasketSafe
		};
		let parent_name = tree
			.parent
			.get(idx)
			.copied()
			.filter(|p| p.is_some())
			.map_or("", |p| tree.node_name(p));
		let subject = if !parent_name.is_empty() && !matches!(parent_name, "[rootfs]" | "Local" | "Roaming" | "AppData" | "Users" | "home")
		{
			format!("{parent_name} / {name}")
		} else {
			name.to_owned()
		};

		if !is_wsl_sys_path
			&& matches!(
				ev,
				ClassificationEvidence::RustCargoTarget | ClassificationEvidence::CachedirTagBuildOutput
			) {
			let plan = analyze_rust_target_trim(tree, node, opts.now_unix_secs, opts.active_profile_days);
			if plan.full_clean_bytes == 0 {
				return;
			}
			let mut excluded_nodes: Vec<(NodeId, &'static str)> = plan
				.foreign_nodes
				.iter()
				.map(|&n| (n, "not created by Cargo; always kept"))
				.collect();
			for child in tree.children_of(node) {
				let cname = tree.node_name(child);
				if plan.kept_active_profiles.iter().any(|k| k == cname) {
					excluded_nodes.push((child, "recently built or unknown-mtime profile; keeps its dependencies by default"));
				}
			}
			let mut action = say!(
				"選べる範囲: 増分キャッシュ {}  →  実行ファイルは残す {}  →  全体 {}",
				"Choose how much: incremental caches {}  →  all but programs {}  →  everything {}",
				format_bytes(plan.incremental_only_bytes),
				format_bytes(plan.intermediate_bytes),
				format_bytes(plan.full_clean_bytes),
			);
			if !plan.foreign_nodes.is_empty() {
				action.push_str(&say!(
					"（ほかに、ビルド以外の {} は残します）",
					" ({} not made by a build stays)",
					format_bytes(plan.foreign_bytes)
				));
			}
			let title_prefix = if is_vhdx_guest {
				pick("WSL2 Rust ビルドキャッシュ", "WSL2 Rust build cache")
			} else {
				pick("Rust ビルドキャッシュ", "Rust build cache")
			};
			out.push(DiscoveryInsight {
				rule_id: "cache.rust.target_surgical",
				tier,
				kind: InsightKind::RustTargetSurgical,
				node: Some(node),
				path: plan.target_path,
				allocated_bytes: bytes,
				reclaimable_bytes: if plan.intermediate_bytes > 0 {
					plan.intermediate_bytes
				} else {
					plan.full_clean_bytes
				},
				is_estimated: false,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes,
				factual_title: format!("{title_prefix} ({subject})"),
				detection_recipe: pick(ev.explanation_ja(), ev.explanation()).to_owned(),
				suggested_action: action,
			});
		} else {
			let title = if ev == ClassificationEvidence::VrchatDownloadCache {
				say!("VRChat のダウンロードデータ ({subject})", "VRChat downloads ({subject})")
			} else if is_vhdx_guest {
				say!(
					"WSL2 内のビルド・アプリキャッシュ ({subject})",
					"Build or app cache inside WSL2 ({subject})"
				)
			} else {
				say!("再生成できるキャッシュ ({subject})", "Cache that can be made again ({subject})")
			};
			let action = if ev == ClassificationEvidence::VrchatDownloadCache {
				say!(
					"削除すると再ダウンロードが必要になる場合があります。",
					"Removing these files may require downloading them again."
				)
			} else if is_wsl_sys_path {
				say!(
					"WSL2 システム領域内のキャッシュです（必要に応じて WSL 内のパッケージ管理コマンドで整理できます）",
					"A cache in the system area of WSL2 (clear it with the package manager inside WSL if needed)"
				)
			} else if needs_review {
				say!(
					"自分で置いたファイルが混じっている可能性があります。中を確かめてから選んでください",
					"Files of your own may be among them. Look inside before you choose"
				)
			} else if is_vhdx_guest {
				say!(
					"バスケットへ入れると WSL 経由で安全に削除し、仮想ディスク (.vhdx) 圧縮までまとめて実行できます",
					"Put it in the basket to delete it safely through WSL and compact the virtual disk (.vhdx) in one go"
				)
			} else {
				say!(
					"バスケットへ入れて安全に整理できます（次回使用時に自動で再作成されます）",
					"Put it in the basket to clear it safely (it is made again the next time it is needed)"
				)
			};
			out.push(DiscoveryInsight {
				rule_id: "cache.regenerable",
				tier,
				kind: InsightKind::RegenerableBuildOrAppCache,
				node: Some(node),
				path: raw_path,
				allocated_bytes: bytes,
				reclaimable_bytes: bytes,
				is_estimated: is_vhdx_guest,
				item_count: tree.descendant_count[idx],
				target_nodes: vec![node],
				excluded_nodes: Vec::new(),
				factual_title: title,
				detection_recipe: pick(ev.explanation_ja(), ev.explanation()).to_owned(),
				suggested_action: action,
			});
		}
		return;
	}

	// Tier 2a: `Downloads` folder multi-tray organizer
	if name.eq_ignore_ascii_case("Downloads") {
		inspect_downloads_folder(tree, node, out);
	}

	// Tier 2b: `Documents` game screenshot / recording folders (kept distinct from sibling save profiles!)
	if now_in_documents
		&& matches!(
			name.to_ascii_lowercase().as_str(),
			"screenshot" | "screenshots" | "recordings" | "replays" | "captures"
		)
		&& bytes >= 64 * 1024 * 1024
	{
		let mut excluded_siblings = Vec::new();
		let p = tree.parent[idx];
		if p.is_some() {
			for sib in tree.children_of(p) {
				if sib != node && tree.flags[sib.0 as usize].contains(NodeFlags::IS_DIR) {
					excluded_siblings.push((sib, "sibling game save/config directory excluded from media tray"));
				}
			}
		}
		out.push(DiscoveryInsight {
			rule_id: "documents.game_media",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::GameMediaInDocuments,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: bytes,
			is_estimated: true,
			item_count: tree.descendant_count[idx],
			target_nodes: vec![node],
			excluded_nodes: excluded_siblings,
			factual_title: say!(
				"Documents 内のゲーム画面写真・録画 ({name}, {}件)",
				"Game screenshots and recordings in Documents ({name}, {} items)",
				tree.descendant_count[idx]
			),
			detection_recipe: say!(
				"検出根拠: Documents 配下のメディア用フォルダ名と物理サイズのみ（画像中身は未読取・隣接セーブデータは除外）",
				"Found by: name and size of media folders under Documents (pictures not read, save data next to them left out)"
			),
			suggested_action: say!(
				"見直しトレイ: 思い出フォルダや別ドライブへ引っ越し整理（自動削除対象には含めません）",
				"Review Tray: move them to a folder for memories or to another drive (never deleted automatically)"
			),
		});
		return;
	}

	// Tier 2c: Unusually oversized `Saves` / `profiles` inside hidden `AppData`
	if now_in_appdata
		&& matches!(name.to_ascii_lowercase().as_str(), "saves" | "save" | "savegames" | "profiles")
		&& bytes >= opts.appdata_save_anomaly_bytes
	{
		out.push(DiscoveryInsight {
			rule_id: "appdata.oversized_saves",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::AppDataOversizedProtected,
			node: Some(node),
			path: tree.node_path(node),
			allocated_bytes: bytes,
			reclaimable_bytes: 0,
			is_estimated: true,
			item_count: tree.descendant_count[idx],
			target_nodes: Vec::new(),
			excluded_nodes: vec![(node, "user save data protected against automatic cleanup")],
			factual_title: say!(
				"AppData 内の大容量セーブ領域 ({}, {}件)",
				"Large save data in AppData ({}, {} items)",
				format_bytes(bytes),
				tree.descendant_count[idx]
			),
			detection_recipe: say!(
				"検出根拠: 普段見えない AppData 内のセーブ系フォルダ名とサイズ統計のみ（セーブ内容は未読取）",
				"Found by: name and size of save folders in the hidden AppData (saves not read)"
			),
			suggested_action: say!(
				"セーブ領域のため自動削除から保護済み（回収見込み 0 B 計上）。自動保存やログ肥大化の確認用にフォルダを開けます",
				"Save data is never deleted automatically (counted as 0 B to gain). Open the folder to check for piles of autosaves or logs"
			),
		});
		return;
	}

	// Tier 3b: `.rustup/toolchains` multiple toolchain versions handoff
	if name == "toolchains" && tree.parent[idx].is_some() && tree.node_name(tree.parent[idx]) == ".rustup" {
		inspect_rustup_toolchains(tree, node, out);
		return;
	}

	// Tier 2d: Linked Git Worktree (`.git` is a regular file!) & Model Weight clusters & Sequential Run Series
	if bytes >= 128 * 1024 * 1024 {
		inspect_directory_patterns(tree, node, opts, out);
	}

	for child in tree.children_of(node) {
		let child_idx = child.0 as usize;
		if tree.flags[child_idx].contains(NodeFlags::IS_DIR) || tree.allocated_bytes[child_idx] >= 64 * 1024 * 1024 {
			walk_discovery(tree, child, now_in_appdata, now_in_documents, opts, out);
		}
	}
}

#[allow(clippy::too_many_lines)]
fn inspect_downloads_folder(tree: &ArenaTree, downloads_node: NodeId, out: &mut Vec<DiscoveryInsight>) {
	let mut dir_names_lower: HashSet<String> = HashSet::new();
	for child in tree.children_of(downloads_node) {
		if tree.flags[child.0 as usize].contains(NodeFlags::IS_DIR) {
			dir_names_lower.insert(tree.node_name(child).to_ascii_lowercase());
		}
	}

	let mut installer_bytes = 0_u64;
	let mut installer_nodes = Vec::new();
	let mut extracted_archive_bytes = 0_u64;
	let mut extracted_archive_nodes = Vec::new();
	let mut doc_bytes = 0_u64;
	let mut doc_nodes = Vec::new();
	let mut large_media_bytes = 0_u64;
	let mut large_media_nodes = Vec::new();

	for child in tree.children_of(downloads_node) {
		let c_idx = child.0 as usize;
		if tree.flags[c_idx].contains(NodeFlags::IS_DIR) {
			continue;
		}
		let fname = tree.node_name(child);
		let fbytes = tree.allocated_bytes[c_idx];
		let (stem, ext) = split_stem_and_ext_lower(fname);

		match ext.as_str() {
			"exe" | "msi" | "msix" | "iso" | "dmg" | "pkg" | "deb" | "appimage" => {
				installer_bytes = installer_bytes.saturating_add(fbytes);
				installer_nodes.push(child);
			}
			"zip" | "7z" | "rar" | "tar" | "gz" | "tgz" => {
				if !stem.is_empty() && dir_names_lower.contains(&stem) {
					extracted_archive_bytes = extracted_archive_bytes.saturating_add(fbytes);
					extracted_archive_nodes.push(child);
				}
			}
			"pdf" | "xlsx" | "xls" | "docx" | "doc" | "pptx" | "ppt" => {
				doc_bytes = doc_bytes.saturating_add(fbytes);
				doc_nodes.push(child);
			}
			"mp4" | "mkv" | "mov" | "avi" | "safetensors" | "gguf" | "ckpt" | "csv" if fbytes >= 256 * 1024 * 1024 => {
				large_media_bytes = large_media_bytes.saturating_add(fbytes);
				large_media_nodes.push(child);
			}
			_ => {}
		}
	}

	let dl_path = tree.node_path(downloads_node);
	if !installer_nodes.is_empty() && installer_bytes >= 16 * 1024 * 1024 {
		let installer_count = u32::try_from(installer_nodes.len()).unwrap_or(u32::MAX);
		out.push(DiscoveryInsight {
			rule_id: "downloads.installers",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::DownloadsInstallers,
			node: Some(downloads_node),
			path: dl_path.clone(),
			allocated_bytes: installer_bytes,
			reclaimable_bytes: installer_bytes,
			is_estimated: true,
			item_count: installer_count,
			target_nodes: installer_nodes,
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Downloads 内のインストーラー・イメージ形式 ({installer_count}件)",
				"Installers and disk images in Downloads ({installer_count} files)"
			),
			detection_recipe: say!(
				"検出根拠: Downloads 直下の拡張子 (.exe/.msi/.iso 等) とサイズのみ（中身未読取）",
				"Found by: extension (.exe/.msi/.iso and so on) and size directly in Downloads (contents not read)"
			),
			suggested_action: say!(
				"見直しトレイ: 導入完了済みのインストーラーを選んで整理できます",
				"Review Tray: pick the installers you are done with"
			),
		});
	}
	if !extracted_archive_nodes.is_empty() {
		let extracted_count = u32::try_from(extracted_archive_nodes.len()).unwrap_or(u32::MAX);
		out.push(DiscoveryInsight {
			rule_id: "downloads.extracted_archive",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::DownloadsExtractedArchive,
			node: Some(downloads_node),
			path: dl_path.clone(),
			allocated_bytes: extracted_archive_bytes,
			reclaimable_bytes: extracted_archive_bytes,
			is_estimated: true,
			item_count: extracted_count,
			target_nodes: extracted_archive_nodes,
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Downloads 内の展開済みフォルダが隣接する圧縮ファイル ({extracted_count}件)",
				"Archives in Downloads with their unpacked folder beside them ({extracted_count} files)"
			),
			detection_recipe: say!(
				"検出根拠: 同一フォルダ内に拡張子を除いた同名ディレクトリが存在することを確認（アーカイブ中身は未読取）",
				"Found by: a folder of the same name next to the archive (archives not read)"
			),
			suggested_action: say!(
				"見直しトレイ: 同名のフォルダーがあります。中身が同じかは未確認です。",
				"Review Tray: a folder has the same name. The contents have not been compared."
			),
		});
	}
	if !large_media_nodes.is_empty() {
		let large_count = u32::try_from(large_media_nodes.len()).unwrap_or(u32::MAX);
		out.push(DiscoveryInsight {
			rule_id: "downloads.large_media_or_data",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::DownloadsLargeFiles,
			node: Some(downloads_node),
			path: dl_path.clone(),
			allocated_bytes: large_media_bytes,
			reclaimable_bytes: large_media_bytes,
			is_estimated: true,
			item_count: large_count,
			target_nodes: large_media_nodes,
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Downloads に置かれたままの大容量動画・モデル・データ ({large_count}件)",
				"Large videos, models, and data left in Downloads ({large_count} files)"
			),
			detection_recipe: say!(
				"検出根拠: Downloads 直下の 256 MiB 以上の動画・モデル重み・データ拡張子のみ（中身未読取）",
				"Found by: extension of videos, model weights, and data of 256 MiB or more directly in Downloads (contents not read)"
			),
			suggested_action: say!(
				"見直しトレイ: 所定の保管ドライブやプロジェクトフォルダへの引っ越しを検討できます",
				"Review Tray: consider moving them to a storage drive or a project folder"
			),
		});
	}
	if doc_nodes.len() >= 5 {
		let doc_count = u32::try_from(doc_nodes.len()).unwrap_or(u32::MAX);
		out.push(DiscoveryInsight {
			rule_id: "downloads.document_bundle",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::DownloadsDocumentBundle,
			node: Some(downloads_node),
			path: dl_path,
			allocated_bytes: doc_bytes,
			reclaimable_bytes: 0,
			is_estimated: true,
			item_count: doc_count,
			target_nodes: doc_nodes,
			excluded_nodes: Vec::new(),
			factual_title: say!("Downloads に散らばった書類ファイル束 (PDF/Office 等 {doc_count}件)", "Documents scattered in Downloads (PDF, Office, and so on: {doc_count} files)"),
			detection_recipe:
				say!("検出根拠: 容量図では小さく埋もれやすい文書拡張子 (.pdf/.xlsx/.docx 等) の件数集計のみ（文書中身は一切未読取）", "Found by: number of files with document extensions (.pdf/.xlsx/.docx and so on), which are easy to miss in a size map (documents not read)"),
			suggested_action: say!("見直しトレイ: 削除はせず、フォルダを開いて書類保管先への仕分けや不要分の整理に使えます", "Review Tray: nothing is deleted; open the folder to sort them"),
		});
	}
}

fn inspect_rustup_toolchains(tree: &ArenaTree, toolchains_node: NodeId, out: &mut Vec<DiscoveryInsight>) {
	let mut total_bytes = 0_u64;
	let mut nodes = Vec::new();
	let mut names = Vec::new();
	for child in tree.children_of(toolchains_node) {
		let c_idx = child.0 as usize;
		if tree.flags[c_idx].contains(NodeFlags::IS_DIR) && tree.allocated_bytes[c_idx] > 0 {
			total_bytes = total_bytes.saturating_add(tree.allocated_bytes[c_idx]);
			nodes.push(child);
			names.push(tree.node_name(child).to_owned());
		}
	}
	if nodes.len() >= 2 {
		let count = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
		names.sort();
		out.push(DiscoveryInsight {
			rule_id: "toolchain.rustup.multi",
			tier: TrustTier::ExternalToolHandoff,
			kind: InsightKind::ToolchainMultipleVersions,
			node: Some(toolchains_node),
			path: tree.node_path(toolchains_node),
			allocated_bytes: total_bytes,
			reclaimable_bytes: total_bytes / u64::from(count) * u64::from(count.saturating_sub(1)),
			is_estimated: true,
			item_count: count,
			target_nodes: nodes,
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"Rustup 複数ツールチェイン並存 ({count}世代: {})",
				"Several Rustup toolchains side by side ({count}: {})",
				names.join(", ")
			),
			detection_recipe: say!(
				"検出根拠: .rustup/toolchains 配下のサブディレクトリ一覧のみ",
				"Found by: list of folders under .rustup/toolchains"
			),
			suggested_action: say!(
				"公式ツール委譲: 直接ファイル削除はせず、使っていない旧版は `rustup toolchain uninstall <name>` で安全に整理できます",
				"Use the official tool: remove old versions you do not use with `rustup toolchain uninstall <name>`"
			),
		});
	}
}

#[allow(clippy::too_many_lines)]
fn inspect_directory_patterns(tree: &ArenaTree, dir_node: NodeId, opts: DiscoveryOptions, out: &mut Vec<DiscoveryInsight>) {
	let dir_idx = dir_node.0 as usize;
	if tree.flags[dir_idx].contains(NodeFlags::IS_MANAGED_APP_BOUNDARY) {
		return;
	}

	let mut has_git_file = false;
	let mut model_weights_bytes = 0_u64;
	let mut model_weights_nodes = Vec::new();
	let mut stem_groups: HashMap<String, (Vec<NodeId>, u64)> = HashMap::new();

	for child in tree.children_of(dir_node) {
		let c_idx = child.0 as usize;
		if tree.flags[c_idx].covers_managed_data() {
			continue;
		}
		let cname = tree.node_name(child);
		let cbytes = tree.allocated_bytes[c_idx];
		let is_dir = tree.flags[c_idx].contains(NodeFlags::IS_DIR);

		if !is_dir && cname == ".git" {
			has_git_file = true;
		}
		if !is_dir && crate::ownership::file(cname) == Some(crate::ownership::Owner::Model) {
			model_weights_bytes = model_weights_bytes.saturating_add(cbytes);
			model_weights_nodes.push(child);
		}
		if is_dir
			&& cbytes >= 32 * 1024 * 1024
			&& let Some(prefix) = numbered_series_prefix(cname)
		{
			let entry = stem_groups.entry(prefix).or_insert_with(|| (Vec::new(), 0));
			entry.0.push(child);
			entry.1 = entry.1.saturating_add(cbytes);
		}
	}

	if has_git_file && tree.allocated_bytes[dir_idx] >= 128 * 1024 * 1024 {
		out.push(DiscoveryInsight {
			rule_id: "git.linked_worktree",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::DerivedGitWorktree,
			node: Some(dir_node),
			path: tree.node_path(dir_node),
			allocated_bytes: tree.allocated_bytes[dir_idx],
			reclaimable_bytes: tree.allocated_bytes[dir_idx],
			is_estimated: true,
			item_count: tree.descendant_count[dir_idx],
			target_nodes: vec![dir_node],
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"派生 Git Worktree 作業コピー ({})",
				"Working copy made by Git Worktree ({})",
				tree.node_name(dir_node)
			),
			detection_recipe: say!(
				"検出根拠: `.git` がフォルダではなくリンク用ファイルである Git Worktree 構造を確認（ソース内容は未読取）",
				"Found by: `.git` is a link file instead of a folder, as in a Git Worktree (sources not read)"
			),
			suggested_action: say!(
				"見直しトレイ: 完了したブランチや別作業用の Worktree なら、`git worktree list` を確認の上でビルド成果物や作業ツリーを整理できます",
				"Review Tray: if its branch is done, check `git worktree list`, then clear its build output or the working copy"
			),
		});
	}

	if model_weights_bytes >= 512 * 1024 * 1024 {
		let model_weights_count = u32::try_from(model_weights_nodes.len()).unwrap_or(u32::MAX);
		out.push(DiscoveryInsight {
			rule_id: "ml.model_weights",
			tier: TrustTier::HumanReviewTray,
			kind: InsightKind::ModelWeightsCluster,
			node: Some(dir_node),
			path: tree.node_path(dir_node),
			allocated_bytes: model_weights_bytes,
			reclaimable_bytes: model_weights_bytes,
			is_estimated: true,
			item_count: model_weights_count,
			target_nodes: model_weights_nodes,
			excluded_nodes: Vec::new(),
			factual_title: say!(
				"機械学習モデル重み・チェックポイント ({}, {model_weights_count}ファイル)",
				"Machine learning weights and checkpoints ({}, {model_weights_count} files)",
				tree.node_name(dir_node)
			),
			detection_recipe: say!(
				"検出根拠: モデル重み拡張子 (.safetensors/.gguf/.ckpt/.onnx/.pth) とサイズ合計のみ（中身未読取）",
				"Found by: extension of model weights (.safetensors/.gguf/.ckpt/.onnx/.pth) and their total size (contents not read)"
			),
			suggested_action: say!(
				"見直しトレイ: 再取得に通信量が大きいため、削除よりも空き容量の大きい別ドライブへの引っ越し・リンク配置に適しています",
				"Review Tray: downloading them again takes long, so moving them to a drive with more room is better than deleting them"
			),
		});
	}

	for (prefix, (nodes, sum_bytes)) in stem_groups {
		if nodes.len() >= opts.min_series_siblings && sum_bytes >= 512 * 1024 * 1024 {
			let count = nodes.len();
			let count_u32 = u32::try_from(count).unwrap_or(u32::MAX);
			out.push(DiscoveryInsight {
				rule_id: "series.sequential_runs",
				tier: TrustTier::HumanReviewTray,
				kind: InsightKind::SequentialRunSeries,
				node: None,
				path: tree.node_path(dir_node),
				allocated_bytes: sum_bytes,
				reclaimable_bytes: 0,
				is_estimated: false,
				item_count: count_u32,
				target_nodes: Vec::new(),
				excluded_nodes: Vec::new(),
				factual_title: say!(
					"連番フォルダー (`{prefix}*` · {count}件)",
					"Series of numbered folders (`{prefix}*` · {count} folders)"
				),
				detection_recipe: say!(
					"検出根拠: 同一親フォルダ内に共通接頭辞＋連番を持つサブディレクトリが複数並んでいる構造のみ",
					"Found by: several folders side by side with the same beginning and a number"
				),
				suggested_action: say!(
					"連番だけでは新旧や重複は判断できません。アプリの動作に必要な場合があります。",
					"Numbers alone do not indicate age or duplication. An application may need all these folders."
				),
			});
		}
	}
}

/// Verifies that a drive-root `AMD` / `NVIDIA` / `Intel` directory is an installer self-extraction directory
/// rather than a user source-code workspace.
fn looks_like_root_driver_extractor_dir(tree: &ArenaTree, dir_node: NodeId) -> bool {
	let mut has_children = false;
	for child in tree.children_of(dir_node) {
		has_children = true;
		let cname = tree.node_name(child);
		if matches!(
			cname,
			".git" | ".svn" | ".hg" | "Cargo.toml" | "package.json" | "pyproject.toml" | "CMakeLists.txt"
		) {
			return false;
		}
	}
	has_children
}

fn split_stem_and_ext_lower(filename: &str) -> (String, String) {
	if let Some(stripped) = filename.strip_suffix(".tar.gz") {
		return (stripped.to_ascii_lowercase(), "tgz".to_owned());
	}
	match filename.rsplit_once('.') {
		Some((stem, ext)) if !stem.is_empty() => (stem.to_ascii_lowercase(), ext.to_ascii_lowercase()),
		_ => (filename.to_ascii_lowercase(), String::new()),
	}
}

/// Extracts the alphabetic/prefix stem if `name` looks like a numbered run directory (`R43`, `run_01`, `exp-20261012`).
fn numbered_series_prefix(name: &str) -> Option<String> {
	let trimmed_digits = name.trim_end_matches(|c: char| c.is_ascii_digit());
	let digit_len = name.len() - trimmed_digits.len();
	if !(1..=10).contains(&digit_len) || trimmed_digits.is_empty() {
		return None;
	}
	// Require at least 1 ASCII letter in prefix so pure numbers or hidden hashes aren't misgrouped
	if !trimmed_digits.chars().any(|c: char| c.is_ascii_alphabetic()) || trimmed_digits.len() > 24 {
		return None;
	}
	Some(trimmed_digits.to_owned())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ColdDataPolicy;

	#[test]
	fn numbered_player_bundles_are_not_cleanup_targets() {
		for base in [
			"D:/Games/Sample",
			"D:/Games/Sample/Sample_Data",
			"D:/Games/Sample/Sample_Data/PersistentData/Bundles/scenes/obt/roguelike",
			"D:/workspace",
		] {
			let mut tree = ArenaTree::with_capacity(24);
			tree.root_path = base.into();
			tree.scanned_at_unix_secs = 1_800_000_000;
			let root = tree.add_node(NodeId::NONE, base.rsplit('/').next().unwrap(), 0, 0, 1, NodeFlags::IS_DIR);
			let mut dir = root;
			if base.ends_with("Sample") {
				tree.add_node(root, "UnityPlayer.dll", 1, 1, 1, NodeFlags::default());
				dir = tree.add_node(root, "Sample_Data", 0, 0, 1, NodeFlags::IS_DIR);
			}
			if tree.node_name(dir) == "Sample_Data" {
				for part in ["PersistentData", "Bundles", "scenes", "obt", "roguelike"] {
					dir = tree.add_node(dir, part, 0, 0, 1, NodeFlags::IS_DIR);
				}
			}
			for i in 1..=6 {
				let sub = tree.add_node(dir, &format!("ro{i}"), 0, 0, 1, NodeFlags::IS_DIR);
				tree.add_node(sub, "resource.bundle", 256 << 20, 256 << 20, 1, NodeFlags::default());
			}
			tree.rollup_subtree_sizes();
			let mut data = vec![];
			crate::save_unsnap(&tree, &mut data).unwrap();
			tree.refine_semantic_categories(tree.scanned_at_unix_secs, ColdDataPolicy::default());
			for t in [&tree, &crate::load_unsnap(&data[..]).unwrap()] {
				assert_eq!(t.allocated_bytes[dir.0 as usize], 1536 << 20);
				let hits = discover_insights(t, DiscoveryOptions::default());
				if base == "D:/workspace" {
					let hit = hits.iter().find(|h| h.kind == InsightKind::SequentialRunSeries).unwrap();
					assert!(hit.node.is_none() && hit.target_nodes.is_empty() && hit.reclaimable_bytes == 0);
				} else {
					assert!(hits.is_empty(), "{base}: {hits:?}");
					assert!(t.children_of(dir).all(|n| crate::basket::check_whole(t, n).is_err()));
				}
			}
		}
	}

	#[test]
	fn focused_player_subtrees_stay_protected() {
		for name in ["Cache-WindowsPlayer", "httpcache-windowsplayer", "TextureCache-WindowsPlayer"] {
			let mut tree = ArenaTree::with_capacity(4);
			tree.root_path = format!("D:/Games/Sample/{name}/resources");
			let root = tree.add_node(NodeId::NONE, "resources", 0, 0, 1, NodeFlags::IS_DIR);
			tree.add_node(root, "package.json", 16, 16, 1, NodeFlags::default());
			let cache = tree.add_node(root, "node_modules", 0, 0, 1, NodeFlags::IS_DIR);
			tree.add_node(cache, "bundle", 65 << 20, 65 << 20, 1, NodeFlags::default());
			tree.rollup_subtree_sizes();
			tree.refine_semantic_categories(1_800_000_000, ColdDataPolicy::default());
			assert!(tree.flags.iter().all(|f| f.contains(NodeFlags::IS_PLAYER_DATA)));
			assert_eq!(discover_insights(&tree, DiscoveryOptions::default()).len(), 0);
		}
	}

	#[test]
	fn player_cache_requires_verified_owner_even_in_older_records() {
		for name in ["Cache-WindowsPlayer", "HTTPCache-WindowsPlayer", "TextureCache-WindowsPlayer"] {
			for (base, owned) in [
				("D:/Games/Sample", false),
				("C:/workspace/AppData/LocalLow/Publisher/Game", false),
				("C:/workspace/AppData/LocalLow/VRChat/VRChat", true),
				("D:/Other/VRChat", false),
			] {
				let mut tree = ArenaTree::with_capacity(4);
				tree.root_path = base.into();
				tree.scanned_at_unix_secs = 1_800_000_000;
				let root = tree.add_node(NodeId::NONE, "root", 0, 0, 1, NodeFlags::IS_DIR);
				let cache = tree.add_node(root, name, 0, 0, 1, NodeFlags::IS_DIR);
				tree.add_node(cache, "assets.bundle", 128 << 20, 128 << 20, 1, NodeFlags::default());
				tree.rollup_subtree_sizes();
				tree.refine_semantic_categories(tree.scanned_at_unix_secs, ColdDataPolicy::default());
				let check = |tree: &ArenaTree| {
					let hits = discover_insights(tree, DiscoveryOptions::default());
					assert_eq!(hits.iter().any(|h| h.node == Some(cache)), owned, "{base}/{name}");
					assert_eq!(tree.evidence[1] == ClassificationEvidence::VrchatDownloadCache, owned);
					assert!(!hits.iter().any(|h| h.node == Some(cache) && h.tier == TrustTier::DirectBasketSafe));
				};
				check(&tree);
				tree.category[1] = ReclaimCategory::RegenerableCache;
				tree.evidence[1] = ClassificationEvidence::VrchatDownloadCache;
				let mut data = vec![];
				crate::save_unsnap(&tree, &mut data).unwrap();
				check(&crate::load_unsnap(&data[..]).unwrap());
			}
		}
	}

	#[test]
	fn surgical_rust_target_conda_handoff_and_review_trays_discovery() {
		let now = 1_800_000_000_i64;
		let mut tree = ArenaTree::with_capacity(40);
		tree.root_path = "C:/workspace/demo".to_owned();
		tree.scanned_at_unix_secs = now;
		let root = tree.add_node(NodeId::NONE, "demo", 0, 0, now, NodeFlags::IS_DIR);

		// 1. Rust workspace with active `debug`, `release`, unknown-mtime `bench-unknown`, and dormant `old-review-profile`
		let proj = tree.add_node(root, "app", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(proj, "Cargo.toml", 512, 4096, now, NodeFlags::default());
		let target = tree.add_node(proj, "target", 0, 0, now, NodeFlags::IS_DIR);
		let debug = tree.add_node(target, "debug", 0, 0, now - 3600, NodeFlags::IS_DIR);
		let inc = tree.add_node(debug, "incremental", 0, 0, now - 3600, NodeFlags::IS_DIR);
		tree.add_node(inc, "dep-graph.bin", 40_000_000, 40_001_536, now - 3600, NodeFlags::default());
		tree.add_node(debug, "app.exe", 20_000_000, 20_000_768, now - 3600, NodeFlags::default());
		tree.add_node(debug, "app.d", 0, 0, now - 3600, NodeFlags::default());
		let release = tree.add_node(target, "release", 0, 0, now - 30 * 86_400, NodeFlags::IS_DIR);
		tree.add_node(release, "app.exe", 15_000_000, 15_003_648, now - 30 * 86_400, NodeFlags::default());
		let unknown_mtime = tree.add_node(target, "unknown-ts", 0, 0, 0, NodeFlags::IS_DIR);
		tree.add_node(unknown_mtime, "lib.rlib", 10_000_000, 10_002_432, 0, NodeFlags::default());
		let dormant = tree.add_node(target, "old-review-profile", 0, 0, now - 45 * 86_400, NodeFlags::IS_DIR);
		tree.add_node(
			dormant,
			"artifact.rlib",
			80_000_000,
			80_003_072,
			now - 45 * 86_400,
			NodeFlags::default(),
		);

		for profile in [debug, release, unknown_mtime, dormant] {
			let mtime = tree.mtime_unix_secs[profile.0 as usize];
			tree.add_node(profile, ".cargo-lock", 0, 0, mtime, NodeFlags::default());
			tree.add_node(profile, "deps", 0, 0, mtime, NodeFlags::IS_DIR);
		}
		tree.add_node(release, "app.d", 0, 0, now - 30 * 86_400, NodeFlags::default());
		tree.add_node(unknown_mtime, "lib.d", 0, 0, 0, NodeFlags::default());
		tree.add_node(dormant, "artifact.d", 0, 0, now - 45 * 86_400, NodeFlags::default());

		// 2. Downloads with matching extracted folder + 5 PDFs + installer
		let dl = tree.add_node(root, "Downloads", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(dl, "portable-tool", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(dl, "portable-tool.zip", 30_000_000, 30_003_200, now, NodeFlags::default());
		tree.add_node(dl, "SetupApp.msi", 50_000_000, 50_003_968, now, NodeFlags::default());
		for i in 0..5 {
			tree.add_node(dl, &format!("doc_{i}.pdf"), 500_000, 503_808, now, NodeFlags::default());
		}

		// 3. AppData\LocalLow\<Game>\Saves anomaly (3 GiB — protected from deletion, reclaimable_bytes == 0!)
		let appdata = tree.add_node(root, "AppData", 0, 0, now, NodeFlags::IS_DIR);
		let locallow = tree.add_node(appdata, "LocalLow", 0, 0, now, NodeFlags::IS_DIR);
		let saves = tree.add_node(locallow, "Saves", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(saves, "autosave_blob.dat", 3_000_000_000, 3_000_000_512, now, NodeFlags::default());

		// 4. Conda environment (must stay RegularContent, surfaced as ExternalToolHandoff!)
		let conda_env = tree.add_node(root, "ml-conda-env", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(conda_env, "conda-meta", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(conda_env, "libtorch.dll", 120_000_000, 120_000_512, now, NodeFlags::default());

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());

		assert_eq!(tree.category[conda_env.0 as usize], ReclaimCategory::RegularContent);
		assert_eq!(tree.evidence[conda_env.0 as usize], ClassificationEvidence::CondaEnvironment);

		let trim = analyze_rust_target_trim(&tree, target, now, 7);
		assert_eq!(trim.incremental_only_bytes, 40_001_536);
		assert_eq!(trim.dormant_profiles_bytes, 80_003_072 + 40_001_536);
		assert!(trim.incremental_only_bytes <= trim.dormant_profiles_bytes);
		assert!(trim.dormant_profiles_bytes <= trim.full_clean_bytes);
		assert!(trim.kept_active_profiles.contains(&"debug".to_owned()));
		assert!(!trim.kept_active_profiles.contains(&"release".to_owned()));
		let taken = |n: NodeId| trim.dormant_profile_nodes.iter().any(|&t| tree.is_ancestor(t, n, true));
		assert_eq!(trim.program_nodes.iter().copied().find(|&n| taken(n)), None, "old programs stay");
		assert!(trim.kept_active_profiles.contains(&"unknown-ts".to_owned()));

		let insights = discover_insights(&tree, DiscoveryOptions::default());
		assert!(
			insights
				.iter()
				.any(|i| i.rule_id == "cache.rust.target_surgical" && i.tier == TrustTier::DirectBasketSafe)
		);
		assert!(
			insights
				.iter()
				.any(|i| i.rule_id == "env.conda.handoff" && i.tier == TrustTier::ExternalToolHandoff)
		);
		assert!(
			insights
				.iter()
				.any(|i| i.rule_id == "downloads.extracted_archive" && i.tier == TrustTier::HumanReviewTray)
		);
		assert!(
			insights
				.iter()
				.any(|i| i.rule_id == "downloads.document_bundle" && i.item_count == 5 && i.reclaimable_bytes == 0)
		);
		assert!(
			insights
				.iter()
				.any(|i| i.rule_id == "appdata.oversized_saves" && i.reclaimable_bytes == 0 && !i.excluded_nodes.is_empty())
		);
	}

	#[test]
	fn detects_recycle_bin_windows_update_amd_nvidia_drivers_and_never_evicts_under_rust_flood() {
		let now = 1_800_000_000_i64;
		let mut tree = ArenaTree::with_capacity(64);
		tree.root_path = "C:\\".to_owned();
		tree.scanned_at_unix_secs = now;
		let root = tree.add_node(NodeId::NONE, "C:\\", 0, 0, now, NodeFlags::IS_DIR);

		// 1. $Recycle.Bin (30 GiB)
		let recycle = tree.add_node(root, "$Recycle.Bin", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(recycle, "$R12345.bin", 30_000_000_000, 30_000_004_096, now, NodeFlags::default());

		// 2. Windows.old & Windows\SoftwareDistribution\Download
		let win_old = tree.add_node(root, "Windows.old", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(win_old, "old_os.wim", 12_000_000_000, 12_000_004_096, now, NodeFlags::default());
		let win = tree.add_node(root, "Windows", 0, 0, now, NodeFlags::IS_DIR);
		let sd = tree.add_node(win, "SoftwareDistribution", 0, 0, now, NodeFlags::IS_DIR);
		let dl = tree.add_node(sd, "Download", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(dl, "kb500.cab", 500_000_000, 500_002_816, now, NodeFlags::default());

		// 3. AMD root driver extractor + NVIDIA Downloader + NVIDIA DXCache + hiberfil.sys
		let amd = tree.add_node(root, "AMD", 0, 0, now, NodeFlags::IS_DIR);
		let chipset = tree.add_node(amd, "Chipset_Software", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(chipset, "setup.msi", 1_400_000_000, 1_400_004_096, now, NodeFlags::default());

		let prog_data = tree.add_node(root, "ProgramData", 0, 0, now, NodeFlags::IS_DIR);
		let nv_corp = tree.add_node(prog_data, "NVIDIA Corporation", 0, 0, now, NodeFlags::IS_DIR);
		let nv_dl = tree.add_node(nv_corp, "Downloader", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(nv_dl, "driver_590.exe", 700_000_000, 700_003_840, now, NodeFlags::default());

		let users = tree.add_node(root, "Users", 0, 0, now, NodeFlags::IS_DIR);
		let dev = tree.add_node(users, "workspace_user", 0, 0, now, NodeFlags::IS_DIR);
		let appdata = tree.add_node(dev, "AppData", 0, 0, now, NodeFlags::IS_DIR);
		let local = tree.add_node(appdata, "Local", 0, 0, now, NodeFlags::IS_DIR);
		let temp = tree.add_node(local, "Temp", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(
			temp,
			"scratch.tmp",
			2_000_000_000,
			2_000_004_096,
			now - 30 * 86_400,
			NodeFlags::default(),
		);
		tree.add_node(temp, "open.tmp", 9_000_000_000, 9_000_000_000, now, NodeFlags::default());
		let nv_local = tree.add_node(local, "NVIDIA", 0, 0, now, NodeFlags::IS_DIR);
		let dxcache = tree.add_node(nv_local, "DXCache", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(dxcache, "shader.nvph", 8_000_000_000, 8_000_004_096, now, NodeFlags::default());

		tree.add_node(root, "hiberfil.sys", 16_000_000_000, 16_000_000_000, now, NodeFlags::default());

		// 4. Add 12 huge Rust `target/` folders (50 GiB each) and set `limit: 8` to verify category-fair retention!
		let projects = tree.add_node(dev, "projects", 0, 0, now, NodeFlags::IS_DIR);
		for i in 0..12 {
			let p = tree.add_node(projects, &format!("crate_{i}"), 0, 0, now, NodeFlags::IS_DIR);
			tree.add_node(p, "Cargo.toml", 128, 4096, now, NodeFlags::default());
			let t = tree.add_node(p, "target", 0, 0, now, NodeFlags::IS_DIR);
			let debug = tree.add_node(t, "debug", 0, 0, now, NodeFlags::IS_DIR);
			tree.add_node(debug, ".cargo-lock", 0, 0, now, NodeFlags::default());
			let deps = tree.add_node(debug, "deps", 0, 0, now, NodeFlags::IS_DIR);
			tree.add_node(
				deps,
				"huge-0123456789abcdef.rlib",
				50_000_000_000,
				50_000_004_096,
				now,
				NodeFlags::default(),
			);
		}

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());

		let insights = discover_insights(
			&tree,
			DiscoveryOptions {
				limit: 10,
				..DiscoveryOptions::default()
			},
		);
		for expected_rule in [
			"system.recycle_bin",
			"system.windows_old",
			"system.windows_update_cache",
			"system.user_temp",
			"driver.extracted_root_installer",
			"driver.nvidia_downloader",
			"driver.gpu_shader_cache",
			"system.hiberfil",
		] {
			assert!(
				insights.iter().any(|i| i.rule_id == expected_rule),
				"missing expected insight rule `{expected_rule}`"
			);
		}
		let idle = insights.iter().find(|i| i.rule_id == "system.user_temp").unwrap();
		assert_eq!(idle.reclaimable_bytes, 2_000_004_096);
	}

	#[test]
	fn discovery_protects_cargo_registry_dot_target_and_project_local_while_keeping_xdg_trash() {
		let now = 1_800_000_000_i64;
		let mut tree = ArenaTree::with_capacity(48);
		tree.root_path = "/home/dev".to_owned();
		tree.scanned_at_unix_secs = now;
		let root = tree.add_node(NodeId::NONE, "dev", 0, 0, now, NodeFlags::IS_DIR);

		// 1. Shared `.cargo/registry` (>= 256 MiB, with `CACHEDIR.TAG`)
		let dot_cargo = tree.add_node(root, ".cargo", 0, 0, now, NodeFlags::IS_DIR);
		let registry = tree.add_node(dot_cargo, "registry", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(registry, "CACHEDIR.TAG", 177, 4096, now, NodeFlags::default());
		let reg_cache = tree.add_node(registry, "cache", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(reg_cache, "crate.crate", 400_000_000, 400_000_000, now, NodeFlags::default());

		// 2. `.target/` (1.2 GiB SDK + misleading `CACHEDIR.TAG` and `.rustc_info.json`)
		let proj = tree.add_node(root, "geo-app", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(proj, "Cargo.toml", 256, 4096, now, NodeFlags::default());
		let dot_target = tree.add_node(proj, ".target", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(dot_target, "CACHEDIR.TAG", 177, 4096, now, NodeFlags::default());
		tree.add_node(dot_target, ".rustc_info.json", 512, 4096, now, NodeFlags::default());
		tree.add_node(dot_target, "oda_sdk.bin", 1_200_000_000, 1_200_000_000, now, NodeFlags::default());

		// 3. Project `.local/` (no `share/` child)
		let proj_local = tree.add_node(proj, ".local", 0, 0, now, NodeFlags::IS_DIR);
		let proj_local_data = tree.add_node(proj_local, "scripts", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(proj_local_data, "run.py", 200_000_000, 200_000_000, now, NodeFlags::default());

		// 4. Linux XDG `~/.local/share/Trash` (>= 1 MiB) MUST still be discovered!
		let xdg_local = tree.add_node(root, ".local", 0, 0, now, NodeFlags::IS_DIR);
		let xdg_share = tree.add_node(xdg_local, "share", 0, 0, now, NodeFlags::IS_DIR);
		let xdg_trash = tree.add_node(xdg_share, "Trash", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(xdg_trash, "old.bin", 2_000_000, 2_000_000, now, NodeFlags::default());

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());

		let insights = discover_insights(&tree, DiscoveryOptions::default());

		let cargo_ins = insights
			.iter()
			.find(|i| i.rule_id == "toolchain.cargo_registry_shared")
			.expect("cargo registry should surface as protected ExternalToolHandoff");
		assert_eq!(cargo_ins.tier, TrustTier::ExternalToolHandoff);
		assert_eq!(cargo_ins.reclaimable_bytes, 0);
		assert_eq!(cargo_ins.target_nodes, [] as [NodeId; 0]);
		assert_ne!(cargo_ins.excluded_nodes, [] as [(NodeId, &str); 0]);
		assert!(
			!insights
				.iter()
				.any(|i| i.path.contains(".cargo/registry") && i.tier == TrustTier::DirectBasketSafe)
		);
		assert!(!insights.iter().any(|i| i.path.contains(".target")));
		assert!(!insights.iter().any(|i| i.path.contains("geo-app/.local")));
		assert!(
			insights
				.iter()
				.any(|i| i.rule_id == "system.recycle_bin" && i.path.contains(".local/share/Trash"))
		);
	}

	#[test]
	fn exclude_dot_dirs_default_on_hides_dot_caches_while_keeping_exceptions_and_hard_guards() {
		let now = 1_800_000_000_i64;
		let mut tree = ArenaTree::with_capacity(64);
		tree.root_path = "/home/dev".to_owned();
		tree.scanned_at_unix_secs = now;
		let root = tree.add_node(NodeId::NONE, "dev", 0, 0, now, NodeFlags::IS_DIR);

		// Dot caches: `.venv`, `.next`, `.gradle`, and `.hidden_ws/target`
		let venv = tree.add_node(root, ".venv", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(venv, "pyvenv.cfg", 64, 4096, now, NodeFlags::default());
		let venv_lib = tree.add_node(venv, "lib", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(venv_lib, "lib.bin", 120_000_000, 120_000_000, now, NodeFlags::default());

		let next = tree.add_node(root, ".next", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(next, "chunk.js", 90_000_000, 90_000_000, now, NodeFlags::default());

		let gradle = tree.add_node(root, ".gradle", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(gradle, "dep.jar", 80_000_000, 80_000_000, now, NodeFlags::default());

		let hidden_ws = tree.add_node(root, ".hidden_ws", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(hidden_ws, "Cargo.toml", 128, 4096, now, NodeFlags::default());
		let hidden_tgt = tree.add_node(hidden_ws, "target", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(hidden_tgt, "artifact.rlib", 100_000_000, 100_000_000, now, NodeFlags::default());

		// Regular non-dot `app/target`
		let app = tree.add_node(root, "app", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(app, "Cargo.toml", 128, 4096, now, NodeFlags::default());
		let app_tgt = tree.add_node(app, "target", 0, 0, now, NodeFlags::IS_DIR);
		let app_debug = tree.add_node(app_tgt, "debug", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(app_debug, ".cargo-lock", 0, 0, now, NodeFlags::default());
		let app_deps = tree.add_node(app_debug, "deps", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(
			app_deps,
			"app-0123456789abcdef.rlib",
			150_000_000,
			150_000_000,
			now,
			NodeFlags::default(),
		);

		// Hard-guarded `.target/`, project `.local/`, and shared `.cargo/registry`
		let dot_target = tree.add_node(app, ".target", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(dot_target, "sdk.bin", 1_200_000_000, 1_200_000_000, now, NodeFlags::default());
		let proj_local = tree.add_node(app, ".local", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(proj_local, "memo.bin", 200_000_000, 200_000_000, now, NodeFlags::default());
		let dot_cargo = tree.add_node(root, ".cargo", 0, 0, now, NodeFlags::IS_DIR);
		let registry = tree.add_node(dot_cargo, "registry", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(registry, "crate.crate", 400_000_000, 400_000_000, now, NodeFlags::default());

		// XDG `~/.local/share/Trash`
		let xdg_local = tree.add_node(root, ".local", 0, 0, now, NodeFlags::IS_DIR);
		let xdg_share = tree.add_node(xdg_local, "share", 0, 0, now, NodeFlags::IS_DIR);
		let xdg_trash = tree.add_node(xdg_share, "Trash", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(xdg_trash, "old.bin", 4_000_000, 4_000_000, now, NodeFlags::default());

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());

		// Default ON (`exclude_dot_dirs: true`)
		let default_opts = DiscoveryOptions::default();
		assert!(default_opts.exclude_dot_dirs);
		let ins_on = discover_insights(&tree, default_opts);
		assert!(!ins_on.iter().any(|i| i.path.contains(".venv")));
		assert!(!ins_on.iter().any(|i| i.path.contains(".next")));
		assert!(!ins_on.iter().any(|i| i.path.contains(".gradle")));
		assert!(!ins_on.iter().any(|i| i.path.contains(".hidden_ws")));
		assert!(!ins_on.iter().any(|i| i.path.contains(".target")));
		assert!(!ins_on.iter().any(|i| i.path.contains("app/.local")));
		assert!(
			ins_on
				.iter()
				.any(|i| i.rule_id == "cache.rust.target_surgical" && i.path.ends_with("/app/target"))
		);
		assert!(
			ins_on
				.iter()
				.any(|i| i.rule_id == "system.recycle_bin" && i.path.contains(".local/share/Trash"))
		);
		assert!(
			ins_on
				.iter()
				.any(|i| i.rule_id == "toolchain.cargo_registry_shared" && i.reclaimable_bytes == 0)
		);

		// When toggled OFF (`exclude_dot_dirs: false`), `.venv`/`.next` appear, while hard guards STAY protected!
		let ins_off = discover_insights(
			&tree,
			DiscoveryOptions {
				exclude_dot_dirs: false,
				..DiscoveryOptions::default()
			},
		);
		assert!(
			ins_off
				.iter()
				.any(|i| i.path.ends_with("/.venv") && i.tier == TrustTier::DirectBasketSafe)
		);
		assert!(
			ins_off
				.iter()
				.any(|i| i.path.ends_with("/.next") && i.tier == TrustTier::DirectBasketSafe)
		);
		assert!(!ins_off.iter().any(|i| i.path.contains(".target")));
		assert!(!ins_off.iter().any(|i| i.path.contains("app/.local")));
		assert!(
			!ins_off
				.iter()
				.any(|i| i.path.contains(".cargo/registry") && i.tier == TrustTier::DirectBasketSafe)
		);
	}
}

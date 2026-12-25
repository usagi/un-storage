//! Ecosystem cross-lens aggregation, Warm/Cool/Cold cache temperature classification,
//! and high file-density (`inode` / NTFS MFT pressure) hotspot detection.
//!
//! Solves two blind spots of pure directory-tree views:
//! 1. Developer/creator caches are scattered across many workspace directories, detached build dirs,
//!    and user profile caches; grouping them by ecosystem shows total footprint at a glance without
//!    double-counting nested folders.
//! 2. Not all regenerable caches carry equal cleanup cost: deleting an actively warm `target/debug`
//!    touched 10 minutes ago costs a full recompile wait, whereas dormant 30+ day caches cost zero friction.

use crate::{ArenaTree, ClassificationEvidence, NodeFlags, NodeId, ReclaimCategory};

/// Activity temperature of a regenerable cache or subtree inferred from last modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheTemperature {
	/// Modified within the active window (default `<= 7` days): actively used; cleanup incurs immediate rebuild time.
	WarmActive,
	/// Modified between the active and dormant windows (`8..=30` days).
	CoolIdle,
	/// Untouched beyond the dormant threshold (`> 30` days): low-friction cleanup candidate.
	ColdDormant,
	/// Modification timestamp unavailable (`<= 0`).
	UnknownAge,
}

impl CacheTemperature {
	#[must_use]
	#[allow(clippy::cast_lossless)]
	pub const fn classify(now_unix_secs: i64, mtime_unix_secs: i64, warm_days: u32, dormant_days: u32) -> Self {
		if now_unix_secs <= 0 || mtime_unix_secs <= 0 {
			return Self::UnknownAge;
		}
		let elapsed = now_unix_secs.saturating_sub(mtime_unix_secs);
		if elapsed <= (warm_days as i64) * 86_400 {
			Self::WarmActive
		} else if elapsed <= (dormant_days as i64) * 86_400 {
			Self::CoolIdle
		} else {
			Self::ColdDormant
		}
	}

	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::WarmActive => "warm_active",
			Self::CoolIdle => "cool_idle",
			Self::ColdDormant => "cold_dormant",
			Self::UnknownAge => "unknown_age",
		}
	}
}

/// Cross-directory technical ecosystem grouping.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EcosystemKind {
	RustBuildAndToolchains = 0,
	NodeAndWebPackages = 1,
	PythonAndCondaEnvironments = 2,
	EngineGraphicsAndShaderCaches = 3,
	GeneralBuildCaches = 4,
	VirtualDisksAndContainers = 5,
	MachineLearningWeights = 6,
	ColdArchivesAndDownloads = 7,
}

impl EcosystemKind {
	pub const ALL: [Self; 8] = [
		Self::RustBuildAndToolchains,
		Self::NodeAndWebPackages,
		Self::PythonAndCondaEnvironments,
		Self::EngineGraphicsAndShaderCaches,
		Self::GeneralBuildCaches,
		Self::VirtualDisksAndContainers,
		Self::MachineLearningWeights,
		Self::ColdArchivesAndDownloads,
	];

	#[must_use]
	pub const fn label(self) -> &'static str {
		match self {
			Self::RustBuildAndToolchains => "Rust Build Artifacts & Toolchains",
			Self::NodeAndWebPackages => "Node.js / Web Packages & Bundler Caches",
			Self::PythonAndCondaEnvironments => "Python Virtualenvs, Conda & Tool Caches",
			Self::EngineGraphicsAndShaderCaches => "3D / Game Engines, VRChat & GPU Shader Caches",
			Self::GeneralBuildCaches => "Native & General Build Caches (CMake / Gradle / Bazel)",
			Self::VirtualDisksAndContainers => "Virtual Disk Images (.vhdx)",
			Self::MachineLearningWeights => "Machine Learning Model Checkpoints & Weights",
			Self::ColdArchivesAndDownloads => "Downloads & Cold Untouched Data",
		}
	}

	#[must_use]
	pub const fn label_ja(self) -> &'static str {
		match self {
			Self::RustBuildAndToolchains => "Rust ビルドキャッシュ ＆ ツールチェーン (target 等)",
			Self::NodeAndWebPackages => "Node.js / Web パッケージキャッシュ (node_modules 等)",
			Self::PythonAndCondaEnvironments => "Python 仮想環境・Conda・キャッシュ (.venv 等)",
			Self::EngineGraphicsAndShaderCaches => "3D / ゲームエンジン・VRChat・GPU シェーダーキャッシュ",
			Self::GeneralBuildCaches => "一般ビルド・一時キャッシュ (CMake / Gradle / Temp 等)",
			Self::VirtualDisksAndContainers => "WSL2 / コンテナー仮想ディスク (.vhdx)",
			Self::MachineLearningWeights => "AI / 機械学習モデルの重みファイル (.safetensors 等)",
			Self::ColdArchivesAndDownloads => "Downloads ＆ 長期間触っていない大容量ファイル",
		}
	}
}

/// Aggregated metrics for a single [`EcosystemKind`] with zero nested double-counting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcosystemBucket {
	pub kind: EcosystemKind,
	pub allocated_bytes: u64,
	pub warm_active_bytes: u64,
	pub cool_idle_bytes: u64,
	pub cold_dormant_bytes: u64,
	pub unknown_age_bytes: u64,
	pub descendant_items: u64,
	pub root_count: u32,
	/// Up to 5 largest root `NodeId`s contributing to this bucket.
	pub largest_roots: Vec<NodeId>,
}

impl EcosystemBucket {
	#[must_use]
	const fn new(kind: EcosystemKind) -> Self {
		Self {
			kind,
			allocated_bytes: 0,
			warm_active_bytes: 0,
			cool_idle_bytes: 0,
			cold_dormant_bytes: 0,
			unknown_age_bytes: 0,
			descendant_items: 0,
			root_count: 0,
			largest_roots: Vec::new(),
		}
	}
}

/// Subtree flagged for disproportionately high file/entry density (NTFS MFT / `inode` / backup bottleneck).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighDensityHotspot {
	pub node: NodeId,
	pub path: String,
	pub descendant_count: u32,
	pub allocated_bytes: u64,
	pub average_bytes_per_item: u64,
	pub category: ReclaimCategory,
}

/// Options for [`analyze_ecosystems`].
#[derive(Debug, Clone, Copy)]
pub struct EcosystemOptions {
	pub now_unix_secs: i64,
	pub warm_days: u32,
	pub dormant_days: u32,
	/// Minimum descendant count to surface a directory as a [`HighDensityHotspot`] (default: `10_000`).
	pub min_hotspot_items: u32,
	pub max_hotspots: usize,
}

impl Default for EcosystemOptions {
	fn default() -> Self {
		Self {
			now_unix_secs: 0,
			warm_days: 7,
			dormant_days: 30,
			min_hotspot_items: 10_000,
			max_hotspots: 15,
		}
	}
}

/// Complete cross-tree ecosystem & temperature report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcosystemReport {
	pub buckets: Vec<EcosystemBucket>,
	pub regenerable_warm_bytes: u64,
	pub regenerable_cool_bytes: u64,
	pub regenerable_cold_bytes: u64,
	pub high_density_hotspots: Vec<HighDensityHotspot>,
}

/// Performs a single non-overlapping top-down sweep over `tree` to aggregate ecosystems,
/// cache temperatures, and high file-density (`inode` / MFT) hotspots.
#[must_use]
pub fn analyze_ecosystems(tree: &ArenaTree, options: EcosystemOptions) -> EcosystemReport {
	let Some(root) = tree.root_id() else {
		return EcosystemReport {
			buckets: Vec::new(),
			regenerable_warm_bytes: 0,
			regenerable_cool_bytes: 0,
			regenerable_cold_bytes: 0,
			high_density_hotspots: Vec::new(),
		};
	};
	let now = if options.now_unix_secs > 0 {
		options.now_unix_secs
	} else {
		tree.scanned_at_unix_secs
	};
	let opts = EcosystemOptions {
		now_unix_secs: now,
		..options
	};

	let mut buckets: [EcosystemBucket; 8] = EcosystemKind::ALL.map(EcosystemBucket::new);
	let mut regen_warm = 0_u64;
	let mut regen_cool = 0_u64;
	let mut regen_cold = 0_u64;
	let mut hotspots: Vec<HighDensityHotspot> = Vec::new();

	let mut acc = WalkAcc {
		buckets: &mut buckets,
		regen_warm: &mut regen_warm,
		regen_cool: &mut regen_cool,
		regen_cold: &mut regen_cold,
	};
	walk_ecosystems(tree, root, opts, &mut acc);
	collect_density_hotspots(tree, root, opts, &mut hotspots);

	for b in &mut buckets {
		b.largest_roots
			.sort_by(|&a, &c| tree.allocated_bytes[c.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));
		b.largest_roots.truncate(5);
	}

	let mut active_buckets: Vec<EcosystemBucket> = buckets.into_iter().filter(|b| b.allocated_bytes > 0).collect();
	active_buckets.sort_by_key(|a| std::cmp::Reverse(a.allocated_bytes));

	hotspots.sort_by(|a, b| {
		b.descendant_count
			.cmp(&a.descendant_count)
			.then_with(|| a.average_bytes_per_item.cmp(&b.average_bytes_per_item))
	});
	hotspots.truncate(opts.max_hotspots);

	EcosystemReport {
		buckets: active_buckets,
		regenerable_warm_bytes: regen_warm,
		regenerable_cool_bytes: regen_cool,
		regenerable_cold_bytes: regen_cold,
		high_density_hotspots: hotspots,
	}
}

struct WalkAcc<'a> {
	buckets: &'a mut [EcosystemBucket; 8],
	regen_warm: &'a mut u64,
	regen_cool: &'a mut u64,
	regen_cold: &'a mut u64,
}

fn collect_density_hotspots(tree: &ArenaTree, node: NodeId, opts: EcosystemOptions, hotspots: &mut Vec<HighDensityHotspot>) {
	let idx = node.0 as usize;
	let flags = tree.flags[idx];
	if !flags.contains(NodeFlags::IS_DIR) || flags.contains(NodeFlags::ACCESS_DENIED) || flags.contains(NodeFlags::IS_SENSITIVE_DIR) {
		return;
	}
	let desc = tree.descendant_count[idx];
	if desc < opts.min_hotspot_items {
		return;
	}

	let max_child_desc = tree
		.children_of(node)
		.filter(|&c| tree.flags[c.0 as usize].contains(NodeFlags::IS_DIR))
		.map(|c| tree.descendant_count[c.0 as usize])
		.max()
		.unwrap_or(0);

	// Record this directory when items fan out here (no single child directory holds >=80% of items, or no child meets threshold)
	if node != NodeId(0) && (max_child_desc < opts.min_hotspot_items || u64::from(max_child_desc) * 10 < u64::from(desc) * 8) {
		let bytes = tree.allocated_bytes[idx];
		hotspots.push(HighDensityHotspot {
			node,
			path: tree.node_path(node),
			descendant_count: desc,
			allocated_bytes: bytes,
			average_bytes_per_item: bytes / u64::from(desc.max(1)),
			category: tree.category[idx],
		});
		return;
	}

	for child in tree.children_of(node) {
		collect_density_hotspots(tree, child, opts, hotspots);
	}
}

fn walk_ecosystems(tree: &ArenaTree, node: NodeId, opts: EcosystemOptions, acc: &mut WalkAcc<'_>) {
	let idx = node.0 as usize;
	let flags = tree.flags[idx];
	if flags.contains(NodeFlags::ACCESS_DENIED) {
		return;
	}

	let bytes = tree.allocated_bytes[idx];
	let desc = tree.descendant_count[idx];
	let is_dir = flags.contains(NodeFlags::IS_DIR);
	let name = tree.node_name(node);

	if let Some(eco) = classify_node_ecosystem(tree, node, name, is_dir) {
		if bytes > 0 {
			let temp = CacheTemperature::classify(opts.now_unix_secs, tree.mtime_unix_secs[idx], opts.warm_days, opts.dormant_days);
			let slot = &mut acc.buckets[eco as usize];
			slot.allocated_bytes = slot.allocated_bytes.saturating_add(bytes);
			slot.descendant_items = slot.descendant_items.saturating_add(u64::from(desc).max(1));
			slot.root_count = slot.root_count.saturating_add(1);
			slot.largest_roots.push(node);
			match temp {
				CacheTemperature::WarmActive => slot.warm_active_bytes = slot.warm_active_bytes.saturating_add(bytes),
				CacheTemperature::CoolIdle => slot.cool_idle_bytes = slot.cool_idle_bytes.saturating_add(bytes),
				CacheTemperature::ColdDormant => slot.cold_dormant_bytes = slot.cold_dormant_bytes.saturating_add(bytes),
				CacheTemperature::UnknownAge => slot.unknown_age_bytes = slot.unknown_age_bytes.saturating_add(bytes),
			}

			if tree.category[idx] == ReclaimCategory::RegenerableCache {
				match temp {
					CacheTemperature::WarmActive | CacheTemperature::UnknownAge => {
						*acc.regen_warm = acc.regen_warm.saturating_add(bytes);
					}
					CacheTemperature::CoolIdle => {
						*acc.regen_cool = acc.regen_cool.saturating_add(bytes);
					}
					CacheTemperature::ColdDormant => {
						*acc.regen_cold = acc.regen_cold.saturating_add(bytes);
					}
				}
			}
		}
		// Stop descending so nested `node_modules` or `target` subdirectories are never double-counted!
		return;
	}

	if is_dir {
		for child in tree.children_of(node) {
			walk_ecosystems(tree, child, opts, acc);
		}
	}
}

fn classify_node_ecosystem(tree: &ArenaTree, node: NodeId, name: &str, is_dir: bool) -> Option<EcosystemKind> {
	let idx = node.0 as usize;
	match tree.evidence[idx] {
		ClassificationEvidence::RustCargoTarget
		| ClassificationEvidence::CachedirTagBuildOutput
		| ClassificationEvidence::CargoRegistryExtractedSrc => return Some(EcosystemKind::RustBuildAndToolchains),
		ClassificationEvidence::NodeModulesWithPackageJson | ClassificationEvidence::NodeModulesStandalone => {
			return Some(EcosystemKind::NodeAndWebPackages);
		}
		ClassificationEvidence::PythonVirtualEnv | ClassificationEvidence::PythonToolCache | ClassificationEvidence::CondaEnvironment => {
			return Some(EcosystemKind::PythonAndCondaEnvironments);
		}
		ClassificationEvidence::UnrealEngineCache
		| ClassificationEvidence::UnityProjectCache
		| ClassificationEvidence::VrchatDownloadCache
		| ClassificationEvidence::GpuOrAppDerivedCache => {
			return Some(EcosystemKind::EngineGraphicsAndShaderCaches);
		}
		ClassificationEvidence::BuildToolCache => {
			if matches!(name, ".next" | ".nuxt" | ".turbo") {
				return Some(EcosystemKind::NodeAndWebPackages);
			}
			return Some(EcosystemKind::GeneralBuildCaches);
		}
		ClassificationEvidence::VhdxVirtualDisk => return Some(EcosystemKind::VirtualDisksAndContainers),
		ClassificationEvidence::ColdUntouchedData => return Some(EcosystemKind::ColdArchivesAndDownloads),
		_ => {}
	}

	if is_dir {
		if name == ".rustup" {
			return Some(EcosystemKind::RustBuildAndToolchains);
		}
		if name.eq_ignore_ascii_case("Downloads") && node != NodeId(0) {
			return Some(EcosystemKind::ColdArchivesAndDownloads);
		}
	} else if let Some((_, ext)) = name.rsplit_once('.')
		&& matches!(ext.to_ascii_lowercase().as_str(), "safetensors" | "gguf" | "ckpt" | "onnx" | "pth")
		&& tree.allocated_bytes[idx] >= 64 * 1024 * 1024
	{
		return Some(EcosystemKind::MachineLearningWeights);
	}
	None
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ColdDataPolicy;

	#[test]
	fn separates_warm_and_cold_caches_by_ecosystem_without_double_counting_and_detects_hotspots() {
		let now = 1_800_000_000_i64;
		let mut tree = ArenaTree::with_capacity(24);
		tree.root_path = "C:/workspace".to_owned();
		tree.scanned_at_unix_secs = now;
		let root = tree.add_node(NodeId::NONE, "workspace", 0, 0, now, NodeFlags::IS_DIR);

		// Active Rust project (`mtime = now - 1h` -> WarmActive)
		let p_warm = tree.add_node(root, "active-crate", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(p_warm, "Cargo.toml", 512, 4096, now, NodeFlags::default());
		let t_warm = tree.add_node(p_warm, "target", 0, 0, now - 3600, NodeFlags::IS_DIR);
		tree.add_node(t_warm, "liba.rlib", 100_000_000, 100_003_840, now - 3600, NodeFlags::default());

		// Dormant Rust project (`mtime = now - 45d` -> ColdDormant)
		let p_cold = tree.add_node(root, "old-crate", 0, 0, now - 45 * 86_400, NodeFlags::IS_DIR);
		tree.add_node(p_cold, "Cargo.toml", 512, 4096, now - 45 * 86_400, NodeFlags::default());
		let t_cold = tree.add_node(p_cold, "target", 0, 0, now - 45 * 86_400, NodeFlags::IS_DIR);
		tree.add_node(
			t_cold,
			"libold.rlib",
			250_000_000,
			250_003_456,
			now - 45 * 86_400,
			NodeFlags::default(),
		);

		// Nested node_modules (`node_modules/pkg/node_modules` must NOT double-count!)
		let web = tree.add_node(root, "webapp", 0, 0, now, NodeFlags::IS_DIR);
		tree.add_node(web, "package.json", 512, 4096, now, NodeFlags::default());
		let nm = tree.add_node(web, "node_modules", 0, 0, now - 60 * 86_400, NodeFlags::IS_DIR);
		let sub_nm = tree.add_node(nm, "node_modules", 0, 0, now - 60 * 86_400, NodeFlags::IS_DIR);
		for i in 0..12 {
			tree.add_node(
				sub_nm,
				&format!("f_{i}.js"),
				1_000_000,
				1_003_520,
				now - 60 * 86_400,
				NodeFlags::default(),
			);
		}

		// Model weight file
		tree.add_node(root, "model.safetensors", 500_000_000, 500_002_816, now, NodeFlags::default());

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());

		let rep = analyze_ecosystems(
			&tree,
			EcosystemOptions {
				now_unix_secs: now,
				min_hotspot_items: 10,
				..EcosystemOptions::default()
			},
		);

		let rust_b = rep
			.buckets
			.iter()
			.find(|b| b.kind == EcosystemKind::RustBuildAndToolchains)
			.expect("rust bucket");
		assert_eq!(rust_b.warm_active_bytes, 100_003_840);
		assert_eq!(rust_b.cold_dormant_bytes, 250_003_456);
		assert_eq!(rust_b.allocated_bytes, 100_003_840 + 250_003_456);

		let node_b = rep
			.buckets
			.iter()
			.find(|b| b.kind == EcosystemKind::NodeAndWebPackages)
			.expect("node bucket");
		assert_eq!(node_b.allocated_bytes, 12 * 1_003_520, "nested node_modules must be counted once");
		assert_eq!(rep.regenerable_warm_bytes, 100_003_840);
		assert_eq!(rep.regenerable_cold_bytes, 250_003_456 + 12 * 1_003_520);
		assert_eq!(rep.high_density_hotspots.len(), 1);
	}
}

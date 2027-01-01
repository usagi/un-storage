//! Core zero-pointer `SoA` arena tree, path-segment interner, evidence-backed semantic
//! cleanup classifier, two-stage human/MCP staging basket, `.unsnap` snapshot codec,
//! instant time-diff engine, and streaming exporters for **U.N. Storage**.

use std::fmt::Write as _;

pub mod basket;
pub mod cargo_output;
pub mod diff;
pub mod discovery;
pub mod ecosystem;
pub mod export;
pub mod forecast;
pub mod lang;
pub mod ownership;
pub mod place;
pub mod plan;
pub mod protection;
pub mod relief;
pub mod snapshot;
pub mod temp;

pub use basket::{
	CleanupBasket, PlannedAction, RecoveryBreakdown, StagedCandidate, check_external_proposal, check_whole, proposable_nodes,
};
pub use cargo_output::{CargoOutput, CargoProfile, analyze_cargo_output, foreign_in_build, foreign_in_selection};
pub use diff::{DiffEntry, DiffKind, DiffOptions, SnapshotDiff, diff_trees};
pub use discovery::{
	DiscoveryInsight, DiscoveryOptions, Guidance, InsightKind, KeptProfileReason, RustTargetTrimPlan, TrustTier, analyze_rust_target_trim,
	discover_insights,
};
pub use ecosystem::{
	CacheTemperature, EcosystemBucket, EcosystemKind, EcosystemOptions, EcosystemReport, HighDensityHotspot, analyze_ecosystems,
};
pub use export::{ExportFilter, export_jsonl, export_markdown_report, export_streaming_csv, format_bytes};
pub use forecast::{FreeSpace, Horizon, forecast};
pub use lang::pick;
pub use place::is_fixed_place;
pub use plan::{PlanIssue, PlanIssueKind, PlanIssueSeverity, ValidatedCleanupPlan, ValidatedPlanItem, compute_relative_archive_subpath};
pub use relief::{ReliefPlan, ReliefStep, is_low_on_space, plan_relief};
pub use snapshot::{SnapshotError, load_unsnap, load_unsnap_from_file, save_unsnap, save_unsnap_to_file};
pub use temp::{
	TEMP_IDLE_SECS, idle_temp_parts, is_repository_mark, is_temp_name, is_temp_shelf, needs_live_check, removable_bytes, temp_depth,
	temp_inside,
};

/// Folder holding items in seven-day custody. Classified as protected wherever it appears.
pub const CUSTODY_DIR_NAME: &str = "UNStorage-Custody";

/// Compact `u32` handle into [`SegmentPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SymbolId(pub u32);

/// Compact `u32` handle into [`ArenaTree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

impl NodeId {
	pub const NONE: Self = Self(u32::MAX);

	#[must_use]
	pub const fn is_some(self) -> bool {
		self.0 != u32::MAX
	}

	#[must_use]
	pub const fn is_none(self) -> bool {
		self.0 == u32::MAX
	}
}

/// Multiplies eight bytes at a time and mixes the high half back in. File names are not chosen to collide with it, and
/// a bad case costs time only.
#[allow(clippy::cast_possible_truncation)]
fn hash_segment(segment: &str) -> usize {
	const MULTIPLIER: u64 = 0x9E37_79B9_7F4A_7C15;
	let (words, rest) = segment.as_bytes().as_chunks::<8>();
	let mut tail = [0; 8];
	tail[..rest.len()].copy_from_slice(rest);
	let mix = |h: u64, word: [u8; 8]| {
		let h = (h ^ u64::from_le_bytes(word)).wrapping_mul(MULTIPLIER);
		h ^ (h >> 32)
	};
	mix(words.iter().copied().fold(segment.len() as u64, mix), tail) as usize
}

/// What a name alone says about a directory or file called that. Names repeat, so this is worked out once per symbol.
#[derive(Debug, Clone, Copy)]
pub struct NameKind {
	dir: (ReclaimCategory, ClassificationEvidence),
	file: (ReclaimCategory, ClassificationEvidence),
	sensitive_dir: bool,
}

impl NameKind {
	#[must_use]
	pub fn of(name: &str) -> Self {
		Self {
			dir: classify_segment_with_evidence(name, true),
			file: classify_segment_with_evidence(name, false),
			sensitive_dir: is_sensitive_directory_name(name),
		}
	}
}

/// Contiguous UTF-8 path-segment interner eliminating duplicate directory/file name allocations.
#[derive(Debug, Default, Clone)]
pub struct SegmentPool {
	blob: String,
	spans: Vec<(u32, u32)>,
	/// Open-addressing table of symbol numbers plus one; its length is a power of two and at most half of it is used.
	table: Vec<u32>,
}

impl SegmentPool {
	#[must_use]
	pub fn new() -> Self {
		Self::default()
	}

	#[must_use]
	pub fn with_capacity(symbols: usize, blob_bytes: usize) -> Self {
		Self {
			blob: String::with_capacity(blob_bytes),
			spans: Vec::with_capacity(symbols),
			table: vec![0; (symbols * 2).next_power_of_two()],
		}
	}

	/// Interns a single path component (`"target"`, `"node_modules"`, `"ext4.vhdx"`, etc.).
	///
	/// # Panics
	/// Panics if total interned string bytes or symbol count exceed `u32::MAX`.
	pub fn intern(&mut self, segment: &str) -> SymbolId {
		if (self.spans.len() + 1) * 2 > self.table.len() {
			self.grow();
		}
		let slot = match self.find(segment) {
			Ok(id) => return id,
			Err(slot) => slot,
		};
		let start = u32::try_from(self.blob.len()).expect("segment pool exceeded 4 GiB");
		self.blob.push_str(segment);
		let end = u32::try_from(self.blob.len()).expect("segment pool exceeded 4 GiB");
		let id = SymbolId(u32::try_from(self.spans.len()).expect("symbol count exceeded u32::MAX"));
		self.spans.push((start, end));
		self.table[slot] = id.0 + 1;
		id
	}

	/// Looks up an already-interned symbol without mutating the pool ($O(1)$).
	#[must_use]
	pub fn lookup_symbol(&self, segment: &str) -> Option<SymbolId> {
		if self.table.is_empty() {
			return None;
		}
		self.find(segment).ok()
	}

	/// The symbol of `segment`, or the free slot where it belongs.
	fn find(&self, segment: &str) -> Result<SymbolId, usize> {
		let mask = self.table.len() - 1;
		let mut slot = hash_segment(segment) & mask;
		while let Some(number) = self.table[slot].checked_sub(1) {
			let id = SymbolId(number);
			if self.resolve(id) == Some(segment) {
				return Ok(id);
			}
			slot = (slot + 1) & mask;
		}
		Err(slot)
	}

	fn grow(&mut self) {
		let mask = (self.table.len() * 2).max(64) - 1;
		let mut table = vec![0; mask + 1];
		for (id, segment) in self.iter() {
			let mut slot = hash_segment(segment) & mask;
			while table[slot] != 0 {
				slot = (slot + 1) & mask;
			}
			table[slot] = id.0 + 1;
		}
		self.table = table;
	}

	#[must_use]
	pub fn resolve(&self, id: SymbolId) -> Option<&str> {
		let &(start, end) = self.spans.get(id.0 as usize)?;
		self.blob.get((start as usize)..(end as usize))
	}

	#[must_use]
	pub fn len(&self) -> usize {
		self.spans.len()
	}

	#[must_use]
	pub fn is_empty(&self) -> bool {
		self.spans.is_empty()
	}

	#[must_use]
	pub fn blob_bytes_len(&self) -> usize {
		self.blob.len()
	}

	/// Iterates over all interned `(SymbolId, &str)` pairs in symbol ID order.
	pub fn iter(&self) -> impl Iterator<Item = (SymbolId, &str)> {
		self.spans.iter().enumerate().filter_map(|(idx, &(s, e))| {
			let id = SymbolId(u32::try_from(idx).ok()?);
			let text = self.blob.get((s as usize)..(e as usize))?;
			Some((id, text))
		})
	}
}

/// Semantic cleanup meaning of a storage node (prioritizing safe, joyful tidying over raw extension colors).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReclaimCategory {
	/// Regenerable build or package caches (`target/`, `node_modules/`, UE `Intermediate/`, `.venv`, etc.).
	RegenerableCache = 0,
	/// Unreclaimed slack inside a dynamic virtual disk (e.g. NTFS `.vhdx` allocated size minus guest `ext4` used bytes).
	VirtualDiskSlack = 1,
	/// Large cold archive / media / dataset untouched for a long threshold (candidate to move to cold/NAS storage).
	ColdArchiveCandidate = 2,
	/// Protected OS, VCS `.git`, or active system metadata (guarded against accidental cleanup).
	ProtectedSystemOrVcs = 3,
	/// Ordinary user content.
	RegularContent = 4,
}

impl ReclaimCategory {
	#[must_use]
	pub const fn from_u8(raw: u8) -> Option<Self> {
		match raw {
			0 => Some(Self::RegenerableCache),
			1 => Some(Self::VirtualDiskSlack),
			2 => Some(Self::ColdArchiveCandidate),
			3 => Some(Self::ProtectedSystemOrVcs),
			4 => Some(Self::RegularContent),
			_ => None,
		}
	}
}

/// Concrete factual basis behind a node's [`ReclaimCategory`], surfaced in UI details and reports
/// so users know *why* an item is safe to regenerate, movable, protected, or uninspected.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ClassificationEvidence {
	#[default]
	None = 0,
	/// Rust `target/` directory adjacent to a `Cargo.toml` manifest.
	RustCargoTarget = 1,
	/// `node_modules/` directory adjacent to a `package.json` manifest.
	NodeModulesWithPackageJson = 2,
	/// `node_modules/` directory without an adjacent `package.json`.
	NodeModulesStandalone = 3,
	/// Python virtual environment (`.venv` / `venv` with `pyvenv.cfg`).
	PythonVirtualEnv = 4,
	/// Python bytecode or test/linter cache (`__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.tox`).
	PythonToolCache = 5,
	/// Unreal Engine build/derived cache (`Intermediate`, `DerivedDataCache`; `Saved` holds user data and is never a cache).
	UnrealEngineCache = 6,
	/// Unity project cache (`Library`, `Temp` adjacent to `Assets` and `ProjectSettings`).
	UnityProjectCache = 7,
	/// Frontend or build-tool cache (`.next`, `.nuxt`, `.turbo`, `.gradle`, `CMakeFiles`).
	BuildToolCache = 8,
	/// Dynamic virtual disk image (`.vhdx`); slack recovery requires guest inspection or compaction.
	VhdxVirtualDisk = 9,
	/// Large file or subtree untouched past the configured age threshold.
	ColdUntouchedData = 10,
	/// Version control repository metadata (`.git`, `.svn`, `.hg`).
	VcsRepositoryMetadata = 11,
	/// Protected OS or system volume directory (`Windows`, `$Recycle.Bin`, `/proc`, `/sys`, etc.).
	ProtectedOperatingSystem = 12,
	/// Metadata or directory listing could not be read due to permissions or lock.
	AccessDeniedOrUnreadable = 13,
	/// Standard `CACHEDIR.TAG` or `.rustc_info.json` / detached Cargo target directory.
	CachedirTagBuildOutput = 14,
	/// Conda / Mamba / Pixi environment directory containing `conda-meta/`.
	CondaEnvironment = 15,
	/// Extracted `crates.io` crate sources (`.cargo/registry/src`), re-extracted automatically from `.crate` cache.
	CargoRegistryExtractedSrc = 16,
	/// `VRChat` downloaded world/avatar/texture cache (`Cache-WindowsPlayer`, `HTTPCache-WindowsPlayer`, `TextureCache-WindowsPlayer`).
	VrchatDownloadCache = 17,
	/// GPU driver shader cache or browser/editor derived code cache (`DXCache`, `GPUCache`, `Code Cache`, `CachedExtensionVSIXs`).
	GpuOrAppDerivedCache = 18,
	/// Managed application, SDK, or game launcher installation directory (`Program Files`, `steamapps`, `/usr`).
	ManagedAppOrSdkBoundary = 19,
	/// Items this app holds for seven days before release.
	CustodyHolding = 20,
}

impl ClassificationEvidence {
	#[must_use]
	pub const fn from_u8(raw: u8) -> Option<Self> {
		match raw {
			0 => Some(Self::None),
			1 => Some(Self::RustCargoTarget),
			2 => Some(Self::NodeModulesWithPackageJson),
			3 => Some(Self::NodeModulesStandalone),
			4 => Some(Self::PythonVirtualEnv),
			5 => Some(Self::PythonToolCache),
			6 => Some(Self::UnrealEngineCache),
			7 => Some(Self::UnityProjectCache),
			8 => Some(Self::BuildToolCache),
			9 => Some(Self::VhdxVirtualDisk),
			10 => Some(Self::ColdUntouchedData),
			11 => Some(Self::VcsRepositoryMetadata),
			12 => Some(Self::ProtectedOperatingSystem),
			13 => Some(Self::AccessDeniedOrUnreadable),
			14 => Some(Self::CachedirTagBuildOutput),
			15 => Some(Self::CondaEnvironment),
			16 => Some(Self::CargoRegistryExtractedSrc),
			17 => Some(Self::VrchatDownloadCache),
			18 => Some(Self::GpuOrAppDerivedCache),
			19 => Some(Self::ManagedAppOrSdkBoundary),
			20 => Some(Self::CustodyHolding),
			_ => None,
		}
	}

	/// Concise factual explanation of the classification basis and rebuild/recovery implication.
	#[must_use]
	pub const fn explanation(self) -> &'static str {
		match self {
			Self::None => "Ordinary user content",
			Self::RustCargoTarget => "Cargo.toml detected in parent; regenerable via `cargo build` (re-compiles crates)",
			Self::NodeModulesWithPackageJson => "package.json detected in parent; regenerable via package manager install",
			Self::NodeModulesStandalone => "Standalone node_modules directory (no sibling package.json); verify before removal",
			Self::PythonVirtualEnv => "Python virtual environment; regenerable from lockfile/requirements",
			Self::PythonToolCache => "Python bytecode/linter/test cache; regenerated automatically on next run",
			Self::UnrealEngineCache => "Unreal Engine intermediate/derived cache; regenerated by Unreal Editor/UBT",
			Self::UnityProjectCache => "Unity project cache adjacent to Assets & ProjectSettings; rebuilt on project open",
			Self::BuildToolCache => "Framework or build-system cache; regenerated on next build",
			Self::VhdxVirtualDisk => "Virtual disk image (.vhdx); inspect guest ext4 usage to measure compactable slack",
			Self::ColdUntouchedData => "Large user data untouched beyond cold threshold; candidate to archive to external/NAS drive",
			Self::VcsRepositoryMetadata => "Version-control history (.git/.svn/.hg); protected against cleanup",
			Self::ProtectedOperatingSystem => "Operating system or volume metadata directory; protected against cleanup",
			Self::AccessDeniedOrUnreadable => "Unreadable due to permissions or file lock; excluded from cleanup",
			Self::CachedirTagBuildOutput => {
				"Detached Cargo build directory signature (.rustc_info.json / .cargo-lock); regenerable build cache"
			}
			Self::CondaEnvironment => "conda-meta directory detected; Conda/Mamba environment (manage via conda/mamba CLI)",
			Self::CargoRegistryExtractedSrc => {
				"Shared Cargo crate registry (.cargo/registry); protected from automatic cleanup so active/offline builds do not break"
			}
			Self::VrchatDownloadCache => "VRChat downloaded world/avatar cache; re-downloaded on world join (user saves/OSC untouched)",
			Self::GpuOrAppDerivedCache => "GPU shader or app derived bytecode/extension cache; rebuilt automatically on launch",
			Self::CustodyHolding => "Items U.N. Storage holds for seven days; restore or release them under In Custody",
			Self::ManagedAppOrSdkBoundary => "Installed application, SDK, or launcher-managed library; manage via OS/launcher uninstaller",
		}
	}

	/// Human-friendly Japanese explanation of *why* this item was classified and what happens if cleaned.
	#[must_use]
	pub const fn explanation_ja(self) -> &'static str {
		match self {
			Self::None => "通常のファイル・フォルダー（自動整理の対象外）",
			Self::RustCargoTarget => "親に Cargo.toml を確認。ソースは消えず、次回ビルド時に自動再生成されます",
			Self::NodeModulesWithPackageJson => "親に package.json を確認。パッケージ再インストールでいつでも復元できます",
			Self::NodeModulesStandalone => "単体の node_modules フォルダー（隣接 package.json なし・念のため確認推奨）",
			Self::PythonVirtualEnv => "Python 仮想環境（requirements / lockfile から再構築できます）",
			Self::PythonToolCache => "Python の実行・テスト用キャッシュ（次回実行時に自動で作られます）",
			Self::UnrealEngineCache => "Unreal Engine の中間キャッシュ（エディター起動やビルド時に再生成されます）",
			Self::UnityProjectCache => "Unity の Library / Temp キャッシュ（プロジェクトを開くと再構築されます）",
			Self::BuildToolCache => "ビルドツール・フレームワークの一時キャッシュ（次回実行時に再生成されます）",
			Self::VhdxVirtualDisk => "WSL2 等の仮想ディスク (.vhdx)。内部整理後にスラック圧縮で空きを回収できます",
			Self::ColdUntouchedData => "長期間更新されていない大容量データ（別ドライブへの退避に向いています）",
			Self::VcsRepositoryMetadata => "Git 等のバージョン管理履歴 (.git) — 誤削除防止のため保護されています",
			Self::ProtectedOperatingSystem => "OS・システムの重要領域 — 安全のため保護されています",
			Self::AccessDeniedOrUnreadable => "権限またはロック中のため読み取り不可（整理対象から除外）",
			Self::CachedirTagBuildOutput => "独立した Cargo ビルド署名 (.rustc_info.json 等) を確認（自動再生成されるキャッシュ）",
			Self::CondaEnvironment => "Conda / Mamba 仮想環境（直接削除せず conda コマンドでの管理を推奨）",
			Self::CargoRegistryExtractedSrc => {
				"共有 Cargo クレートキャッシュ (.cargo/registry) — 稼働中・オフラインのビルド保護のため自動掃除対象外"
			}
			Self::VrchatDownloadCache => "VRChat のワールド・アバターキャッシュ（入室時に再取得・設定や写真は無傷）",
			Self::GpuOrAppDerivedCache => "GPU シェーダー・アプリの高速化キャッシュ（起動時に自動で再作成されます）",
			Self::CustodyHolding => "U.N. Storage が 7 日間預かっている物（「預かり中」から戻す・空けることができます）",
			Self::ManagedAppOrSdkBoundary => "インストール済みアプリ・SDK・ゲームの本体領域（公式アンインストーラー管理）",
		}
	}
}

/// Converts verbose host WSL2 `.vhdx\[rootfs]\...` paths into `(distro_badge, linux_guest_path)`.
#[must_use]
pub fn split_virtual_guest_path(raw_path: &str) -> Option<(String, String)> {
	let normalized = raw_path.replace('\\', "/");
	let (vhdx_prefix, guest_rel) = if let Some((lhs, rhs)) = normalized.split_once("/[rootfs]") {
		(lhs, rhs)
	} else if let Some((lhs, rhs)) = normalized.split_once("::/") {
		(lhs, rhs)
	} else {
		let lhs = normalized.strip_suffix("/[vhdx-unreclaimed-slack]")?;
		return Some((
			extract_vhdx_distro_label(lhs),
			crate::say!(
				"[未回収の仮想ディスク余白 (VHDX Slack)]",
				"[Unused virtual disk space (VHDX slack)]"
			),
		));
	};
	let guest_path = if guest_rel.is_empty() {
		"/".to_owned()
	} else if guest_rel.starts_with('/') {
		guest_rel.to_owned()
	} else {
		format!("/{guest_rel}")
	};
	Some((extract_vhdx_distro_label(vhdx_prefix), guest_path))
}

fn extract_vhdx_distro_label(vhdx_file_path: &str) -> String {
	for seg in vhdx_file_path.split('/').rev() {
		let lower = seg.to_ascii_lowercase();
		if lower.contains("ubuntu") {
			return "WSL2: Ubuntu".to_owned();
		}
		if lower.contains("debian") {
			return "WSL2: Debian".to_owned();
		}
		if lower.contains("docker") {
			return "Docker VHDX".to_owned();
		}
		if seg.contains('_')
			&& let Some((pkg_head, _)) = seg.split_once('_')
			&& let Some(short) = pkg_head.rsplit('.').next()
			&& !short.is_empty()
		{
			return format!("WSL2: {short}");
		}
	}
	let fname = vhdx_file_path.rsplit('/').next().unwrap_or("VHDX");
	format!("VHDX: {fname}")
}

/// Formats a path for human display, rewriting 100+ char Store `.vhdx\[rootfs]\...` prefixes into `[WSL2: Ubuntu] /...`.
#[must_use]
pub fn friendly_display_path(raw_path: &str) -> String {
	if let Some((badge, guest)) = split_virtual_guest_path(raw_path) {
		format!("[{badge}] {guest}")
	} else {
		raw_path.to_owned()
	}
}

/// Threshold policy for identifying [`ReclaimCategory::ColdArchiveCandidate`] items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColdDataPolicy {
	/// Minimum elapsed seconds since last modification (default: 180 days).
	pub min_age_secs: i64,
	/// Minimum physical allocated size in bytes (default: 512 MiB).
	pub min_allocated_bytes: u64,
}

impl Default for ColdDataPolicy {
	fn default() -> Self {
		Self {
			min_age_secs: 180 * 86_400,
			min_allocated_bytes: 512 * 1024 * 1024,
		}
	}
}

/// Baseline single-segment classification used during initial node insertion before sibling-manifest refinement.
#[must_use]
pub fn classify_segment_with_evidence(name: &str, is_dir: bool) -> (ReclaimCategory, ClassificationEvidence) {
	if is_dir {
		match name {
			".git" | ".svn" | ".hg" => (ReclaimCategory::ProtectedSystemOrVcs, ClassificationEvidence::VcsRepositoryMetadata),
			CUSTODY_DIR_NAME => (ReclaimCategory::ProtectedSystemOrVcs, ClassificationEvidence::CustodyHolding),
			"System Volume Information" | "$Recycle.Bin" | "Windows" | "Recovery" | "proc" | "sys" | "dev" => (
				ReclaimCategory::ProtectedSystemOrVcs,
				ClassificationEvidence::ProtectedOperatingSystem,
			),
			"Program Files" | "Program Files (x86)" | "WindowsApps" | "steamapps" => {
				(ReclaimCategory::RegularContent, ClassificationEvidence::ManagedAppOrSdkBoundary)
			}
			"DXCache"
			| "D3DSCache"
			| "GLCache"
			| "NV_Cache"
			| "OptixCache"
			| "DxCache"
			| "DxcCache"
			| "VkCache"
			| "GPUCache"
			| "Code Cache"
			| "CachedExtensionVSIXs" => (ReclaimCategory::RegenerableCache, ClassificationEvidence::GpuOrAppDerivedCache),
			"node_modules" => (ReclaimCategory::RegenerableCache, ClassificationEvidence::NodeModulesStandalone),
			".venv" => (ReclaimCategory::RegenerableCache, ClassificationEvidence::PythonVirtualEnv),
			"__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".tox" => {
				(ReclaimCategory::RegenerableCache, ClassificationEvidence::PythonToolCache)
			}
			".next"
			| ".nuxt"
			| ".turbo"
			| ".gradle"
			| "CMakeFiles"
			| "CrashDumps"
			| "SquirrelTemp"
			| "iPad Temporary Files"
			| "iPhone Temporary Files" => (ReclaimCategory::RegenerableCache, ClassificationEvidence::BuildToolCache),
			_ => (ReclaimCategory::RegularContent, ClassificationEvidence::None),
		}
	} else if matches!(name, "pagefile.sys" | "hiberfil.sys" | "swapfile.sys") {
		(
			ReclaimCategory::ProtectedSystemOrVcs,
			ClassificationEvidence::ProtectedOperatingSystem,
		)
	} else if std::path::Path::new(name)
		.extension()
		.is_some_and(|ext| ext.eq_ignore_ascii_case("vhdx"))
	{
		(ReclaimCategory::VirtualDiskSlack, ClassificationEvidence::VhdxVirtualDisk)
	} else {
		(ReclaimCategory::RegularContent, ClassificationEvidence::None)
	}
}

/// Classifies well-known directory or virtual-disk names into [`ReclaimCategory`].
#[must_use]
pub fn classify_segment_name(name: &str, is_dir: bool) -> ReclaimCategory {
	classify_segment_with_evidence(name, is_dir).0
}

/// Returns `true` if a directory name commonly holds credentials or private keys and should have
/// individual child filenames redacted in exports and MCP responses by default.
#[must_use]
pub fn is_sensitive_directory_name(name: &str) -> bool {
	matches!(name, ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker" | "keyrings" | "Credentials")
}

bitflags_lite! {
	/// Per-node compact attribute flags.
	pub struct NodeFlags: u16 {
		const IS_DIR = 1 << 0;
		const IS_SYMLINK_OR_JUNCTION = 1 << 1;
		const IS_CLOUD_PLACEHOLDER = 1 << 2;
		const IS_VIRTUAL_FS_MOUNT = 1 << 3;
		const IS_HARDLINK_DEDUPED = 1 << 4;
		const ACCESS_DENIED = 1 << 5;
		const IS_SPARSE = 1 << 6;
		const IS_SENSITIVE_DIR = 1 << 7;
		const IS_MANAGED_APP_BOUNDARY = 1 << 8;
		const IS_PLAYER_DATA = 1 << 9;
		const IS_OWNED = 1 << 11;
		const CONTAINS_PLAYER_DATA = 1 << 10;
	}
}

macro_rules! bitflags_lite {
	(
		$(#[$meta:meta])*
		$vis:vis struct $name:ident: $ty:ty {
			$(const $flag:ident = $val:expr;)*
		}
	) => {
		$(#[$meta])*
		#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
		$vis struct $name(pub $ty);

		impl $name {
			$(pub const $flag: Self = Self($val);)*

			#[must_use]
			pub const fn contains(self, other: Self) -> bool {
				(self.0 & other.0) == other.0
			}

			#[must_use]
			pub const fn union(self, other: Self) -> Self {
				Self(self.0 | other.0)
			}
		}
	};
}
use bitflags_lite;

/// Names the classification pass looks for by spelling, worked out once per symbol instead of once per node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameMark {
	None,
	DotCargo,
	/// Held items keep their build markers but must not be offered again.
	DotTargetOrCustody,
	DotLocal,
	OtherDot,
	Uproject,
}

impl NameMark {
	fn of(name: &str) -> Self {
		if name == CUSTODY_DIR_NAME || name.eq_ignore_ascii_case(".target") {
			Self::DotTargetOrCustody
		} else if name.eq_ignore_ascii_case(".cargo") {
			Self::DotCargo
		} else if name == ".local" {
			Self::DotLocal
		} else if std::path::Path::new(name)
			.extension()
			.is_some_and(|ext| ext.eq_ignore_ascii_case("uproject"))
		{
			Self::Uproject
		} else if name.starts_with('.') {
			Self::OtherDot
		} else {
			Self::None
		}
	}
}

/// Structure-of-Arrays (`SoA`) arena tree designed for 10M+ filesystem & `.vhdx` nodes.
#[derive(Debug, Default, Clone)]
pub struct ArenaTree {
	pub root_path: String,
	pub scanned_at_unix_secs: i64,
	pub volume_total_bytes: u64,
	pub volume_free_bytes: u64,
	/// `allocated_bytes` came from the file system's own records: compressed files count what they occupy, and a file
	/// with several names counts once. Otherwise they are estimated from the file lengths.
	pub measured_sizes: bool,
	pub segments: SegmentPool,
	pub parent: Vec<NodeId>,
	pub first_child: Vec<NodeId>,
	pub next_sibling: Vec<NodeId>,
	pub name: Vec<SymbolId>,
	pub logical_bytes: Vec<u64>,
	pub allocated_bytes: Vec<u64>,
	pub mtime_unix_secs: Vec<i64>,
	/// Digest of what tells a file from another of the same name, size, and second. `0` when the scan did not note it;
	/// snapshots do not keep it.
	pub stamp: Vec<u32>,
	pub descendant_count: Vec<u32>,
	pub flags: Vec<NodeFlags>,
	pub category: Vec<ReclaimCategory>,
	pub evidence: Vec<ClassificationEvidence>,
}

impl NodeFlags {
	/// Whole-folder actions also cover every descendant. Siblings remain selectable.
	#[must_use]
	pub const fn covers_managed_data(self) -> bool {
		self.contains(Self::IS_OWNED) || self.contains(Self::IS_PLAYER_DATA) || self.contains(Self::CONTAINS_PLAYER_DATA)
	}
}

impl ArenaTree {
	// Run on both fresh scans and snapshots whose stored evidence predates these checks.
	fn guard_player_data(&mut self) {
		fn player_cache(name: &str) -> bool {
			["Cache-WindowsPlayer", "HTTPCache-WindowsPlayer", "TextureCache-WindowsPlayer"]
				.iter()
				.any(|s| name.eq_ignore_ascii_case(s))
		}
		fn data_dir(name: &str) -> bool {
			name.get(name.len().saturating_sub(5)..)
				.is_some_and(|s| s.eq_ignore_ascii_case("_Data"))
		}
		fn resources(parent: &str, child: &str) -> bool {
			(data_dir(parent) && (child.eq_ignore_ascii_case("PersistentData") || child.eq_ignore_ascii_case("StreamingAssets")))
				|| (parent.eq_ignore_ascii_case("PersistentData") && child.eq_ignore_ascii_case("Bundles"))
		}
		self.guard_owned();
		let parts = place::parts(&self.root_path);
		let inside = parts.windows(2).any(|p| resources(p[0], p[1]))
			|| parts.iter().take(parts.len().saturating_sub(1)).any(|part| player_cache(part));
		let mut protected = inside;
		for f in &mut self.flags {
			f.0 &= !NodeFlags::CONTAINS_PLAYER_DATA.0;
			protected |= f.covers_managed_data();
		}
		for idx in 0..self.len() {
			if !self.flags[idx].contains(NodeFlags::IS_DIR) {
				continue;
			}
			let node = NodeId(u32::try_from(idx).expect("arena exceeded u32::MAX nodes"));
			let name = if idx == 0 {
				parts.last().copied().unwrap_or_default()
			} else {
				self.node_name(node)
			};
			let mut anchor = idx;
			if idx == 0 && inside {
				// A focused scan can start several levels below the installation.
				self.flags[idx] = self.flags[idx].union(NodeFlags::IS_PLAYER_DATA);
				break;
			}
			if data_dir(name) || name.eq_ignore_ascii_case("PersistentData") {
				let parent = self.parent[idx];
				if data_dir(name)
					&& parent.is_some()
					&& self
						.children_of(parent)
						.any(|s| self.node_name(s).eq_ignore_ascii_case("UnityPlayer.dll"))
				{
					anchor = parent.0 as usize;
				} else if !self
					.children_of(node)
					.any(|s| self.flags[s.0 as usize].contains(NodeFlags::IS_DIR) && resources(name, self.node_name(s)))
				{
					continue;
				}
			} else if player_cache(name) {
				let path = self.node_path(node).replace('\\', "/").to_ascii_lowercase();
				if path
					.rsplit_once('/')
					.is_some_and(|(p, _)| p.ends_with("/appdata/locallow/vrchat/vrchat"))
					&& !self.flags[idx].contains(NodeFlags::ACCESS_DENIED)
				{
					self.category[idx] = ReclaimCategory::RegenerableCache;
					self.evidence[idx] = ClassificationEvidence::VrchatDownloadCache;
					continue;
				}
			} else {
				continue;
			}
			self.flags[anchor] = self.flags[anchor].union(NodeFlags::IS_PLAYER_DATA);
			protected = true;
		}
		if !protected {
			return;
		}
		for idx in 0..self.len() {
			let p = self.parent[idx];
			if self.flags[idx].contains(NodeFlags::IS_PLAYER_DATA)
				|| (p.is_some() && self.flags[p.0 as usize].contains(NodeFlags::IS_PLAYER_DATA))
			{
				self.flags[idx] = self.flags[idx]
					.union(NodeFlags::IS_PLAYER_DATA)
					.union(NodeFlags::IS_MANAGED_APP_BOUNDARY);
				if !self.flags[idx].contains(NodeFlags::ACCESS_DENIED) && self.category[idx] != ReclaimCategory::ProtectedSystemOrVcs {
					self.category[idx] = ReclaimCategory::RegularContent;
					self.evidence[idx] = ClassificationEvidence::ManagedAppOrSdkBoundary;
				}
			}
		}
		for idx in (0..self.len()).rev() {
			let p = self.parent[idx];
			if p.is_some() && self.flags[idx].covers_managed_data() {
				let f = &mut self.flags[p.0 as usize];
				*f = f.union(NodeFlags::CONTAINS_PLAYER_DATA);
			}
		}
	}

	#[must_use]
	pub fn with_capacity(cap: usize) -> Self {
		Self {
			root_path: String::new(),
			scanned_at_unix_secs: 0,
			volume_total_bytes: 0,
			volume_free_bytes: 0,
			measured_sizes: false,
			segments: SegmentPool::new(),
			parent: Vec::with_capacity(cap),
			first_child: Vec::with_capacity(cap),
			next_sibling: Vec::with_capacity(cap),
			name: Vec::with_capacity(cap),
			logical_bytes: Vec::with_capacity(cap),
			allocated_bytes: Vec::with_capacity(cap),
			mtime_unix_secs: Vec::with_capacity(cap),
			stamp: Vec::with_capacity(cap),
			descendant_count: Vec::with_capacity(cap),
			flags: Vec::with_capacity(cap),
			category: Vec::with_capacity(cap),
			evidence: Vec::with_capacity(cap),
		}
	}

	#[must_use]
	pub fn len(&self) -> usize {
		self.parent.len()
	}

	#[must_use]
	pub fn is_empty(&self) -> bool {
		self.parent.is_empty()
	}

	#[must_use]
	pub fn root_id(&self) -> Option<NodeId> {
		(!self.parent.is_empty()).then_some(NodeId(0))
	}

	#[must_use]
	pub fn node_name(&self, node: NodeId) -> &str {
		self.name
			.get(node.0 as usize)
			.copied()
			.and_then(|sym| self.segments.resolve(sym))
			.unwrap_or("")
	}

	/// Appends a node to the arena and links it under `parent`.
	///
	/// # Invariant
	/// `parent` must either be [`NodeId::NONE`] or an already-inserted node (`parent.0 < self.len()`).
	///
	/// # Panics
	/// Panics if the arena exceeds `u32::MAX` nodes or if `parent` refers to an out-of-bounds node.
	pub fn add_node(
		&mut self,
		parent: NodeId,
		segment_name: &str,
		logical_bytes: u64,
		allocated_bytes: u64,
		mtime_unix_secs: i64,
		flags: NodeFlags,
	) -> NodeId {
		let sym = self.segments.intern(segment_name);
		let kind = NameKind::of(segment_name);
		self.add_symbol(parent, sym, kind, logical_bytes, allocated_bytes, mtime_unix_secs, flags)
	}

	/// Like [`Self::add_node`] for a name already in [`Self::segments`], with its [`NameKind`].
	///
	/// # Panics
	/// Panics under the same conditions as [`Self::add_node`].
	#[allow(clippy::too_many_arguments)]
	pub fn add_symbol(
		&mut self,
		parent: NodeId,
		sym: SymbolId,
		kind: NameKind,
		logical_bytes: u64,
		allocated_bytes: u64,
		mtime_unix_secs: i64,
		mut flags: NodeFlags,
	) -> NodeId {
		let current_len = self.parent.len();
		let id = NodeId(u32::try_from(current_len).expect("arena exceeded u32::MAX nodes"));
		if parent.is_some() {
			assert!((parent.0 as usize) < current_len, "parent NodeId must precede child NodeId");
		}
		let is_dir = flags.contains(NodeFlags::IS_DIR);
		if is_dir && kind.sensitive_dir {
			flags = flags.union(NodeFlags::IS_SENSITIVE_DIR);
		}
		let (mut cat, mut ev) = if is_dir { kind.dir } else { kind.file };
		if ev == ClassificationEvidence::ProtectedOperatingSystem {
			let at_fs_root = parent == NodeId(0) || (parent.is_some() && self.node_name(parent) == "[rootfs]");
			if !at_fs_root {
				cat = ReclaimCategory::RegularContent;
				ev = ClassificationEvidence::None;
			}
		}
		if flags.contains(NodeFlags::ACCESS_DENIED) {
			ev = ClassificationEvidence::AccessDeniedOrUnreadable;
		}

		self.parent.push(parent);
		self.first_child.push(NodeId::NONE);
		let sib = if parent.is_some() {
			let prev = self.first_child[parent.0 as usize];
			self.first_child[parent.0 as usize] = id;
			prev
		} else {
			NodeId::NONE
		};
		self.next_sibling.push(sib);
		self.name.push(sym);
		self.logical_bytes.push(logical_bytes);
		self.allocated_bytes.push(allocated_bytes);
		self.mtime_unix_secs.push(mtime_unix_secs);
		self.stamp.push(0);
		self.descendant_count.push(0);
		self.flags.push(flags);
		self.category.push(cat);
		self.evidence.push(ev);
		id
	}

	/// Iterates over the immediate children of `node` without heap allocation.
	#[must_use]
	pub fn children_of(&self, node: NodeId) -> ChildIter<'_> {
		let next = self.first_child.get(node.0 as usize).copied().unwrap_or(NodeId::NONE);
		ChildIter { tree: self, current: next }
	}

	/// Reconstructs the display path of `node` using `root_path` (if set) or root segment name.
	#[must_use]
	pub fn node_path(&self, node: NodeId) -> String {
		let mut chain = Vec::new();
		let mut cur = node;
		while cur.is_some() {
			let Some(&p) = self.parent.get(cur.0 as usize) else {
				break;
			};
			chain.push(cur);
			cur = p;
		}
		chain.reverse();
		if chain.is_empty() {
			return String::new();
		}

		let sep = if self.root_path.ends_with("::/") || !self.root_path.contains('\\') {
			'/'
		} else {
			'\\'
		};
		let mut out = if self.root_path.is_empty() {
			self.node_name(chain[0]).to_owned()
		} else {
			let trimmed = self.root_path.trim_end_matches(['/', '\\']);
			// The root of a file system is nothing but its separator.
			if trimmed.is_empty() { "/" } else { trimmed }.to_owned()
		};
		for &part in chain.iter().skip(1) {
			if !out.is_empty() && !out.ends_with(['/', '\\']) {
				out.push(sep);
			}
			let _ = write!(out, "{}", self.node_name(part));
		}
		out
	}

	/// Resolves a relative subpath (e.g. `"crate-a/target"`) or full path under `root_path` to its [`NodeId`].
	#[must_use]
	pub fn resolve_subpath(&self, subpath_or_full: &str) -> Option<NodeId> {
		let mut current = self.root_id()?;
		let case_insensitive = self.root_path.contains('\\') || self.root_path.as_bytes().get(1) == Some(&b':');
		let norm_input = subpath_or_full.trim().replace('\\', "/");
		let norm_root = self.root_path.trim().replace('\\', "/");
		let trimmed_root = norm_root.trim_end_matches('/');

		let rel = if !trimmed_root.is_empty()
			&& let Some(prefix) = norm_input.get(..trimmed_root.len())
		{
			let matches_root = if case_insensitive {
				prefix.eq_ignore_ascii_case(trimmed_root)
			} else {
				prefix == trimmed_root
			};
			if matches_root && (norm_input.len() == trimmed_root.len() || norm_input.as_bytes().get(trimmed_root.len()) == Some(&b'/')) {
				&norm_input[trimmed_root.len()..]
			} else {
				norm_input.as_str()
			}
		} else {
			norm_input.as_str()
		};

		for seg in rel.split('/') {
			if seg.is_empty() || seg == "." {
				continue;
			}
			let found = self.children_of(current).find(|&child| self.node_name(child) == seg).or_else(|| {
				case_insensitive
					.then(|| {
						self.children_of(current)
							.find(|&child| self.node_name(child).eq_ignore_ascii_case(seg))
					})
					.flatten()
			})?;
			current = found;
		}
		Some(current)
	}

	/// Returns `true` if `ancestor` is a strict ancestor of `node` (or equal if `include_self` is set).
	#[must_use]
	pub fn is_ancestor(&self, ancestor: NodeId, mut node: NodeId, include_self: bool) -> bool {
		if !ancestor.is_some() || !node.is_some() {
			return false;
		}
		if include_self && ancestor == node {
			return true;
		}
		while let Some(&p) = self.parent.get(node.0 as usize) {
			if !p.is_some() {
				break;
			}
			if p == ancestor {
				return true;
			}
			node = p;
		}
		false
	}

	/// Returns `true` if `node` or any of its ancestors is marked [`ReclaimCategory::ProtectedSystemOrVcs`].
	#[must_use]
	pub fn is_protected_or_inside_protected(&self, mut node: NodeId) -> bool {
		while node.is_some() {
			let idx = node.0 as usize;
			if self.category.get(idx) == Some(&ReclaimCategory::ProtectedSystemOrVcs) {
				return true;
			}
			node = self.parent.get(idx).copied().unwrap_or(NodeId::NONE);
		}
		false
	}

	/// Returns `true` if `node` resides inside an expanded virtual disk image (`.vhdx` `[rootfs]` or `[vhdx-unreclaimed-slack]`),
	/// meaning host OS Trash / Archive cannot directly move it without operating inside the guest OS.
	#[must_use]
	pub fn is_virtual_guest_node(&self, mut node: NodeId) -> bool {
		if !node.is_some() {
			return false;
		}
		let start = node;
		while node.is_some() {
			let name = self.node_name(node);
			if matches!(name, "[rootfs]" | "[vhdx-unreclaimed-slack]") {
				return true;
			}
			let idx = node.0 as usize;
			if node != start && self.evidence.get(idx) == Some(&ClassificationEvidence::VhdxVirtualDisk) {
				return true;
			}
			node = self.parent.get(idx).copied().unwrap_or(NodeId::NONE);
		}
		self.root_path.contains("::/") || self.root_path.contains("[rootfs]")
	}

	/// Idempotent bottom-up rollup summing `logical_bytes`, `allocated_bytes`, `descendant_count`,
	/// and latest descendant `mtime_unix_secs` into ancestor directories in a single reverse linear sweep ($O(N)$).
	pub fn rollup_subtree_sizes(&mut self) {
		let len = self.parent.len();
		// A file stamped in the future (some archives do this) must not make its whole ancestry look freshly used.
		let newest_plausible = if self.scanned_at_unix_secs > 0 {
			self.scanned_at_unix_secs.saturating_add(86_400)
		} else {
			i64::MAX
		};
		for idx in 0..len {
			if self.first_child[idx].is_some() {
				self.logical_bytes[idx] = 0;
				self.allocated_bytes[idx] = 0;
				self.descendant_count[idx] = 0;
			} else {
				self.descendant_count[idx] = 0;
			}
		}

		for idx in (0..len).rev() {
			let p = self.parent[idx];
			if p.is_some() {
				let p_idx = p.0 as usize;
				self.logical_bytes[p_idx] = self.logical_bytes[p_idx].saturating_add(self.logical_bytes[idx]);
				self.allocated_bytes[p_idx] = self.allocated_bytes[p_idx].saturating_add(self.allocated_bytes[idx]);
				let sub_nodes = self.descendant_count[idx].saturating_add(1);
				self.descendant_count[p_idx] = self.descendant_count[p_idx].saturating_add(sub_nodes);
				let mtime = self.mtime_unix_secs[idx];
				if mtime > self.mtime_unix_secs[p_idx] && mtime <= newest_plausible {
					self.mtime_unix_secs[p_idx] = mtime;
				}
			}
		}
	}

	/// What `allocated_bytes` would be if they had been estimated from the file lengths.
	#[must_use]
	pub fn estimated_allocated_bytes(&self) -> Vec<u64> {
		if !self.measured_sizes {
			return self.allocated_bytes.clone();
		}
		let empty = NodeFlags::IS_CLOUD_PLACEHOLDER.0 | NodeFlags::IS_SYMLINK_OR_JUNCTION.0 | NodeFlags::IS_DIR.0;
		let mut virtual_guest = vec![false; self.len()];
		let mut out: Vec<u64> = (0..self.len())
			.map(|i| {
				let parent = self.parent[i];
				let flags = self.flags[i];
				virtual_guest[i] = flags.contains(NodeFlags::IS_VIRTUAL_FS_MOUNT) || parent.is_some() && virtual_guest[parent.0 as usize];
				if self.first_child[i].is_some() {
					0
				} else if virtual_guest[i] {
					self.allocated_bytes[i]
				} else if flags.0 & empty != 0 {
					0
				} else {
					self.logical_bytes[i].div_ceil(4096) * 4096
				}
			})
			.collect();
		for i in (1..out.len()).rev() {
			let parent = self.parent[i];
			if parent.is_some() {
				out[parent.0 as usize] = out[parent.0 as usize].saturating_add(out[i]);
			}
		}
		out
	}

	/// Context-aware $O(N)$ semantic classification pass using interned `SymbolId` checks on sibling manifests
	/// (`Cargo.toml` + `target/`, `.rustc_info.json` / `.cargo-lock`, `conda-meta/`, `package.json` + `node_modules/`,
	/// `Assets`+`ProjectSettings` + `Library/`, `*.uproject` + `Intermediate/`/`DerivedDataCache/`, `pyvenv.cfg`,
	/// managed app boundaries) and protected subtree guards (`.cargo/`, `.target/`, project `.local/`).
	#[allow(clippy::too_many_lines)]
	pub fn refine_semantic_categories(&mut self, now_unix_secs: i64, cold_policy: ColdDataPolicy) {
		let sym_cargo_toml = self.segments.lookup_symbol("Cargo.toml");
		let sym_target = self.segments.lookup_symbol("target");
		let sym_rustc_info = self.segments.lookup_symbol(".rustc_info.json");
		let sym_cargo_lock_dot = self.segments.lookup_symbol(".cargo-lock");
		let sym_fingerprint = self.segments.lookup_symbol(".fingerprint");
		let sym_deps = self.segments.lookup_symbol("deps");
		let sym_cmake_cache = self.segments.lookup_symbol("CMakeCache.txt");
		let sym_cmake_files = self.segments.lookup_symbol("CMakeFiles");
		let sym_execroot = self.segments.lookup_symbol("execroot");
		let sym_external = self.segments.lookup_symbol("external");
		let sym_conda_meta = self.segments.lookup_symbol("conda-meta");
		let sym_registry = self.segments.lookup_symbol("registry");
		let sym_src = self.segments.lookup_symbol("src");
		let sym_usr = self.segments.lookup_symbol("usr");
		let sym_opt = self.segments.lookup_symbol("opt");
		let sym_pkg_json = self.segments.lookup_symbol("package.json");
		let sym_node_modules = self.segments.lookup_symbol("node_modules");
		let sym_pyvenv_cfg = self.segments.lookup_symbol("pyvenv.cfg");
		let sym_assets = self.segments.lookup_symbol("Assets");
		let sym_proj_settings = self.segments.lookup_symbol("ProjectSettings");
		let sym_library = self.segments.lookup_symbol("Library");
		let sym_temp = self.segments.lookup_symbol("Temp");
		let sym_intermediate = self.segments.lookup_symbol("Intermediate");
		let sym_ddc = self.segments.lookup_symbol("DerivedDataCache");
		let sym_share = self.segments.lookup_symbol("share");

		let node_count = self.parent.len();
		let marks: Vec<NameMark> = self.segments.iter().map(|(_, name)| NameMark::of(name)).collect();
		let mut in_dot_cargo = vec![false; node_count];
		let mut in_dot_target = vec![false; node_count];
		let mut in_project_local = vec![false; node_count];

		for idx in 0..node_count {
			let p = self.parent[idx];
			if p.is_some() {
				let p_idx = p.0 as usize;
				if self.flags[p_idx].contains(NodeFlags::IS_MANAGED_APP_BOUNDARY) {
					self.flags[idx] = self.flags[idx].union(NodeFlags::IS_MANAGED_APP_BOUNDARY);
				}
				in_dot_cargo[idx] = in_dot_cargo[p_idx];
				in_dot_target[idx] = in_dot_target[p_idx];
				in_project_local[idx] = in_project_local[p_idx];
			}
			if self.evidence[idx] == ClassificationEvidence::ManagedAppOrSdkBoundary
				|| (p == NodeId(0) && (Some(self.name[idx]) == sym_usr || Some(self.name[idx]) == sym_opt))
			{
				self.evidence[idx] = ClassificationEvidence::ManagedAppOrSdkBoundary;
				self.flags[idx] = self.flags[idx].union(NodeFlags::IS_MANAGED_APP_BOUNDARY);
			}

			if self.flags[idx].contains(NodeFlags::ACCESS_DENIED) {
				self.evidence[idx] = ClassificationEvidence::AccessDeniedOrUnreadable;
				continue;
			}

			let is_dir = self.flags[idx].contains(NodeFlags::IS_DIR);
			let mark = marks[self.name[idx].0 as usize];
			let is_dot_cargo_dir = is_dir && mark == NameMark::DotCargo;
			let is_dot_target_dir = is_dir && mark == NameMark::DotTargetOrCustody;
			let is_dot_local_dir = is_dir && mark == NameMark::DotLocal;
			let starts_with_dot = !matches!(mark, NameMark::None | NameMark::Uproject);
			if is_dot_cargo_dir {
				in_dot_cargo[idx] = true;
			}
			if is_dot_target_dir {
				in_dot_target[idx] = true;
			}
			let Ok(raw_dir_id) = u32::try_from(idx) else {
				continue;
			};
			let dir_id = NodeId(raw_dir_id);
			if is_dot_local_dir {
				let has_xdg_share_dir = self.children_of(dir_id).any(|child| {
					let c_idx = child.0 as usize;
					self.flags[c_idx].contains(NodeFlags::IS_DIR) && Some(self.name[c_idx]) == sym_share
				});
				if !has_xdg_share_dir {
					in_project_local[idx] = true;
				}
			}

			if in_dot_cargo[idx] || in_dot_target[idx] || in_project_local[idx] {
				if self.category[idx] == ReclaimCategory::RegenerableCache {
					self.category[idx] = ReclaimCategory::RegularContent;
					self.evidence[idx] = ClassificationEvidence::None;
				}
				if in_dot_cargo[idx]
					&& is_dir
					&& Some(self.name[idx]) == sym_src
					&& p.is_some()
					&& Some(self.name[p.0 as usize]) == sym_registry
				{
					self.evidence[idx] = ClassificationEvidence::CargoRegistryExtractedSrc;
				}
				continue;
			}

			if !is_dir {
				continue;
			}

			let mut has_cargo_toml = false;
			let mut has_pkg_json = false;
			let mut has_pyvenv_cfg = false;
			let mut has_rustc_info = false;
			let mut has_cargo_dot_lock = false;
			let mut has_fingerprint = false;
			let mut has_deps = false;
			let mut has_cmake_cache = false;
			let mut has_cmake_files = false;
			let mut has_execroot = false;
			let mut has_external = false;
			let mut has_conda_meta = false;
			let mut has_assets = false;
			let mut has_proj_settings = false;
			let mut has_uproject = false;

			for child in self.children_of(dir_id) {
				let c_idx = child.0 as usize;
				let c_sym = Some(self.name[c_idx]);
				let c_is_dir = self.flags[c_idx].contains(NodeFlags::IS_DIR);
				has_cargo_toml |= c_sym.is_some() && c_sym == sym_cargo_toml;
				has_pkg_json |= c_sym.is_some() && c_sym == sym_pkg_json;
				has_pyvenv_cfg |= c_sym.is_some() && c_sym == sym_pyvenv_cfg;
				has_rustc_info |= c_sym.is_some() && c_sym == sym_rustc_info;
				has_cargo_dot_lock |= c_sym.is_some() && c_sym == sym_cargo_lock_dot;
				has_fingerprint |= c_is_dir && c_sym.is_some() && c_sym == sym_fingerprint;
				has_deps |= c_is_dir && c_sym.is_some() && c_sym == sym_deps;
				has_cmake_cache |= !c_is_dir && c_sym.is_some() && c_sym == sym_cmake_cache;
				has_cmake_files |= c_is_dir && c_sym.is_some() && c_sym == sym_cmake_files;
				has_execroot |= c_is_dir && c_sym.is_some() && c_sym == sym_execroot;
				has_external |= c_is_dir && c_sym.is_some() && c_sym == sym_external;
				has_conda_meta |= c_is_dir && c_sym.is_some() && c_sym == sym_conda_meta;
				has_assets |= c_is_dir && c_sym.is_some() && c_sym == sym_assets;
				has_proj_settings |= c_is_dir && c_sym.is_some() && c_sym == sym_proj_settings;
				has_uproject |= !c_is_dir && marks[self.name[c_idx].0 as usize] == NameMark::Uproject;
			}

			if self.category[idx] == ReclaimCategory::RegularContent && idx > 0 {
				if !starts_with_dot && (has_rustc_info || (has_cargo_dot_lock && has_fingerprint && has_deps)) {
					self.category[idx] = ReclaimCategory::RegenerableCache;
					self.evidence[idx] = ClassificationEvidence::CachedirTagBuildOutput;
				} else if (has_cmake_cache && has_cmake_files) || (has_execroot && has_external) {
					self.category[idx] = ReclaimCategory::RegenerableCache;
					self.evidence[idx] = ClassificationEvidence::BuildToolCache;
				} else if has_conda_meta {
					// Keep RegularContent so Conda environments are never auto-staged as DirectBasketSafe caches;
					// `discover_insights` surfaces them as ExternalToolHandoff (`conda env remove`).
					self.evidence[idx] = ClassificationEvidence::CondaEnvironment;
				} else if has_pyvenv_cfg {
					self.category[idx] = ReclaimCategory::RegenerableCache;
					self.evidence[idx] = ClassificationEvidence::PythonVirtualEnv;
				}
			}

			if has_cargo_toml || has_pkg_json || (has_assets && has_proj_settings) || has_uproject {
				let mut child = self.first_child[idx];
				while child.is_some() {
					let c_idx = child.0 as usize;
					child = self.next_sibling[c_idx];
					if !self.flags[c_idx].contains(NodeFlags::IS_DIR) {
						continue;
					}
					let c_sym = Some(self.name[c_idx]);
					if has_cargo_toml && c_sym == sym_target {
						self.category[c_idx] = ReclaimCategory::RegenerableCache;
						self.evidence[c_idx] = ClassificationEvidence::RustCargoTarget;
					} else if has_pkg_json && c_sym == sym_node_modules {
						self.category[c_idx] = ReclaimCategory::RegenerableCache;
						self.evidence[c_idx] = ClassificationEvidence::NodeModulesWithPackageJson;
					} else if has_assets && has_proj_settings && (c_sym == sym_library || c_sym == sym_temp) {
						self.category[c_idx] = ReclaimCategory::RegenerableCache;
						self.evidence[c_idx] = ClassificationEvidence::UnityProjectCache;
					} else if has_uproject && (c_sym == sym_intermediate || c_sym == sym_ddc) {
						self.category[c_idx] = ReclaimCategory::RegenerableCache;
						self.evidence[c_idx] = ClassificationEvidence::UnrealEngineCache;
					}
				}
			}
		}

		self.guard_player_data();
		// Cold archive candidate pass on large untouched regular user files (explicitly excluding managed apps/SDKs and protected dot-dirs!).
		if now_unix_secs > 0 {
			for idx in 1..node_count {
				if in_dot_cargo[idx] || in_dot_target[idx] || in_project_local[idx] || self.category[idx] != ReclaimCategory::RegularContent
				{
					continue;
				}
				let fl = self.flags[idx];
				if fl.contains(NodeFlags::IS_DIR)
					|| fl.contains(NodeFlags::ACCESS_DENIED)
					|| fl.contains(NodeFlags::IS_MANAGED_APP_BOUNDARY)
				{
					continue;
				}
				let mtime = self.mtime_unix_secs[idx];
				let Ok(raw_id) = u32::try_from(idx) else {
					continue;
				};
				if mtime > 0
					&& now_unix_secs.saturating_sub(mtime) >= cold_policy.min_age_secs
					&& self.allocated_bytes[idx] >= cold_policy.min_allocated_bytes
					&& !self.is_protected_or_inside_protected(NodeId(raw_id))
				{
					self.category[idx] = ReclaimCategory::ColdArchiveCandidate;
					self.evidence[idx] = ClassificationEvidence::ColdUntouchedData;
				}
			}
		}
	}
}

/// Zero-allocation iterator over immediate children of an [`ArenaTree`] node.
#[derive(Debug, Clone)]
pub struct ChildIter<'a> {
	tree: &'a ArenaTree,
	current: NodeId,
}

impl Iterator for ChildIter<'_> {
	type Item = NodeId;

	fn next(&mut self) -> Option<Self::Item> {
		if !self.current.is_some() {
			return None;
		}
		let yielded = self.current;
		self.current = self.tree.next_sibling.get(yielded.0 as usize).copied().unwrap_or(NodeId::NONE);
		Some(yielded)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn relative_unicode_path_need_not_align_with_root_byte_length() {
		let mut tree = ArenaTree::with_capacity(2);
		tree.root_path = "/work".into();
		let root = tree.add_node(NodeId::NONE, "work", 0, 0, 100, NodeFlags::IS_DIR);
		let photo = tree.add_node(root, "写真.jpg", 256, 4096, 100, NodeFlags::default());
		assert_eq!(tree.resolve_subpath("写真.jpg"), Some(photo));
		assert_eq!(tree.resolve_subpath("/work/写真.jpg"), Some(photo));
	}
	#[test]
	fn arena_interning_rollup_and_protected_basket_guard() {
		let mut tree = ArenaTree::with_capacity(12);
		tree.root_path = "C:/workspace".to_owned();
		let root = tree.add_node(NodeId::NONE, "workspace", 0, 0, 100, NodeFlags::IS_DIR);
		let git_dir = tree.add_node(root, ".git", 0, 0, 100, NodeFlags::IS_DIR);
		let pack = tree.add_node(git_dir, "pack.idx", 10_000, 12_288, 200, NodeFlags::default());

		let nm_a = tree.add_node(root, "node_modules", 0, 0, 100, NodeFlags::IS_DIR);
		let _pkg_a = tree.add_node(nm_a, "index.js", 50_000, 53_248, 300, NodeFlags::default());

		let sub = tree.add_node(root, "rust-crate", 0, 0, 100, NodeFlags::IS_DIR);
		let _cargo_toml = tree.add_node(sub, "Cargo.toml", 512, 4096, 400, NodeFlags::default());
		let rust_target = tree.add_node(sub, "target", 0, 0, 100, NodeFlags::IS_DIR);
		let _rlib = tree.add_node(rust_target, "libfoo.rlib", 150_000, 151_552, 500, NodeFlags::default());

		// A regular folder named "target" WITHOUT Cargo.toml must NOT be misclassified!
		let docs = tree.add_node(root, "docs", 0, 0, 100, NodeFlags::IS_DIR);
		let non_rust_target = tree.add_node(docs, "target", 0, 0, 100, NodeFlags::IS_DIR);

		let _pkg_json = tree.add_node(root, "package.json", 256, 4096, 150, NodeFlags::default());

		assert_eq!(tree.name[rust_target.0 as usize], tree.name[non_rust_target.0 as usize]);

		tree.rollup_subtree_sizes();
		// Idempotency check: calling rollup twice produces identical numbers!
		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(1_000_000_000, ColdDataPolicy::default());

		assert_eq!(tree.logical_bytes[root.0 as usize], 210_768);
		assert_eq!(tree.allocated_bytes[root.0 as usize], 225_280);
		assert_eq!(tree.mtime_unix_secs[root.0 as usize], 500);
		assert_eq!(tree.category[rust_target.0 as usize], ReclaimCategory::RegenerableCache);
		assert_eq!(tree.evidence[rust_target.0 as usize], ClassificationEvidence::RustCargoTarget);
		assert_eq!(tree.category[non_rust_target.0 as usize], ReclaimCategory::RegularContent);
		assert_eq!(tree.evidence[nm_a.0 as usize], ClassificationEvidence::NodeModulesWithPackageJson);

		let mut basket = CleanupBasket::new();
		// Protected .git directory AND files inside .git are both rejected!
		assert!(
			basket
				.stage(
					&tree,
					StagedCandidate {
						node: git_dir,
						action: PlannedAction::MoveToTrash,
						reclaimable_bytes: 12_288,
						reason: "attempt on .git".to_owned(),
						proposed_by_mcp: true,
					},
				)
				.is_err()
		);
		assert!(
			basket
				.stage(
					&tree,
					StagedCandidate {
						node: pack,
						action: PlannedAction::MoveToTrash,
						reclaimable_bytes: 12_288,
						reason: "attempt inside .git".to_owned(),
						proposed_by_mcp: false,
					},
				)
				.is_err()
		);

		// External MCP proposals stay separated from user-adopted projections until explicitly adopted!
		basket
			.stage(
				&tree,
				StagedCandidate {
					node: nm_a,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: tree.allocated_bytes[nm_a.0 as usize],
					reason: "MCP suggested npm cache".to_owned(),
					proposed_by_mcp: true,
				},
			)
			.expect("MCP proposal stages into pending MCP tray");
		assert_eq!(basket.total_projected_reclaim_bytes(), 0);
		assert_eq!(basket.mcp_proposals().len(), 1);

		// User directly stages rust_target: counts immediately.
		basket
			.stage(
				&tree,
				StagedCandidate {
					node: rust_target,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: tree.allocated_bytes[rust_target.0 as usize],
					reason: "Regenerable Rust build artifacts".to_owned(),
					proposed_by_mcp: false,
				},
			)
			.expect("user stages rust target");
		assert_eq!(basket.total_projected_reclaim_bytes(), 151_552);

		// Adopting the MCP proposal moves it into adopted items while preserving `proposed_by_mcp = true` provenance!
		assert!(basket.adopt_mcp_proposal(nm_a));
		assert_eq!(basket.mcp_proposals().len(), 0);
		assert_eq!(basket.effective_reclaim_bytes(&tree), 151_552 + 53_248);
	}

	#[test]
	fn protects_cargo_registry_dot_target_project_local_and_bare_temp_saved() {
		let now = 1_800_000_000_i64;
		let old = now - 365 * 86_400;
		let mut tree = ArenaTree::with_capacity(48);
		tree.root_path = "C:/workspace".to_owned();
		let root = tree.add_node(NodeId::NONE, "workspace", 0, 0, now, NodeFlags::IS_DIR);

		// 1. `.cargo/registry` containing `CACHEDIR.TAG`, `cache/`, `index/`, and `src/`
		let dot_cargo = tree.add_node(root, ".cargo", 0, 0, old, NodeFlags::IS_DIR);
		let registry = tree.add_node(dot_cargo, "registry", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(registry, "CACHEDIR.TAG", 177, 4096, old, NodeFlags::default());
		let reg_cache = tree.add_node(registry, "cache", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(reg_cache, "serde.crate", 800_000_000, 800_000_000, old, NodeFlags::default());
		let reg_index = tree.add_node(registry, "index", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(reg_index, "idx.bin", 600_000_000, 600_000_000, old, NodeFlags::default());
		let reg_src = tree.add_node(registry, "src", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(reg_src, "lib.rs", 600_000_000, 600_000_000, old, NodeFlags::default());

		// 2. Project with both real `target/` and dot-prefixed `.target/` (SDK + activation + misleading build files)
		let proj = tree.add_node(root, "cad-app", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(proj, "Cargo.toml", 512, 4096, old, NodeFlags::default());
		let real_target = tree.add_node(proj, "target", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(real_target, "app.exe", 50_000_000, 50_000_000, old, NodeFlags::default());
		let dot_target = tree.add_node(proj, ".target", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(dot_target, "CACHEDIR.TAG", 177, 4096, old, NodeFlags::default());
		tree.add_node(dot_target, ".rustc_info.json", 512, 4096, old, NodeFlags::default());
		let sdk_blob = tree.add_node(dot_target, "oda_sdk.bin", 1_200_000_000, 1_200_000_000, old, NodeFlags::default());

		// 3. Project `.local/`, `.env.toml`, and `NOTES.md`
		let dot_local = tree.add_node(proj, ".local", 0, 0, old, NodeFlags::IS_DIR);
		let local_temp = tree.add_node(dot_local, "Temp", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(local_temp, "notes.bin", 600_000_000, 600_000_000, old, NodeFlags::default());
		let local_saved = tree.add_node(dot_local, "Saved", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(local_saved, "memo.md", 1024, 4096, old, NodeFlags::default());
		let local_target = tree.add_node(dot_local, "target", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(local_target, "CACHEDIR.TAG", 177, 4096, old, NodeFlags::default());
		tree.add_node(local_target, "real_data.bin", 600_000_000, 600_000_000, old, NodeFlags::default());
		let env_toml = tree.add_node(proj, ".env.toml", 256, 4096, old, NodeFlags::default());
		let notes_md = tree.add_node(proj, "NOTES.md", 4096, 4096, old, NodeFlags::default());

		// 4. Bare `docs/Saved` and `docs/Temp` must remain RegularContent; UE project `Intermediate/` is RegenerableCache
		let docs = tree.add_node(root, "docs", 0, 0, old, NodeFlags::IS_DIR);
		let bare_saved = tree.add_node(docs, "Saved", 0, 0, old, NodeFlags::IS_DIR);
		let bare_temp = tree.add_node(docs, "Temp", 0, 0, old, NodeFlags::IS_DIR);
		let ue = tree.add_node(root, "ue_game", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(ue, "Game.uproject", 256, 4096, old, NodeFlags::default());
		let ue_inter = tree.add_node(ue, "Intermediate", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(ue_inter, "shader.bin", 50_000_000, 50_000_000, old, NodeFlags::default());
		let ue_saved = tree.add_node(ue, "Saved", 0, 0, old, NodeFlags::IS_DIR);
		let ue_save_games = tree.add_node(ue_saved, "SaveGames", 0, 0, old, NodeFlags::IS_DIR);
		tree.add_node(ue_save_games, "slot1.sav", 4096, 4096, old, NodeFlags::default());

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now, ColdDataPolicy::default());

		for protected_node in [
			dot_cargo,
			registry,
			reg_cache,
			reg_index,
			reg_src,
			dot_target,
			sdk_blob,
			dot_local,
			local_temp,
			local_saved,
			local_target,
			env_toml,
			notes_md,
			bare_saved,
			bare_temp,
			ue_saved,
			ue_save_games,
		] {
			assert_eq!(
				tree.category[protected_node.0 as usize],
				ReclaimCategory::RegularContent,
				"node `{}` must stay RegularContent",
				tree.node_name(protected_node)
			);
		}
		assert_eq!(tree.evidence[reg_src.0 as usize], ClassificationEvidence::CargoRegistryExtractedSrc);
		assert_ne!(tree.evidence[registry.0 as usize], ClassificationEvidence::CachedirTagBuildOutput);
		assert_eq!(tree.evidence[dot_target.0 as usize], ClassificationEvidence::None);
		assert_eq!(tree.category[real_target.0 as usize], ReclaimCategory::RegenerableCache);
		assert_eq!(tree.evidence[real_target.0 as usize], ClassificationEvidence::RustCargoTarget);
		assert_eq!(tree.category[ue_inter.0 as usize], ReclaimCategory::RegenerableCache);
		assert_eq!(tree.evidence[ue_inter.0 as usize], ClassificationEvidence::UnrealEngineCache);
	}
}

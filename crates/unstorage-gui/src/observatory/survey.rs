//! Unified **U.N. Storage** v1.0 Disk Cleanup & Space Analyzer state machine.
//!
//! UI Design Engineering Architecture:
//! - **Single Clean 3-Step Flow**: `① おすすめ` › `② マップ・探索` › `③ バスケット`
//!   plus quiet right-aligned utilities (`対象切替`, `検索`, `記録`, `設定`).
//! - **Explicit App Phase** (`AppPhase`): `Launcher`, `Scanning`, `Ready`, `Executing`, `ExecutionReport`.
//! - **Single-Source Capability Matrix** (`capabilities::evaluate_node_capabilities`) shared across
//!   checkboxes, detail inspector buttons, right-click context menus, and keyboard shortcuts.
//! - **Zero-Modal Routine Work**: how far to clean a Rust `target/` and what `Downloads` holds unfold
//!   right below their row (`tidy.rs`); modals are reserved for irreversible/WSL-stop confirmations
//!   and live execution lockout.
#![allow(
	clippy::cast_precision_loss,
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	clippy::too_many_lines,
	clippy::many_single_char_names,
	clippy::wildcard_imports
)]

mod atlas;
mod breakdown;
pub(super) mod data;
mod desk;
mod disc;
mod draw;
mod filters;
mod finder;
mod growth;
mod library;
mod list;
#[cfg(windows)]
mod ntfs;
mod overlays;
mod places;
mod planner;
mod recovery;
mod relief;
#[cfg(test)]
mod tests;
mod tidy;
mod window;

use data::{Data, LauncherInventory, Meter};
use list::Listing;
use std::{
	collections::{HashMap, HashSet},
	fs::File,
	io::{BufWriter, Write as _},
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering::Relaxed},
	},
	time::{Instant, SystemTime, UNIX_EPOCH},
};
use un_artdesign_theme::{Preference, Scheme, Theme};
use unstorage_core::{
	ArenaTree, ClassificationEvidence, CleanupBasket, DiscoveryInsight, ExportFilter, FreeSpace, Horizon, InsightKind, NodeFlags as Flags,
	NodeId as Id, PlannedAction, ReclaimCategory, StagedCandidate, TrustTier, analyze_cargo_output, export_markdown_report, forecast,
	foreign_in_build, format_bytes as size, idle_temp_parts, is_fixed_place, split_virtual_guest_path, temp_inside,
};
use unstorage_scan::{
	CustodyEntry, CustodyStore, ExecutionMode, FileTableUse, ItemOutcome, PreflightOptions, ReleaseReport, ScanOptions, ScanProgress,
	SteamGameAdvice, compact_vhdx_file, discover_steam_games, empty_system_recycle_bin, execute_cleanup_plan_deferred_trim,
	expand_vhdx_node_in_tree, find_old_builds, measure_recycle_bin_bytes, parse_wsl_virtual_target, preflight_cleanup_basket,
	preflight_live_basket, query_volume_space, resolve_vhdx_host_path, resolve_wsl_distro_for_vhdx, scan_with_progress, trim_wsl_distro,
	validate_wsl_guest_delete_path,
};
use unuit::{Bounds, area};
use unuit_canvas::{Canvas, Fonts, Mode, Surface};
use unuit_ui::Field;
pub use window::run_with_args;
use winit::event_loop::EventLoopProxy;

use super::capabilities::{self, NodeCapabilities};
use super::i18n::{self, Msg};
use super::persistence::{
	AppSettings, ExecutedItemLog, ExecutionLogEntry, RunLog, app_data_dir, append_execution_log, load_execution_logs, load_settings,
	recover_interrupted_runs, save_settings, write_run_detail_log,
};
use super::records::{Record, RecordStore, same_root};
use super::space::{SpaceLog, volume_of};
use super::unpm;

pub(super) const APP_ICON_64_RGBA: &[u8] = include_bytes!("icon_64.rgba");

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum WorkspaceTab {
	#[default]
	Disk,
	Suggestions,
	Explorer,
	Basket,
	Custody,
	History,
	Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum AppPhase {
	#[default]
	Launcher,
	Scanning,
	Ready,
	Executing,
	ExecutionReport,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum ModalKind {
	#[default]
	None,
	Locations,
	ConfirmEmptyTrash,
	ConfirmCompactVhdx(Id),
	/// Permanent release of one held item, or of all of them (`None`).
	ConfirmRelease(Option<usize>),
	/// Permanent removal of what costs least to lose, when the drive is nearly full.
	ConfirmRelief,
	SpacePlan,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ContextMenuState {
	pub node: Id,
	pub x: f32,
	pub y: f32,
}

#[derive(Clone, Debug)]
pub(super) struct ExecutionReportData {
	pub ok_count: usize,
	pub failed_count: usize,
	pub freed_bytes: u64,
	pub trash_bytes: u64,
	pub held_bytes: u64,
	pub archive_bytes: u64,
	pub free_before: Option<u64>,
	pub free_after: Option<u64>,
	pub vhdx_before: Option<u64>,
	pub vhdx_after: Option<u64>,
	pub first_error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
	Places(places::Op),
	Purpose(u8),
	Files(library::Cmd),
	Back,
	Open(Id),
	Scan,
	Load,
	Save,
	Compare,
	Find,
	SetTheme(usize),
	SetVisualTier(u8),
	ClearPreviews,
	Lang,
	Unpm,
	Cancel,
	StopRefresh,
	HurryRefresh,
	ShowFresh,
	Up,
	Copy,
	Toggle(Id),
	Row(Id),
	Sort(usize),
	Track,
	List(Listing),
	ToggleSplit,
	Map,
	MapColor,
	MapDepth,
	RefreshSelection,
	#[cfg(windows)]
	RefreshNtfs,
	Commands,
	RunCommand(usize),
	Rules,
	ReviewRule(usize),
	RemoveRule(usize),
	Pin(Id),
	ResizeMap,
	CopyNames,
	CopyDetails,
	Invert,
	ExpandMap,
	Batch(bool),
	ClearSelection,
	Breakdown(Id, bool),
	GroupFiles(usize),
	SortGroups(usize),
	SearchHere(Id),
	SearchAll,
	Across,
	RecordHit(usize),
	RecordPage(bool),
	EditGoal,
	Space(planner::Command),
	ReviewRemaining,
	FilterPreset(&'static str),
	ListMenu(Id),
	Submit,
	Close,
	// 3-Step Flow + Quiet Utilities
	ShowLocations,
	ShowDisk,
	DiscPick(Id),
	DiscOpen(Id),
	DiscUp,
	DiscReview(Id),
	DiscGrowth(bool),
	CompareRecord(usize),
	ToggleKeepRecords,
	ToggleFastDriveScan,
	DiscList(Id),
	ShowInsights,
	ShowBasket,
	ShowCustody,
	RestoreHeld(usize),
	RestoreAs(usize),
	Postpone(usize, bool),
	RevealHeld(usize),
	AskRelease(Option<usize>),
	ConfirmRelease(Option<usize>),
	AskRelief,
	ConfirmRelief,
	ShowHistory,
	ShowSettings,
	CloseOverlay,
	CloseContextMenu,
	LaunchVolume(usize),
	LaunchQuick(usize),
	SelectInsight(usize),
	PickInsightScope(Id, usize),
	ToggleCheckInsight(usize),
	StageArchiveInsight(usize),
	AddAllSafeToBasket,
	ToggleCheck(Id),
	/// A folder with everything in it, though only parts of it can be tidied up.
	StageWhole(Id),
	DirectDeleteSingle(Id),
	StageArchive(Id),
	Protect(Id, Option<unstorage_core::protection::Rule>),
	RevealNodeOs(Id),
	EditArchiveDest,
	Unstage(Id),
	ClearBasket,
	SetDeleteMethod(bool),
	SetDeleteDefault(bool),
	ToggleAutoShrinkVhdx,
	ToggleExcludeDotDirs,
	ConfirmExecClean,
	DismissReport,
	SelectHistory(usize),
	OpenHistoryDetailLog(usize),
	AskEmptyRecycleBin,
	ConfirmEmptyRecycleBin,
	AskCompactVhdx(Id),
	ConfirmCompactVhdx(Id),
	OpenWindowsStorageSettings,
	CopyHiberfilOffCmd,
	CopyWslInspectCmd(Id),
	CopyVhdxCompactCmd(Id),
	JumpToNode(Id),
	OpenSteam,
	AdoptMcp(Id),
	DismissMcp(Id),
	ExportMarkdown,
	ExportScript,
}

enum Output {
	ArchiveView(Arc<ArenaTree>),
	VerifiedRecord(Arc<Data>, FileTableUse),
	Scheduled(places::Completion),
	Partial(Arc<Data>),
	#[cfg(windows)]
	Journal(Option<Arc<Data>>, Option<unstorage_scan::usn::Cursor>, String),
	Live(Arc<Meter>, String),
	Across(String, Vec<finder::Hit>),
	Plans(Box<planner::Options>),
	Photos(library::Photos),
	Media(library::Loaded),
	Files(Box<library::ResultView>),
	Zip(library::packed::Report),
	Routines(Vec<library::routines::Routine>),
	Workbench(library::bench::Board, String),
	QuickFiles(Arc<Data>, Box<library::Table>),
	ActivateWindow,
	Tree(Arc<Data>),
	/// A scan that ran beside the open view. Arrives outside any job.
	Refreshed(Arc<Meter>, Result<Arc<Data>, String>),
	/// What grew most, worked out beside the open view. Arrives outside any job.
	Cause(Arc<Meter>, Option<(Arc<Data>, Option<Cause>)>),
	/// Old versions below one `target/` of the given tree. Arrives outside any job.
	OldBuilds(Arc<Data>, Id, OldBuilds),
	ExpandedVhdx(Arc<Data>, Id),
	Compared(Arc<Data>),
	Rows(Vec<Id>, String, usize, bool, breakdown::Scope),
	Groups(breakdown::Summary),
	Sorted(Vec<Id>, usize, bool),
	Saved(String),
	Executed {
		ok: usize,
		untouched: usize,
		direct_freed_bytes: u64,
		trash_bytes: u64,
		held_bytes: u64,
		archive_bytes: u64,
		completed_nodes: Vec<Id>,
		failed_errors: Vec<(Id, String)>,
		free_before: Option<u64>,
		new_volume_free: Option<u64>,
		vhdx_before: Option<u64>,
		vhdx_after: Option<u64>,
		sample_paths: Vec<String>,
		cleared_paths: Vec<String>,
		predicted: u64,
		detail_log_path: Option<String>,
	},
	/// Items whose seven days were over at startup. Arrives outside any job.
	CustodyDue(ReleaseReport),
	HeldRestored(PathBuf),
	HeldReleased {
		report: ReleaseReport,
		/// Why entries were not touched at all, one reason each.
		refused: Vec<String>,
		free_before: Option<u64>,
		new_volume_free: Option<u64>,
	},
	RecycleBinEmptied {
		recycle_node: Option<Id>,
		remaining_bytes: u64,
		free_before: Option<u64>,
		new_volume_free: Option<u64>,
	},
	VhdxCompacted {
		target_node: Id,
		before_bytes: u64,
		after_bytes: u64,
		reclaimed_bytes: u64,
		free_before: Option<u64>,
		new_volume_free: Option<u64>,
	},
}

type Answer = Result<Output, String>;

struct Job {
	began: Instant,
	m: Arc<Meter>,
	label: String,
}

/// Versions no recent build uses, for each `build` folder of one `target/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct OldBuilds {
	/// Folder, bytes, and number of versions.
	folders: Vec<(Id, u64, usize)>,
}

impl OldBuilds {
	fn bytes(&self) -> u64 {
		self.folders.iter().map(|f| f.1).sum()
	}
}

/// The place that grew most since an earlier record.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cause {
	name: String,
	grown: u64,
	age_secs: i64,
	/// Index of that record.
	record: usize,
}

#[allow(clippy::struct_excessive_bools)]
pub(super) struct State {
	click: Option<(Id, Instant, f32, f32)>,
	disc: disc::Disc,
	tree_disc: disc::Disc,
	atlas: atlas::Atlas,
	desk: desk::Desk,
	places: places::Places,
	relief: relief::Relief,

	data: Option<Arc<Data>>,
	/// The open tree compared with an earlier record, for the list alone.
	since: Option<Arc<Data>>,
	files: library::Files,
	listing: Listing,
	split: bool,
	selection: list::Selection,
	expanded: HashSet<Id>,
	rows: Vec<Id>,
	/// Size of the largest row, which the bars are drawn against.
	widest: u64,
	/// What suggestions can tidy up, by the address of the tree it belongs to.
	tidy_nodes: (usize, Vec<Id>),
	/// Bring the selected row into view with the next frame.
	reveal: bool,
	selected: Option<Id>,
	sort: usize,
	desc: bool,
	query: String,
	search_scope: breakdown::Scope,
	finder: finder::Finder,
	find_scope: breakdown::Scope,
	summary: breakdown::Summary,
	free_goal: Option<u64>,
	planner: planner::Review,
	report_goal: Option<(u64, u64)>,
	archive_free: Option<u64>,
	offset: usize,
	page: usize,
	theme: usize,
	os_light: bool,
	editing: Option<Action>,
	input: Field,
	/// Where the edited text goes on, so that the IME can open its candidates there.
	ime_spot: Option<Bounds>,
	notice: String,
	job: Option<Job>,
	/// Scan running beside the open view, which stays usable.
	refresh: Option<Job>,
	/// Approved fast scan of the same drive. Takes the place of `refresh` once it starts reading.
	hurry: Option<Job>,
	/// Its result, waiting until nothing in progress would be interrupted.
	fresh: Option<(Arc<Data>, f32)>,
	/// Scan again as soon as the record being loaded is shown.
	refresh_next: Option<FileTableUse>,
	hits: Vec<(Bounds, Action)>,
	hover: Option<Action>,
	press: Option<Action>,
	track: Option<(Bounds, f32)>,
	drag: Option<f32>,
	last_scan: Option<PathBuf>,

	// v1.0 Unified Phase, Workspace Tabs, Modals, Context Menu & Persistent History
	phase: AppPhase,
	active_tab: WorkspaceTab,
	modal: ModalKind,
	context_menu: Option<ContextMenuState>,
	insights_offset: usize,
	selected_insight: Option<usize>,
	insight_scope_choice: HashMap<Id, usize>,
	basket_offset: usize,
	history_offset: usize,
	selected_history: Option<usize>,
	history_logs: Vec<ExecutionLogEntry>,
	local_usage: Option<u64>,
	last_report: Option<ExecutionReportData>,
	prefer_direct_delete: bool,
	/// Another choice than the default, for the list in the Basket only.
	list_direct_delete: Option<bool>,
	/// Shown after the next result arrives, which would otherwise replace it.
	next_notice: Option<Msg>,
	/// The window closes as soon as the running change to the disk is over.
	closing: bool,
	custody: Vec<CustodyEntry>,
	custody_offset: usize,
	auto_compact_vhdx: bool,
	exclude_dot_dirs: bool,
	keep_records: bool,
	fast_drive_scan: bool,
	/// Earlier records of the open scan root, newest first.
	records: Vec<Record>,
	launcher: Option<LauncherInventory>,
	launcher_scroll: usize,
	purpose: Option<u8>,
	steam_games: Option<Vec<SteamGameAdvice>>,
	basket: CleanupBasket,
	basket_exact: HashMap<Id, PlannedAction>,
	basket_branch_bytes: HashMap<Id, u64>,
	staged_total_bytes: u64,
	estimate: recovery::Estimate,
	cleaned_nodes: HashSet<Id>,
	live_recycle_bytes: Option<u64>,
	live_free_bytes_override: Option<u64>,
	live_vol_total_override: Option<u64>,
	/// Set once the user's own data is loaded.
	space_log: Option<SpaceLog>,
	horizon: Option<Horizon>,
	cause: Option<Cause>,
	/// The search for `cause` in the open tree, running or done.
	cause_search: Option<Arc<Meter>>,
	/// By `target/`; `None` while the search is running.
	old_builds: HashMap<Id, Option<OldBuilds>>,
	cached_plan: Option<unstorage_core::plan::ValidatedCleanupPlan>,
	last_exec_errors: HashMap<Id, String>,
	archive_dest: Option<PathBuf>,
	pending_proposals_path: Option<PathBuf>,
	win_geometry: (Option<f32>, Option<f32>, Option<i32>, Option<i32>),
	has_unpm: bool,

	// Expressive richness tier (1 = Simple, 2 = Middle, 3 = Rich) and cached atmosphere buffer
	visual_tier: u8,
	cache_atmosphere: bool,
	tier_previews: disc::Previews,
	atmo_cache: Vec<u32>,
	atmo_key: (usize, usize, Theme, u8, u32),
}

impl Default for State {
	fn default() -> Self {
		Self {
			click: None,

			data: None,
			since: None,
			files: library::Files::default(),
			listing: Listing::default(),
			split: true,
			selection: list::Selection::default(),
			expanded: HashSet::new(),
			rows: vec![],
			widest: 1,
			tidy_nodes: (0, vec![]),
			reveal: false,
			selected: None,
			sort: 1,
			desc: true,
			query: String::new(),
			search_scope: breakdown::Scope::default(),
			finder: finder::Finder::default(),
			find_scope: breakdown::Scope::default(),
			summary: breakdown::Summary::default(),
			free_goal: None,
			planner: planner::Review::default(),
			report_goal: None,
			archive_free: None,
			offset: 0,
			page: 1,
			theme: 3,
			os_light: false,
			editing: None,
			input: Field::default(),
			ime_spot: None,
			notice: i18n::diagnostic_note().unwrap_or_default(),
			job: None,
			refresh: None,
			hurry: None,
			fresh: None,
			refresh_next: None,
			hits: vec![],
			hover: None,
			press: None,
			track: None,
			drag: None,
			last_scan: None,

			phase: AppPhase::Launcher,
			disc: disc::Disc::default(),
			tree_disc: disc::Disc::default(),
			atlas: atlas::Atlas::default(),
			desk: desk::Desk::default(),
			places: places::Places::default(),
			relief: relief::Relief::default(),
			active_tab: WorkspaceTab::Disk,
			modal: ModalKind::None,
			context_menu: None,
			insights_offset: 0,
			selected_insight: None,
			insight_scope_choice: HashMap::new(),
			basket_offset: 0,
			history_offset: 0,
			selected_history: None,
			history_logs: Vec::new(),
			local_usage: None,
			last_report: None,
			prefer_direct_delete: false,
			list_direct_delete: None,
			next_notice: None,
			closing: false,
			custody: Vec::new(),
			custody_offset: 0,
			auto_compact_vhdx: false,
			exclude_dot_dirs: true,
			keep_records: true,
			fast_drive_scan: true,
			records: Vec::new(),
			launcher: None,
			launcher_scroll: 0,
			purpose: None,
			steam_games: None,
			basket: CleanupBasket::new(),
			basket_exact: HashMap::new(),
			basket_branch_bytes: HashMap::new(),
			staged_total_bytes: 0,
			estimate: recovery::Estimate::default(),
			cleaned_nodes: HashSet::new(),
			live_recycle_bytes: None,
			live_free_bytes_override: None,
			live_vol_total_override: None,
			space_log: None,
			horizon: None,
			cause: None,
			cause_search: None,
			old_builds: HashMap::new(),
			cached_plan: None,
			last_exec_errors: HashMap::new(),
			archive_dest: None,
			pending_proposals_path: None,
			win_geometry: (None, None, None, None),
			has_unpm: unpm::has_bundled_manager(),

			visual_tier: 3,
			cache_atmosphere: true,
			tier_previews: disc::Previews::default(),
			atmo_cache: Vec::new(),
			atmo_key: (0, 0, Theme::AnnularEclipse, 0, 0),
		}
	}
}

/// What became of the items of one run, amounts first. Every amount is named, because only removed bytes are free space.
struct RunAmounts {
	freed: u64,
	held: u64,
	archived: u64,
	/// Only items inside WSL2 go to a Trash, that of their distribution.
	wsl_trash: u64,
}

impl RunAmounts {
	fn parts(&self) -> Vec<String> {
		[
			(Msg::ReportFreedFmt, self.freed),
			(Msg::ReportHeldFmt, self.held),
			(Msg::ReportArchivedFmt, self.archived),
			(Msg::ReportWslTrashFmt, self.wsl_trash),
		]
		.into_iter()
		.filter(|(_, bytes)| *bytes > 0)
		.map(|(msg, bytes)| i18n::fmt(msg, &[("size", &size(bytes))]))
		.collect()
	}

	/// The one amount for a narrow row. Only free space gets a plus.
	fn short(&self) -> String {
		if self.freed > 0 {
			format!("+{}", size(self.freed))
		} else if self.held > 0 {
			i18n::fmt(Msg::HistHeldFmt, &[("size", &size(self.held))])
		} else if self.archived.max(self.wsl_trash) > 0 {
			format!("→ {}", size(self.archived.max(self.wsl_trash)))
		} else {
			size(0)
		}
	}

	fn headline(&self, ok: usize, kept: usize) -> String {
		let mut parts = self.parts();
		if ok == 0 && parts.is_empty() {
			return i18n::fmt(Msg::ReportFailedFmt, &[("fail", &kept.to_string())]);
		}
		let start = if ok > 0 {
			i18n::fmt(Msg::ReportDoneFmt, &[("ok", &ok.to_string())])
		} else {
			i18n::msg(Msg::ReportPartlyDone).to_owned()
		};
		parts.insert(0, start);
		if kept > 0 {
			parts.push(i18n::fmt(Msg::ReportKeptFmt, &[("fail", &kept.to_string())]));
		}
		parts.join("  ·  ")
	}
}

/// What releasing held items did, with the reason for what it did not touch.
fn release_notice(report: &ReleaseReport, refused: &[String]) -> String {
	let mut told = Vec::new();
	if report.freed_bytes > 0 || report.in_use_count > 0 || refused.is_empty() {
		let msg = if report.in_use_count == 0 {
			Msg::NoticeHeldReleasedFmt
		} else {
			Msg::NoticeHeldPartFmt
		};
		told.push(i18n::fmt(
			msg,
			&[("size", &size(report.freed_bytes)), ("left", &report.in_use_count.to_string())],
		));
	}
	if let Some(why) = refused.first() {
		told.push(i18n::fmt(
			Msg::NoticeHeldRefusedFmt,
			&[("n", &refused.len().to_string()), ("why", why)],
		));
	}
	told.join(" ")
}

impl From<&ExecutionReportData> for RunAmounts {
	fn from(r: &ExecutionReportData) -> Self {
		Self {
			freed: r.freed_bytes,
			held: r.held_bytes,
			archived: r.archive_bytes,
			wsl_trash: r.trash_bytes,
		}
	}
}

impl From<&ExecutionLogEntry> for RunAmounts {
	fn from(r: &ExecutionLogEntry) -> Self {
		Self {
			freed: r.freed_bytes,
			held: r.held_bytes,
			archived: r.archive_bytes,
			wsl_trash: r.trash_bytes,
		}
	}
}

/// Entries that stayed although their item was cleaned up.
const fn left_behind(outcome: &ItemOutcome) -> usize {
	match outcome {
		ItemOutcome::DeletedDirectly {
			locked_skipped_count,
			kept_count,
			..
		}
		| ItemOutcome::HeldInCustody {
			locked_skipped_count,
			kept_count,
			..
		} => *locked_skipped_count + *kept_count,
		ItemOutcome::MovedToTrash { kept_count, .. } => *kept_count,
		ItemOutcome::MovedToArchive { left_count, .. } => *left_count,
		_ => 0,
	}
}

impl State {
	fn ensure_launcher(&mut self) -> &LauncherInventory {
		self.launcher.get_or_insert_with(data::discover_launcher_inventory)
	}

	pub(super) fn ensure_steam_games(&mut self) -> &[SteamGameAdvice] {
		let now = current_unix_secs();
		self.steam_games.get_or_insert_with(|| discover_steam_games(now, 180))
	}

	pub(super) fn effective_free_bytes(&self, d: &Data) -> u64 {
		self.live_free_bytes_override.unwrap_or(d.t.volume_free_bytes)
	}

	pub(super) fn effective_volume_info(&self, d: &Data) -> (u64, u64) {
		let total = self.live_vol_total_override.unwrap_or(d.t.volume_total_bytes);
		let free = self.live_free_bytes_override.unwrap_or(d.t.volume_free_bytes);
		(total, free)
	}

	pub(super) fn effective_target_label(d: &Data) -> String {
		let raw = &d.t.root_path;
		if raw.is_empty() {
			return i18n::msg(Msg::HdrLocations).to_owned();
		}
		if raw.to_ascii_lowercase().contains(".vhdx") {
			return format!("{} ▼", unstorage_core::friendly_display_path(raw));
		}
		if raw.len() <= 14 {
			return format!("{raw} ▼");
		}
		let tail = raw.rsplit(['\\', '/']).find(|s| !s.is_empty()).unwrap_or(raw);
		format!("{tail} ▼")
	}

	pub(super) fn live_recycle_bytes(&self) -> Option<u64> {
		self.live_recycle_bytes
	}

	pub(super) fn basket_branch_bytes_for(&self, id: Id) -> u64 {
		self.basket_branch_bytes.get(&id).copied().unwrap_or(0)
	}

	pub(super) fn capabilities(&self, d: &Data, id: Id) -> NodeCapabilities {
		capabilities::evaluate_node_capabilities(self, d, id)
	}

	/// Settings store stable numeric IDs independently of the theme enum's declaration order.
	pub(super) fn effective_theme(&self) -> Theme {
		let preference = match self.theme {
			0 => Preference::Explicit(Theme::AnnularEclipse),
			1 => Preference::Explicit(Theme::LunarEclipse),
			2 => Preference::Explicit(Theme::MidnightSun),
			_ => Preference::System,
		};
		let scheme = if self.os_light { Scheme::Light } else { Scheme::Dark };
		preference.resolve_daily(Some(scheme), None)
	}

	pub(super) fn apply_loaded_settings(&mut self, settings: AppSettings) {
		self.theme = settings.theme.min(3);
		self.visual_tier = settings.visual_tier.clamp(1, 3);
		self.archive_dest = settings.archive_dest;
		self.auto_compact_vhdx = settings.auto_compact_vhdx;
		self.prefer_direct_delete = settings.prefer_direct_delete;
		self.exclude_dot_dirs = settings.exclude_dot_dirs;
		self.keep_records = settings.keep_records;
		self.fast_drive_scan = settings.fast_drive_scan;
		self.split = settings.layout.0;
		self.atlas.map = settings.layout.1;
		self.atlas.color = settings.layout.2.min(4);
		self.atlas.width = f32::from(settings.layout.3);
		self.win_geometry = (settings.win_width, settings.win_height, settings.win_x, settings.win_y);
	}

	pub(super) fn current_settings(&self) -> AppSettings {
		AppSettings {
			theme: self.theme.min(3),
			visual_tier: self.visual_tier.clamp(1, 3),
			archive_dest: self.archive_dest.clone(),
			auto_compact_vhdx: self.auto_compact_vhdx,
			prefer_direct_delete: self.prefer_direct_delete,
			exclude_dot_dirs: self.exclude_dot_dirs,
			keep_records: self.keep_records,
			fast_drive_scan: self.fast_drive_scan,
			layout: (self.split, self.atlas.map, self.atlas.color, self.atlas.width as u16),
			win_width: self.win_geometry.0,
			win_height: self.win_geometry.1,
			win_x: self.win_geometry.2,
			win_y: self.win_geometry.3,
		}
	}

	/// How the current list is carried out: its own choice, or the default from the settings.
	pub(super) fn deletes_directly(&self) -> bool {
		self.list_direct_delete.unwrap_or(self.prefer_direct_delete)
	}

	/// Stops after the item at hand. Returns whether there is something to wait for before the window may close.
	pub(super) fn close_when_done(&mut self) -> bool {
		if !self.is_busy_executing() {
			return false;
		}
		if let Some(job) = &self.job {
			job.m.scan.cancelled.store(true, Relaxed);
		}
		self.closing = true;
		true
	}

	pub(super) fn may_close(&self) -> bool {
		self.closing && !self.is_busy_executing()
	}

	pub(super) fn show_next_notice(&mut self) {
		if let Some(text) = self.next_notice.take() {
			self.notice = i18n::msg(text).into();
		}
	}

	pub(super) fn persist_settings(&self) {
		save_settings(&self.current_settings());
	}

	pub(super) fn load_persistent_state(&mut self) {
		self.apply_loaded_settings(load_settings());
		self.refresh_custody();
		if app_data_dir().is_some_and(|dir| recover_interrupted_runs(&dir, i18n::msg(Msg::RunInterrupted)) > 0) {
			self.next_notice = Some(Msg::NoticeInterruptedRun);
		}
		self.history_logs = load_execution_logs(200);
		if !self.history_logs.is_empty() {
			self.selected_history = Some(0);
		}
		self.space_log = SpaceLog::for_user();
	}

	pub(super) fn refresh_custody(&mut self) {
		self.set_custody(CustodyStore::for_user().map_or_else(Vec::new, |store| store.entries()));
	}

	fn set_custody(&mut self, entries: Vec<CustodyEntry>) {
		// Row actions refer to indices in the last frame. Expiry can shift them before pointer-up.
		if self.custody != entries {
			if self.active_tab == WorkspaceTab::Custody {
				self.press = None;
				self.hover = None;
				self.hits.clear();
			}
			if matches!(self.modal, ModalKind::ConfirmRelease(_)) {
				self.modal = ModalKind::None;
			}
			if matches!(self.editing, Some(Action::RestoreAs(_))) {
				self.editing = None;
				self.input.blur();
			}
			self.custody = entries;
		}
	}

	pub(super) fn custody_total_bytes(&self) -> u64 {
		self.custody.iter().fold(0, |sum, e| sum.saturating_add(e.bytes))
	}

	fn restore_held(&mut self, index: usize, destination: Option<PathBuf>, bus: &EventLoopProxy<Answer>) {
		let Some(entry) = self.custody.get(index).cloned() else {
			return;
		};
		let destination = destination.unwrap_or(entry.original.clone());
		let label = destination.display().to_string();
		self.start_exec(bus, label, move |m| {
			m.phase(8, 1);
			CustodyStore::for_user()
				.ok_or("no custody folder")?
				.restore_to(&entry, &destination)?;
			m.done.store(1, Relaxed);
			Ok(Output::HeldRestored(destination))
		});
	}

	fn release_held(&mut self, index: Option<usize>, bus: &EventLoopProxy<Answer>) {
		let entries: Vec<_> = match index {
			Some(i) => self.custody.get(i).cloned().into_iter().collect(),
			None => self.custody.iter().filter(|e| !e.kept).cloned().collect(),
		};
		let Some(probe) = entries.first().map(|e| e.folder().to_path_buf()) else {
			return;
		};
		let label = i18n::msg(Msg::CustodyReleasing).to_owned();
		self.start_exec(bus, label, move |m| {
			m.phase(8, entries.len());
			let store = CustodyStore::for_user().ok_or("no custody folder")?;
			let free_before = query_volume_space(&probe).map(|(_, free)| free);
			let mut report = ReleaseReport::default();
			let mut refused = Vec::new();
			for (i, entry) in entries.iter().enumerate() {
				if m.scan.cancelled.load(Relaxed) {
					break;
				}
				// One refused entry must not hide what was already deleted.
				match store.release(entry) {
					Ok(one) => {
						report.freed_bytes = report.freed_bytes.saturating_add(one.freed_bytes);
						report.in_use_count += one.in_use_count;
						report.released.extend(one.released);
					}
					Err(why) => refused.push(why),
				}
				m.done.store(i + 1, Relaxed);
			}
			Ok(Output::HeldReleased {
				report,
				refused,
				free_before,
				new_volume_free: query_volume_space(&probe).map(|(_, free)| free),
			})
		});
	}

	/// Appends a release to the history so that every permanent deletion can be traced.
	fn log_release(&mut self, report: &ReleaseReport, refused: &[String], free_before: Option<u64>, free_after: Option<u64>) {
		let items: Vec<ExecutedItemLog> = report
			.released
			.iter()
			.map(|p| ExecutedItemLog {
				status: "ok".to_owned(),
				action: "release_custody".to_owned(),
				path: p.to_string_lossy().into_owned(),
				bytes: 0,
				error: None,
			})
			.collect();
		let ts = current_unix_secs();
		let detail_log_path = write_run_detail_log(ts, &items);
		self.record_execution_log(ExecutionLogEntry {
			timestamp_unix: ts,
			root_path: i18n::msg(Msg::HdrCustody).to_owned(),
			ok_count: report.released.len(),
			failed_count: report.in_use_count + refused.len(),
			freed_bytes: report.freed_bytes,
			first_error: refused.first().cloned(),
			free_before,
			free_after,
			sample_paths: items.iter().take(12).map(|i| i.path.clone()).collect(),
			detail_log_path,
			..ExecutionLogEntry::default()
		});
	}

	pub(super) fn is_busy_executing(&self) -> bool {
		self.phase == AppPhase::Executing || self.job.as_ref().is_some_and(|j| j.m.phase.load(Relaxed) == 8)
	}

	pub(super) fn recycle_bin_node(d: &Data) -> Option<(Id, u64)> {
		for ins in &d.insights {
			if ins.kind == InsightKind::SystemRecycleBin
				&& let Some(nid) = ins.node
			{
				return Some((nid, ins.allocated_bytes));
			}
		}
		for child in d.t.children_of(Id(0)) {
			if d.t.node_name(child).eq_ignore_ascii_case("$Recycle.Bin") {
				return Some((child, d.t.allocated_bytes[child.0 as usize]));
			}
		}
		None
	}

	pub(super) fn probe_host_volume(root_path: &str) -> Option<(u64, u64)> {
		let probe = resolve_vhdx_host_path(root_path, root_path).unwrap_or_else(|| PathBuf::from(root_path));
		query_volume_space(&probe)
	}

	fn set_input_text(&mut self, text: &str) {
		self.input.clear();
		if !text.is_empty() {
			let _ = self.input.insert(text);
			let _ = self.input.key(unuit_ui::Key::SelectAll, false);
		}
	}

	/// Findings and reasons are worded when they are made, so they are made anew once another language is chosen.
	fn say_again(&mut self) {
		self.notice.clear();
		let Some(old) = self.data.clone() else {
			return;
		};
		let new = old.with_recomputed_insights(self.exclude_dot_dirs);
		self.basket.reword(|item| {
			let finding = |i: &DiscoveryInsight| i.factual_title == item.reason;
			new.insights
				.get(old.insights.iter().position(finding)?)
				.map(|i| i.factual_title.clone())
		});
		self.data = Some(new);
		self.refresh_basket_visuals();
	}

	fn refresh_basket_visuals(&mut self) {
		self.cached_plan = None;
		self.basket_exact.clear();
		self.basket_branch_bytes.clear();
		self.staged_total_bytes = 0;
		self.estimate = recovery::Estimate::default();

		let Some(d) = &self.data else {
			return;
		};
		for cand in self.basket.outermost(&d.t) {
			if self.cleaned_nodes.contains(&cand.node) {
				continue;
			}
			self.basket_exact.insert(cand.node, cand.action.clone());
			if !self.last_exec_errors.contains_key(&cand.node) {
				self.estimate
					.add(&cand.action, cand.reclaimable_bytes, d.t.is_virtual_guest_node(cand.node));
			}
			self.staged_total_bytes = self.staged_total_bytes.saturating_add(cand.reclaimable_bytes);

			let mut p = d.t.parent.get(cand.node.0 as usize).copied().unwrap_or(Id::NONE);
			while p.is_some() {
				let entry = self.basket_branch_bytes.entry(p).or_insert(0);
				*entry = entry.saturating_add(cand.reclaimable_bytes);
				p = d.t.parent.get(p.0 as usize).copied().unwrap_or(Id::NONE);
			}
		}
		self.remember_copies();
	}

	pub(super) fn staged_action_for(&self, mut id: Id) -> Option<&PlannedAction> {
		if self.basket_exact.is_empty() {
			return None;
		}
		let d = self.data.as_ref()?;
		while id.is_some() {
			if let Some(act) = self.basket_exact.get(&id) {
				return Some(act);
			}
			id = d.t.parent.get(id.0 as usize).copied().unwrap_or(Id::NONE);
		}
		None
	}

	pub(super) fn is_node_staged(&self, id: Id) -> bool {
		self.staged_action_for(id).is_some()
	}

	/// Returns `true` if `id` or all staged sub-nodes of a surgical `target/` are currently checked.
	pub(super) fn is_target_or_branch_checked(&self, id: Id) -> bool {
		self.is_node_staged(id) || self.basket_branch_bytes.get(&id).copied().unwrap_or(0) > 0
	}

	/// Whether everything a cleanup can take from `id` is gone already.
	pub(super) fn is_used_up(&self, d: &Data, id: Id) -> bool {
		self.is_node_cleaned(id)
			|| !self.cleaned_nodes.is_empty()
				&& idle_temp_parts(&d.t, id).is_some_and(|parts| !parts.is_empty() && parts.iter().all(|&n| self.is_node_cleaned(n)))
	}

	pub(super) fn is_node_cleaned(&self, mut id: Id) -> bool {
		if self.cleaned_nodes.is_empty() {
			return false;
		}
		let Some(d) = &self.data else {
			return false;
		};
		while id.is_some() {
			if self.cleaned_nodes.contains(&id) {
				return true;
			}
			id = d.t.parent.get(id.0 as usize).copied().unwrap_or(Id::NONE);
		}
		false
	}

	pub(super) fn is_rust_surgical(d: &Data, id: Id) -> bool {
		let idx = id.0 as usize;
		d.dir(id)
			&& !Self::is_protected_ui_container(d, id)
			&& matches!(
				d.t.evidence[idx],
				ClassificationEvidence::RustCargoTarget | ClassificationEvidence::CachedirTagBuildOutput
			)
	}

	/// Bytes of old versions below `target`, once they are known.
	pub(super) fn old_build_bytes(&self, target: Id) -> Option<u64> {
		self.old_builds.get(&target)?.as_ref().map(OldBuilds::bytes)
	}

	pub(super) fn is_vhdx_slack_node(d: &Data, id: Id) -> bool {
		let idx = id.0 as usize;
		d.t.node_name(id) == "[vhdx-unreclaimed-slack]"
			|| (d.t.category[idx] == ReclaimCategory::VirtualDiskSlack && !d.is_unexpanded_vhdx(id) && !d.dir(id))
	}

	pub(super) fn is_recycle_bin_node(d: &Data, id: Id) -> bool {
		let idx = id.0 as usize;
		d.t.parent.get(idx).copied() == Some(Id(0)) && d.t.node_name(id).eq_ignore_ascii_case("$Recycle.Bin")
	}

	pub(super) fn is_protected_ui_container(d: &Data, id: Id) -> bool {
		let idx = id.0 as usize;
		if id == Id(0)
			|| d.hidden[idx]
			|| d.t.flags[idx].contains(Flags::ACCESS_DENIED)
			|| d.t.flags[idx].covers_managed_data()
			|| d.t.flags[idx].contains(Flags::IS_MANAGED_APP_BOUNDARY)
			|| d.t.is_protected_or_inside_protected(id)
		{
			return true;
		}
		if !Self::is_vhdx_slack_node(d, id) && d.t.is_virtual_guest_node(id) {
			let raw = d.path(id);
			let Some((_, guest_path)) = parse_wsl_virtual_target(&raw, &d.t.root_path) else {
				return true;
			};
			return validate_wsl_guest_delete_path(&guest_path).is_err();
		}
		let name_low = d.t.node_name(id).to_ascii_lowercase();
		if matches!(name_low.as_str(), "[rootfs]" | "[ext4-fs-metadata]") {
			return true;
		}
		// Judged by the real path: a scan that began at `Users` or deeper must not lose the protection.
		is_fixed_place(&d.path(id))
	}

	pub(super) fn can_check_node(&self, d: &Data, id: Id) -> bool {
		self.capabilities(d, id).can_stage_delete
	}

	/// Returns the specific target nodes represented by an insight (`ins.target_nodes` for multi-file bundles like `Downloads*`,
	/// or `ins.node` for single-folder insights) — NEVER stages the outer `Downloads` folder by mistake!
	pub(super) fn insight_effective_targets<'a>(d: &'a Data, ins: &'a DiscoveryInsight) -> Vec<Id> {
		let is_bundle = ins.target_nodes.len() > 1
			|| (ins.target_nodes.len() == 1 && Some(ins.target_nodes[0]) != ins.node)
			|| matches!(
				ins.kind,
				InsightKind::DownloadsInstallers
					| InsightKind::DownloadsExtractedArchive
					| InsightKind::DownloadsLargeFiles
					| InsightKind::DownloadsDocumentBundle
			);
		if is_bundle && !ins.target_nodes.is_empty() {
			ins.target_nodes.clone()
		} else if let Some(nid) = ins.node {
			vec![nid]
		} else {
			let _ = d;
			Vec::new()
		}
	}

	/// Returns expandable child nodes for inline `▼ ここで中身を見る` inspection inside Step 1!
	pub(super) fn insight_inline_children(d: &Data, ins: &DiscoveryInsight) -> Vec<Id> {
		let is_bundle = ins.target_nodes.len() > 1
			|| (ins.target_nodes.len() == 1 && Some(ins.target_nodes[0]) != ins.node)
			|| matches!(
				ins.kind,
				InsightKind::DownloadsInstallers
					| InsightKind::DownloadsExtractedArchive
					| InsightKind::DownloadsLargeFiles
					| InsightKind::DownloadsDocumentBundle
			);
		let mut list: Vec<Id> = if is_bundle && !ins.target_nodes.is_empty() {
			ins.target_nodes
				.iter()
				.copied()
				.filter(|&n| d.t.allocated_bytes.get(n.0 as usize).copied().unwrap_or(0) > 0)
				.collect()
		} else if let Some(nid) = ins.node
			&& d.dir(nid)
			&& !Self::is_recycle_bin_node(d, nid)
			&& ins.tier != TrustTier::ExternalToolHandoff
		{
			d.t.children_of(nid)
				.filter(|&c| !d.hidden[c.0 as usize] && d.t.allocated_bytes[c.0 as usize] > 0)
				.collect()
		} else {
			Vec::new()
		};
		let size = |n: Id| d.t.allocated_bytes[n.0 as usize];
		if let Some(parts) = ins.node.and_then(|n| idle_temp_parts(&d.t, n)) {
			// What can go comes first, however large the rest is.
			let mut idle: HashMap<Id, u64> = HashMap::new();
			for part in parts {
				let mut at = part;
				while Some(d.t.parent[at.0 as usize]) != ins.node && d.t.parent[at.0 as usize].is_some() {
					at = d.t.parent[at.0 as usize];
				}
				*idle.entry(at).or_default() += size(part);
			}
			list.sort_by_key(|&n| std::cmp::Reverse((idle.get(&n).copied().unwrap_or(0), size(n))));
		} else {
			list.sort_by_key(|&n| std::cmp::Reverse(size(n)));
		}
		list.truncate(64);
		list
	}

	fn describe_node_reason(d: &Data, id: Id) -> String {
		if let Some(ins) = d.insights.iter().find(|ins| ins.node == Some(id)) {
			return ins.factual_title.clone();
		}
		let ev = d.t.evidence[id.0 as usize];
		if ev != ClassificationEvidence::None {
			return draw::evidence_text(ev).to_owned();
		}
		d.name(id).to_owned()
	}

	fn unstage_overlapping(&mut self, d: &Data, target: Id) {
		let to_remove: Vec<Id> = self
			.basket
			.items()
			.iter()
			.filter(|c| d.t.is_ancestor(target, c.node, true) || d.t.is_ancestor(c.node, target, false))
			.map(|c| c.node)
			.collect();
		for n in to_remove {
			self.basket.unstage(n);
		}
		self.refresh_basket_visuals();
	}

	/// What `id` as a folder of other things offers: its parts that can go, not the folder itself.
	pub(super) fn has_parts_to_tidy(&self, d: &Data, id: Id) -> bool {
		d.dir(id)
			&& !Self::is_rust_surgical(d, id)
			&& (!foreign_in_build(&d.t, id).is_empty()
				|| self.suggestions_for(d, id).iter().any(|&i| {
					let inside = d.insights[i].node;
					inside.is_some_and(|n| d.t.is_ancestor(id, n, false)) && self.insight_can_be_checked(d, &d.insights[i])
				}))
	}

	fn stage_whole(&mut self, d: &Data, id: Id) {
		self.notice = match self.stage_single_for_delete(d, id) {
			Ok(_) => i18n::fmt(Msg::NoticeCheckedFmt, &[("size", &size(self.staged_total_bytes))]),
			Err(e) => e,
		};
	}

	/// Puts the parts of `id` that can go into the Basket. Everything else in it stays.
	fn stage_parts(&mut self, d: &Data, id: Id) {
		if foreign_in_build(&d.t, id).is_empty() {
			let (added, left) = self.stage_remakes(d, Some(id));
			self.tell_what_was_added(added, left);
			return;
		}
		let mut added = 0_u64;
		for node in disc::tidy_nodes(d).into_iter().filter(|&n| d.t.is_ancestor(id, n, false)) {
			added = added.saturating_add(self.stage_single_for_delete(d, node).unwrap_or(0));
		}
		self.tell_what_was_added(added, 0);
	}

	fn stage_single_for_delete(&mut self, d: &Data, id: Id) -> Result<u64, String> {
		self.check_copy(id)?;
		if Self::is_vhdx_slack_node(d, id) {
			let idx = id.0 as usize;
			let bytes = d.t.allocated_bytes[idx];
			let reason = i18n::msg(Msg::StateVhdxSlack).to_owned();
			self.unstage_overlapping(d, id);
			self.basket
				.stage(
					&d.t,
					StagedCandidate {
						node: id,
						action: PlannedAction::CompactVhdxSlack,
						reclaimable_bytes: bytes,
						reason,
						proposed_by_mcp: false,
					},
				)
				.map_err(str::to_owned)?;
			self.refresh_basket_visuals();
			return Ok(bytes);
		}
		if Self::is_rust_surgical(d, id) {
			let scope = self.rust_scope(&tidy::trim_plan(d, id));
			return self.stage_rust(d, id, scope);
		}

		let bytes = d.removable(id);
		let reason = Self::describe_node_reason(d, id);
		self.unstage_overlapping(d, id);
		self.basket
			.stage(
				&d.t,
				StagedCandidate {
					node: id,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: bytes,
					reason,
					proposed_by_mcp: false,
				},
			)
			.map_err(|e| {
				let in_use = d.removable(id) == 0 || temp_inside(&d.path(id)).is_some();
				if in_use { i18n::msg(Msg::TempInUse) } else { e }.to_owned()
			})?;
		self.refresh_basket_visuals();
		Ok(bytes)
	}

	pub(super) fn ensure_validated_plan(&mut self) -> Option<unstorage_core::plan::ValidatedCleanupPlan> {
		let d = self.data.as_ref()?;
		if self.cached_plan.is_none() {
			let mut plan = preflight_live_basket(&d.t, &self.basket);
			self.archive_free = plan.items.iter().find_map(|it| match &it.action {
				PlannedAction::MoveToArchive { destination_root } => query_volume_space(Path::new(destination_root)).map(|(_, free)| free),
				_ => None,
			});
			plan.items.sort_by_key(|item| std::cmp::Reverse(item.projected_bytes));
			self.cached_plan = Some(plan);
		}
		self.cached_plan.clone()
	}

	fn load_mcp_proposals_file(&mut self, json_path: &Path) -> Result<(), String> {
		let Some(d) = self.data.clone() else {
			self.pending_proposals_path = Some(json_path.to_path_buf());
			return Ok(());
		};
		let text = std::fs::read_to_string(json_path).map_err(|e| e.to_string())?;
		let val: serde_json::Value =
			serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("invalid proposals JSON: {e}"))?;
		let entries = val
			.get("pending_proposals")
			.or_else(|| val.get("newly_staged"))
			.and_then(serde_json::Value::as_array)
			.ok_or("proposals JSON missing `pending_proposals` or `newly_staged` array")?;

		let mut refused = 0_usize;
		for entry in entries {
			let Some(path_str) = entry.get("path").and_then(serde_json::Value::as_str) else {
				continue;
			};
			let Some(node) = d.t.resolve_subpath(path_str) else {
				continue;
			};
			let reason = entry
				.get("reason")
				.and_then(serde_json::Value::as_str)
				.unwrap_or("External MCP proposal")
				.to_owned();
			let action = match entry.get("action").and_then(serde_json::Value::as_str).unwrap_or("move_to_trash") {
				"compact_vhdx_slack" | "compact_vhdx" => PlannedAction::CompactVhdxSlack,
				"move_to_archive" | "archive" => {
					let dst = entry
						.get("archive_destination")
						.and_then(serde_json::Value::as_str)
						.unwrap_or("")
						.to_owned();
					PlannedAction::MoveToArchive { destination_root: dst }
				}
				_ => PlannedAction::MoveToTrash,
			};
			let staged = self.basket.stage(
				&d.t,
				StagedCandidate {
					node,
					action,
					reclaimable_bytes: d.t.allocated_bytes[node.0 as usize],
					reason,
					proposed_by_mcp: true,
				},
			);
			refused += usize::from(staged.is_err());
		}
		if refused > 0 {
			self.notice = i18n::fmt(Msg::McpRefusedFmt, &[("n", &refused.to_string())]);
		}
		self.refresh_basket_visuals();
		Ok(())
	}

	fn start(&mut self, bus: &EventLoopProxy<Answer>, label: String, f: impl FnOnce(&Meter) -> Answer + Send + 'static) {
		self.start_inner(bus, label, AppPhase::Scanning, f);
	}

	fn start_exec(&mut self, bus: &EventLoopProxy<Answer>, label: String, f: impl FnOnce(&Meter) -> Answer + Send + 'static) {
		self.start_inner(bus, label, AppPhase::Executing, f);
	}

	fn start_inner(
		&mut self,
		bus: &EventLoopProxy<Answer>,
		label: String,
		next_phase: AppPhase,
		f: impl FnOnce(&Meter) -> Answer + Send + 'static,
	) {
		if self.job.is_some() {
			self.notice = i18n::msg(Msg::JobBusyWait).into();
			return;
		}
		self.editing = None;
		self.input.blur();
		self.context_menu = None;
		self.modal = ModalKind::None;
		self.phase = next_phase;
		self.notice.clear();
		let m = Arc::new(Meter::default());
		self.job = Some(Job {
			began: Instant::now(),
			m: m.clone(),
			label,
		});
		let tx = bus.clone();
		std::thread::spawn(move || {
			let result = f(&m);
			let _ = tx.send_event(result);
		});
	}

	fn record_execution_log(&mut self, entry: ExecutionLogEntry) {
		if !append_execution_log(&entry) {
			self.next_notice = Some(Msg::NoticeLogNotSaved);
		}
		self.history_logs.insert(0, entry);
		self.history_logs.truncate(200);
		self.selected_history = Some(0);
	}

	fn finish(&mut self, out: Answer) {
		if let Ok(Output::Scheduled(done)) = out {
			self.places.completed(done);
			return;
		}
		if let Ok(Output::Live(m, label)) = out {
			if self.finder.meter.as_ref().is_some_and(|a| Arc::ptr_eq(a, &m)) {
				self.finder.label = label;
			}
			return;
		}
		if let Ok(Output::Media(preview)) = out {
			self.files.receive_media(preview);
			return;
		}
		if let Ok(Output::Photos(photos)) = out {
			self.files.accept_photos(photos);
			return;
		}
		if matches!(out, Ok(Output::ActivateWindow)) {
			return;
		}
		if let Ok(Output::CustodyDue(report)) = &out {
			self.refresh_custody();
			if report.released.is_empty() {
				return;
			}
			self.log_release(report, &[], None, None);
			if self.notice.is_empty() {
				self.notice = i18n::fmt(
					Msg::NoticeCustodyDueFmt,
					&[("n", &report.released.len().to_string()), ("size", &size(report.freed_bytes))],
				);
			}
			return;
		}
		if let Ok(Output::Cause(meter, cause)) = out {
			if self.cause_search.as_ref().is_some_and(|m| Arc::ptr_eq(m, &meter)) {
				(self.since, self.cause) = cause.map_or((None, None), |(since, cause)| (Some(since), cause));
			}
			return;
		}
		if let Ok(Output::OldBuilds(data, target, found)) = out {
			if self.data.as_ref().is_some_and(|d| Arc::ptr_eq(d, &data)) {
				self.old_builds.insert(target, Some(found));
			}
			return;
		}
		if let Ok(Output::Refreshed(meter, result)) = out {
			self.finish_refresh(&meter, result);
			return;
		}
		let job = self.job.take();
		let secs = job.as_ref().map_or(0., |j| j.began.elapsed().as_secs_f32());
		let cancelled = job.is_some_and(|j| j.m.scan.cancelled.load(Relaxed));
		if cancelled {
			self.refresh_next = None;
		}
		self.press = None;
		self.drag = None;
		self.hover = None;

		match out {
			#[cfg(windows)]
			Ok(Output::Journal(result, cursor, message)) => {
				self.phase = AppPhase::Ready;
				if !cancelled {
					if let Some(mut data) = result {
						if let Some(fresh) = Arc::get_mut(&mut data) {
							fresh.cursor = cursor;
						}
						self.fresh = Some((data, secs));
						self.adopt_fresh();
					} else if let Some(d) = self.data.as_mut().and_then(Arc::get_mut) {
						d.cursor = cursor;
					}
					if self.notice.is_empty() {
						self.notice = message;
					} else {
						self.notice = format!("{message}  ·  {}", self.notice);
					}
				}
			}
			Ok(Output::Partial(data)) => {
				self.phase = AppPhase::Ready;
				if !cancelled {
					self.fresh = Some((data, secs));
					self.adopt_fresh();
				}
			}
			Ok(Output::Across(q, hits)) => {
				self.phase = AppPhase::Ready;
				if !cancelled {
					self.editing = Some(Action::Find);
					self.set_input_text(&q);
					self.finder.records = Some((q, hits, 0));
				}
			}
			Ok(Output::Plans(options)) => self.accept_options(*options, cancelled),
			Ok(Output::ArchiveView(tree)) => {
				self.phase = AppPhase::Ready;
				self.show_record_view(tree);
			}
			Ok(Output::Scheduled(_)) => {}
			Ok(Output::Routines(rules)) => self.show_routines(rules),
			Ok(Output::Zip(report)) => self.show_zip(report),
			Ok(Output::Workbench(board, msg)) => self.show_bench(board, msg),
			Ok(Output::Files(result)) => self.accept_files(*result),
			Ok(Output::QuickFiles(data, table)) => self.open_tree_with_files(data, secs, Some(*table)),
			Ok(
				Output::Media(_)
				| Output::Live(..)
				| Output::Photos(_)
				| Output::ActivateWindow
				| Output::CustodyDue(_)
				| Output::Refreshed(..)
				| Output::Cause(..)
				| Output::OldBuilds(..),
			) => {}
			Ok(Output::HeldRestored(original)) => {
				self.refresh_custody();
				self.phase = if self.data.is_some() { AppPhase::Ready } else { AppPhase::Launcher };
				if let Some(d) = self.data.clone() {
					// The tree still lists the item, so it counts as present again.
					self.cleaned_nodes.retain(|&n| !Path::new(&d.path(n)).starts_with(&original));
				}
				self.refresh_basket_visuals();
				self.notice = i18n::fmt(Msg::NoticeHeldRestoredFmt, &[("path", &original.display().to_string())]);
			}
			Ok(Output::HeldReleased {
				report,
				refused,
				free_before,
				new_volume_free,
			}) => {
				self.log_release(&report, &refused, free_before, new_volume_free);
				self.refresh_custody();
				self.phase = if self.data.is_some() { AppPhase::Ready } else { AppPhase::Launcher };
				if let Some(free) = new_volume_free {
					self.live_free_bytes_override = Some(free);
					self.note_free_space();
				}
				self.notice = release_notice(&report, &refused);
			}
			Ok(Output::Saved(msg)) => {
				self.phase = AppPhase::Ready;
				self.notice = msg;
			}
			Ok(Output::RecycleBinEmptied {
				recycle_node,
				remaining_bytes,
				free_before,
				new_volume_free,
			}) => {
				self.live_recycle_bytes = Some(remaining_bytes);
				if remaining_bytes < (16 << 20)
					&& let Some(nid) = recycle_node
				{
					self.cleaned_nodes.insert(nid);
				}
				if let Some(free) = new_volume_free {
					self.live_free_bytes_override = Some(free);
					self.note_free_space();
				}
				let freed_delta = match (free_before, new_volume_free) {
					(Some(b), Some(a)) => a.saturating_sub(b),
					_ => 0,
				};
				let root_path = self.data.as_ref().map_or_else(String::new, |d| d.t.root_path.clone());
				let ts = current_unix_secs();
				let rec_items = vec![ExecutedItemLog {
					status: "ok".to_owned(),
					action: "empty_recycle_bin".to_owned(),
					path: "$Recycle.Bin".to_owned(),
					bytes: freed_delta,
					error: None,
				}];
				let detail_log_path = write_run_detail_log(ts, &rec_items);
				self.record_execution_log(ExecutionLogEntry {
					timestamp_unix: ts,
					root_path,
					ok_count: 1,
					failed_count: 0,
					freed_bytes: freed_delta,
					trash_bytes: 0,
					held_bytes: 0,
					archive_bytes: 0,
					vhdx_before: None,
					vhdx_after: None,
					free_before,
					free_after: new_volume_free,
					first_error: None,
					cleared_paths: vec![],
					sample_paths: vec!["$Recycle.Bin".to_owned()],
					detail_log_path,
				});
				self.report_goal = None;
				self.last_report = Some(ExecutionReportData {
					ok_count: 1,
					failed_count: 0,
					freed_bytes: freed_delta,
					trash_bytes: 0,
					held_bytes: 0,
					archive_bytes: 0,
					free_before,
					free_after: new_volume_free,
					vhdx_before: None,
					vhdx_after: None,
					first_error: None,
				});
				self.phase = AppPhase::ExecutionReport;
				let free_txt = self
					.data
					.as_ref()
					.map_or_else(|| "—".to_owned(), |d| size(self.effective_free_bytes(d)));
				self.notice = i18n::fmt(Msg::NoticeRecycleEmptiedFmt, &[("free", &free_txt)]);
			}
			Ok(Output::VhdxCompacted {
				target_node,
				before_bytes,
				after_bytes,
				reclaimed_bytes,
				free_before,
				new_volume_free,
			}) => {
				self.cleaned_nodes.insert(target_node);
				self.basket.unstage(target_node);
				let mut sample_name = "ext4.vhdx".to_owned();
				if let Some(d) = &self.data {
					sample_name = d.path(target_node);
					for child in d.t.children_of(target_node) {
						if Self::is_vhdx_slack_node(d, child) {
							self.cleaned_nodes.insert(child);
							self.basket.unstage(child);
						}
					}
				}
				if let Some(free) = new_volume_free {
					self.live_free_bytes_override = Some(free);
					self.note_free_space();
				}
				self.refresh_basket_visuals();
				let root_path = self.data.as_ref().map_or_else(String::new, |d| d.t.root_path.clone());
				let ts = current_unix_secs();
				let vhdx_items = vec![ExecutedItemLog {
					status: "ok".to_owned(),
					action: "compact_vhdx".to_owned(),
					path: sample_name.clone(),
					bytes: reclaimed_bytes,
					error: None,
				}];
				let detail_log_path = write_run_detail_log(ts, &vhdx_items);
				self.record_execution_log(ExecutionLogEntry {
					timestamp_unix: ts,
					root_path,
					ok_count: 1,
					failed_count: 0,
					freed_bytes: reclaimed_bytes,
					trash_bytes: 0,
					held_bytes: 0,
					archive_bytes: 0,
					vhdx_before: Some(before_bytes),
					vhdx_after: Some(after_bytes),
					free_before,
					free_after: new_volume_free,
					first_error: None,
					cleared_paths: vec![],
					sample_paths: vec![sample_name],
					detail_log_path,
				});
				self.report_goal = None;
				self.last_report = Some(ExecutionReportData {
					ok_count: 1,
					failed_count: 0,
					freed_bytes: reclaimed_bytes,
					trash_bytes: 0,
					held_bytes: 0,
					archive_bytes: 0,
					free_before,
					free_after: new_volume_free,
					vhdx_before: Some(before_bytes),
					vhdx_after: Some(after_bytes),
					first_error: None,
				});
				self.phase = AppPhase::ExecutionReport;
				let free_txt = self
					.data
					.as_ref()
					.map_or_else(|| "—".to_owned(), |d| size(self.effective_free_bytes(d)));
				self.notice = i18n::fmt(
					Msg::NoticeVhdxCompactedFmt,
					&[
						("gained", &size(reclaimed_bytes)),
						("before", &size(before_bytes)),
						("after", &size(after_bytes)),
						("free", &free_txt),
					],
				);
			}
			Ok(Output::Executed {
				ok,
				untouched,
				direct_freed_bytes,
				trash_bytes,
				held_bytes,
				archive_bytes,
				completed_nodes,
				failed_errors,
				free_before,
				new_volume_free,
				vhdx_before,
				vhdx_after,
				predicted,
				cleared_paths,
				sample_paths,
				detail_log_path,
			}) => {
				for n in completed_nodes {
					let old_builds_only = self
						.basket
						.items()
						.iter()
						.any(|i| i.node == n && i.action == PlannedAction::RemoveOldBuilds);
					if old_builds_only {
						// The folder itself stays, with everything recent builds use.
						for found in self.old_builds.values_mut().flatten() {
							found.folders.retain(|f| f.0 != n);
						}
					} else if let Some(parts) = self.data.as_ref().and_then(|d| idle_temp_parts(&d.t, n)) {
						// What was in use is still there.
						self.cleaned_nodes.extend(parts);
					} else {
						self.cleaned_nodes.insert(n);
					}
					self.basket.unstage(n);
					self.last_exec_errors.remove(&n);
				}
				self.last_exec_errors.clear();
				let first_err = failed_errors.first().map(|(_, e)| e.clone());
				for (nid, err) in failed_errors {
					self.last_exec_errors.insert(nid, err);
				}
				if let Some(free) = new_volume_free {
					self.live_free_bytes_override = Some(free);
					self.note_free_space();
				}
				if let Some(d) = &self.data
					&& let Some(rem) = measure_recycle_bin_bytes(Path::new(&d.t.root_path))
				{
					self.live_recycle_bytes = Some(rem);
					if rem < (16 << 20)
						&& let Some((rid, _)) = Self::recycle_bin_node(d)
					{
						self.cleaned_nodes.insert(rid);
					}
				}
				self.refresh_custody();
				self.refresh_basket_visuals();
				let root_path = self.data.as_ref().map_or_else(String::new, |d| d.t.root_path.clone());
				let ts = current_unix_secs();
				if detail_log_path.is_none() {
					self.next_notice = Some(Msg::NoticeLogNotSaved);
				}
				// The choice for this list ends with it.
				self.list_direct_delete = None;
				self.record_execution_log(ExecutionLogEntry {
					timestamp_unix: ts,
					root_path,
					ok_count: ok,
					failed_count: untouched,
					freed_bytes: direct_freed_bytes,
					trash_bytes,
					held_bytes,
					archive_bytes,
					vhdx_before,
					vhdx_after,
					free_before,
					free_after: new_volume_free,
					first_error: first_err.clone(),
					cleared_paths,
					sample_paths,
					detail_log_path,
				});
				self.report_goal = self.free_goal.map(|goal| (goal, predicted));
				self.last_report = Some(ExecutionReportData {
					ok_count: ok,
					failed_count: untouched,
					freed_bytes: direct_freed_bytes,
					trash_bytes,
					held_bytes,
					archive_bytes,
					free_before,
					free_after: new_volume_free,
					vhdx_before,
					vhdx_after,
					first_error: first_err.clone(),
				});
				if self.relief.finish() {
					// Back to the disc with its new free space; the Basket had no part in this.
					self.active_tab = WorkspaceTab::Disk;
					self.last_report = None;
					self.phase = AppPhase::Ready;
				} else {
					self.active_tab = WorkspaceTab::Basket;
					self.basket_offset = 0;
					self.phase = AppPhase::ExecutionReport;
				}
				let amounts = RunAmounts {
					freed: direct_freed_bytes,
					held: held_bytes,
					archived: archive_bytes,
					wsl_trash: trash_bytes,
				};
				self.notice = amounts.headline(ok, untouched);
				if ok == 0
					&& amounts.parts().is_empty()
					&& let Some(detail) = first_err
				{
					self.notice = format!("{}: {detail}", self.notice);
				}
			}
			_ if cancelled => {
				self.phase = if self.data.is_some() { AppPhase::Ready } else { AppPhase::Launcher };
				self.notice = i18n::msg(Msg::JobCancelledKeep).into();
			}
			Err(e) => {
				if self.active_tab == WorkspaceTab::Custody {
					self.refresh_custody();
				}
				self.phase = if self.data.is_some() { AppPhase::Ready } else { AppPhase::Launcher };
				self.notice = e;
			}
			Ok(Output::ExpandedVhdx(data, vhdx_node)) => {
				self.notice = i18n::fmt(
					Msg::NoticeScanDoneFmt,
					&[
						("secs", &format!("{secs:.1}")),
						("nodes", &data.t.len().to_string()),
						("denied", &data.denied.to_string()),
					],
				);
				self.data = Some(data);
				self.refresh_basket_visuals();
				self.active_tab = WorkspaceTab::Explorer;
				self.modal = ModalKind::None;
				self.phase = AppPhase::Ready;
				self.expanded.insert(vhdx_node);
				self.show_in_folders(vhdx_node);
			}
			Ok(Output::Compared(data)) => {
				self.notice = places::comparison(&data);
				self.data = Some(data);
				self.disc.show_growth(true);
				self.phase = AppPhase::Ready;
			}
			Ok(Output::VerifiedRecord(data, table)) => {
				self.refresh_next = Some(table);
				self.open_tree(data, secs);
			}
			Ok(Output::Tree(data)) => self.open_tree(data, secs),
			Ok(Output::Sorted(rows, col, desc)) => {
				self.rows = rows;
				(self.sort, self.desc) = (col, desc);
				self.phase = AppPhase::Ready;
				self.reveal = true;
			}
			Ok(Output::Groups(summary)) => {
				self.summary = summary;
				self.show_listing(Listing::Groups);
				self.active_tab = WorkspaceTab::Explorer;
				self.phase = AppPhase::Ready;
			}
			Ok(Output::Rows(v, q, col, desc, scope)) => {
				self.search_scope = scope;
				self.show_listing(Listing::Search);
				self.rows = v;
				self.sort = col;
				self.desc = desc;
				self.query = q;
				self.selected = self
					.selected
					.filter(|n| self.rows.contains(n))
					.or_else(|| self.rows.first().copied());
				self.refill();
				self.active_tab = WorkspaceTab::Explorer;
				self.phase = AppPhase::Ready;
				self.notice = i18n::fmt(
					Msg::NoticeRowsDoneFmt,
					&[("rows", &self.rows.len().to_string()), ("secs", &format!("{secs:.2}"))],
				);
			}
		}
	}

	/// Remembers how much is free now, and works out how long that lasts.
	fn note_free_space(&mut self) {
		self.horizon = None;
		let Some(d) = self.data.as_ref().filter(|_| self.keep_records) else {
			return;
		};
		let (Some(log), Some(volume), Some(total), Some(free)) = (
			&self.space_log,
			volume_of(&d.t.root_path),
			self.live_vol_total_override,
			self.live_free_bytes_override,
		) else {
			return;
		};
		let mut readings = Vec::new();
		// An opened record knows how it was back then.
		if d.t.volume_total_bytes == total {
			readings.push(FreeSpace {
				at_unix_secs: d.t.scanned_at_unix_secs,
				free_bytes: d.t.volume_free_bytes,
			});
		}
		readings.push(FreeSpace {
			at_unix_secs: current_unix_secs(),
			free_bytes: free,
		});
		self.horizon = forecast(&log.note(&volume, total, &readings), total);
	}

	fn open_tree(&mut self, data: Arc<Data>, secs: f32) {
		self.open_tree_with_files(data, secs, None);
	}
	fn open_tree_with_files(&mut self, data: Arc<Data>, secs: f32, files: Option<library::Table>) {
		self.files.reset();
		self.planner = planner::Review::default();
		self.report_goal = None;
		if !self.data.as_ref().is_some_and(|old| same_root(&old.t.root_path, &data.t.root_path)) {
			self.free_goal = None;
			self.files.checks = library::Checks::default();
		}
		self.summary = breakdown::Summary::default();
		self.search_scope = breakdown::Scope::default();
		self.find_scope = breakdown::Scope::default();
		self.records = data
			.source_id
			.zip(RecordStore::for_user())
			.map_or_else(Vec::new, |(id, s)| s.bound(id).list(&data.t.root_path));
		self.records.retain(|r| r.scanned_at < data.t.scanned_at_unix_secs);
		self.last_scan = Some(PathBuf::from(&data.t.root_path));
		let record_age_secs = current_unix_secs().saturating_sub(data.t.scanned_at_unix_secs);
		let nodes = disc::grouped(data.t.len());
		#[allow(clippy::cast_precision_loss)]
		let opened_record = record_age_secs as f32 > secs + 90.;
		self.notice = if opened_record {
			let age = disc::age_text(record_age_secs);
			i18n::fmt(Msg::NoticeRecordOpenedFmt, &[("age", &age), ("nodes", &nodes)])
		} else {
			i18n::fmt(
				Msg::NoticeScanDoneFmt,
				&[
					("secs", &format!("{secs:.1}")),
					("nodes", &nodes),
					("denied", &data.denied.to_string()),
				],
			)
		};
		self.sort = if data.earlier.is_some() { list::BY_GROWTH } else { list::BY_SIZE };
		self.desc = true;
		self.disc = disc::Disc::default();
		self.tree_disc = disc::Disc::default();
		self.atlas.key = None;
		self.desk = desk::Desk::default();
		if self.editing == Some(Action::Commands) {
			self.editing = None;
			self.input.blur();
		}
		self.atlas.full = false;
		self.click = None;
		self.since = None;
		self.selected = None;
		self.basket = CleanupBasket::new();
		self.last_exec_errors.clear();
		self.last_report = None;
		self.cleaned_nodes.clear();
		self.insight_scope_choice.clear();
		self.insights_offset = 0;
		self.basket_offset = 0;
		let host_space = Self::probe_host_volume(&data.t.root_path);
		self.live_vol_total_override = host_space.map(|(tot, _)| tot);
		self.live_free_bytes_override = host_space.map(|(_, free)| free);
		self.live_recycle_bytes = measure_recycle_bin_bytes(Path::new(&data.t.root_path));
		self.horizon = None;
		self.cause = None;
		self.old_builds.clear();
		if let Some(old) = self.cause_search.take() {
			old.scan.cancelled.store(true, Relaxed);
		}
		if self.live_recycle_bytes.is_some_and(|b| b < (16 << 20))
			&& let Some((rid, _)) = Self::recycle_bin_node(&data)
		{
			self.cleaned_nodes.insert(rid);
		}
		if self.archive_dest.is_none() {
			let suggested_arch = data::suggest_default_archive_root(&self.ensure_launcher().storage.clone(), &data.t.root_path);
			self.archive_dest = suggested_arch;
		}
		self.active_tab = if data.earlier.is_some() {
			WorkspaceTab::Explorer
		} else {
			WorkspaceTab::Disk
		};
		self.selected_insight = None;
		self.modal = ModalKind::None;
		self.context_menu = None;
		self.phase = AppPhase::Ready;
		self.data = Some(data);
		self.note_free_space();
		self.refresh_basket_visuals();
		self.expanded.clear();
		if let Some(prop) = self.pending_proposals_path.take()
			&& let Err(e) = self.load_mcp_proposals_file(&prop)
		{
			self.notice = e;
		}
		if let Some(table) = files {
			self.accept_quick_files(table);
		} else {
			self.show_listing(Listing::Folders);
		}
	}

	fn scroll(&mut self, by: isize) {
		if self.editing == Some(Action::Commands) {
			self.desk.offset = self.desk.offset.saturating_add_signed(by);
			return;
		}
		if self.is_busy_executing() || self.context_menu.is_some() {
			return;
		}
		match self.modal {
			ModalKind::Locations => {
				self.launcher_scroll = self.launcher_scroll.saturating_add_signed(by);
				return;
			}
			ModalKind::ConfirmEmptyTrash | ModalKind::ConfirmCompactVhdx(_) | ModalKind::ConfirmRelease(_) => {
				return;
			}
			ModalKind::SpacePlan => {
				self.planner.scroll(by);
				return;
			}
			ModalKind::ConfirmRelief => {
				self.relief.scroll(by);
				return;
			}
			ModalKind::None => {}
		}
		if self.active_tab == WorkspaceTab::Custody {
			self.custody_offset = self
				.custody_offset
				.saturating_add_signed(by)
				.min(self.custody.len().saturating_sub(1));
			return;
		}
		if self.data.is_none() {
			self.launcher_scroll = self.launcher_scroll.saturating_add_signed(by);
			return;
		}
		match self.active_tab {
			WorkspaceTab::Suggestions => {
				self.insights_offset = self.insights_offset.saturating_add_signed(by);
			}
			WorkspaceTab::Basket => {
				self.basket_offset = self.basket_offset.saturating_add_signed(by);
			}
			WorkspaceTab::History => {
				self.history_offset = self.history_offset.saturating_add_signed(by);
			}
			WorkspaceTab::Disk => self.disc.step(by.signum()),
			WorkspaceTab::Settings | WorkspaceTab::Custody => {}
			WorkspaceTab::Explorer => {
				self.offset = self.offset.saturating_add_signed(by);
				self.clamp();
				self.hover = None;
			}
		}
	}

	fn hit(&self, x: f32, y: f32) -> Option<Action> {
		if let Some((_, a)) = self.hits.iter().rev().find(|(b, _)| b.contains(x, y)) {
			return Some(*a);
		}
		if self.context_menu.is_none() && self.modal == ModalKind::None && self.editing.is_none() && self.data.is_some() {
			match self.active_tab {
				WorkspaceTab::Explorer if self.browsing() || self.listing == Listing::Search => return self.ring_hit(x, y),
				WorkspaceTab::Disk if !self.atlas.map => return self.disc.hit(x, y),
				WorkspaceTab::Explorer if !self.atlas.map && self.split && self.listing == Listing::Folders => {
					return self.tree_disc.hit(x, y);
				}
				_ => {}
			}
		}
		None
	}

	fn drag_to(&mut self, y: f32) {
		if let Some((r, h)) = self.track {
			let f = ((y - r.y) / (r.h - h).max(1.)).clamp(0., 1.);
			self.offset = (f * self.count().saturating_sub(self.page) as f32).round() as usize;
		}
	}

	fn stage_archive_insight(&mut self, ins_idx: usize) {
		let Some(dest) = self.archive_dest.clone() else {
			self.editing = Some(Action::StageArchiveInsight(ins_idx));
			self.set_input_text("");
			return;
		};
		let Some(d) = self.data.clone() else {
			return;
		};
		let Some(ins) = d.insights.get(ins_idx).cloned() else {
			return;
		};
		if !self.insight_can_be_archived(&d, &ins) {
			return;
		}
		let targets = Self::insight_effective_targets(&d, &ins);
		let dest_str = dest.to_string_lossy().into_owned();
		let mut added = 0_u64;
		for n in targets {
			let caps = self.capabilities(&d, n);
			if !caps.can_stage_archive {
				continue;
			}
			let bytes = d.t.allocated_bytes[n.0 as usize];
			self.unstage_overlapping(&d, n);
			if self
				.basket
				.stage(
					&d.t,
					StagedCandidate {
						node: n,
						action: PlannedAction::MoveToArchive {
							destination_root: dest_str.clone(),
						},
						reclaimable_bytes: bytes,
						reason: ins.factual_title.clone(),
						proposed_by_mcp: false,
					},
				)
				.is_ok()
			{
				added = added.saturating_add(bytes);
			}
		}
		self.refresh_basket_visuals();
		if added > 0 {
			self.notice = i18n::fmt(Msg::NoticeCheckedArchFmt, &[("dest", &dest_str), ("size", &size(added))]);
		}
	}

	fn stage_archive(&mut self, id: Id) {
		if let Some(d) = &self.data
			&& Self::is_vhdx_slack_node(d, id)
		{
			self.modal = ModalKind::ConfirmCompactVhdx(id);
			return;
		}
		let Some(dest) = self.archive_dest.clone() else {
			self.editing = Some(Action::StageArchive(id));
			self.set_input_text("");
			return;
		};
		if let Some(d) = self.data.clone() {
			if !self.capabilities(&d, id).can_stage_archive {
				return;
			}
			let idx = id.0 as usize;
			let bytes = d.t.allocated_bytes[idx];
			let dest_str = dest.to_string_lossy().into_owned();
			let reason = Self::describe_node_reason(&d, id);
			self.unstage_overlapping(&d, id);
			match self.basket.stage(
				&d.t,
				StagedCandidate {
					node: id,
					action: PlannedAction::MoveToArchive {
						destination_root: dest_str.clone(),
					},
					reclaimable_bytes: bytes,
					reason,
					proposed_by_mcp: false,
				},
			) {
				Ok(()) => {
					self.refresh_basket_visuals();
					self.notice = i18n::fmt(Msg::NoticeCheckedArchFmt, &[("dest", &dest_str), ("size", &size(bytes))]);
				}
				Err(e) => self.notice = e.to_owned(),
			}
		}
	}

	fn accept_archive_dest(&mut self, p: PathBuf) {
		let request = self.editing.take();
		self.input.blur();
		self.notice = i18n::fmt(Msg::NoticeArchiveSetFmt, &[("path", &p.display().to_string())]);
		self.basket.set_archive_destination(&p.to_string_lossy());
		self.archive_dest = Some(p);
		self.refresh_basket_visuals();
		match request {
			Some(Action::StageArchive(node)) => self.stage_archive(node),
			Some(Action::StageArchiveInsight(i)) => self.stage_archive_insight(i),
			_ => {}
		}

		if self.data.is_some() && self.active_tab != WorkspaceTab::Settings {
			self.active_tab = WorkspaceTab::Basket;
			self.basket_offset = 0;
		}
	}

	fn submit(&mut self, bus: &EventLoopProxy<Answer>) {
		let Some(action) = self.editing else {
			return;
		};
		let v = self.input.value().trim().trim_matches('"').to_owned();
		if action == Action::Commands {
			self.run_command(None, bus);
			return;
		}
		if let Action::RestoreAs(index) = action {
			if self.refresh.is_some() || self.job.is_some() {
				self.notice = i18n::msg(Msg::RefreshBusyWait).into();
				return;
			}
			if !Path::new(&v).is_absolute() {
				self.notice = library::tr("名前を含む絶対パスを指定してください", "Enter the full path including the name").into();
				return;
			}
			self.editing = None;
			self.input.blur();
			self.fresh = None;
			self.restore_held(index, Some(PathBuf::from(v)), bus);
			return;
		}
		if let Action::Files(library::Cmd::Bench(op)) = action {
			self.workbench(op, bus, Some(PathBuf::from(v)));
			return;
		}
		if action == Action::Files(library::Cmd::Zip) {
			self.compare_zip(PathBuf::from(v), bus);
			return;
		}
		if action == Action::Files(library::Cmd::Reference) {
			self.submit_reference(PathBuf::from(v), bus);
			return;
		}
		if let Action::Files(cmd @ library::Cmd::SaveRoutine(_)) = action {
			self.routine(cmd, v, bus);
			return;
		}
		if action == Action::Files(library::Cmd::Named) {
			self.submit_rule(&v, bus);
			return;
		}
		if action == Action::EditGoal {
			let Some(d) = &self.data else {
				return;
			};
			let (total, free) = self.effective_volume_info(d);
			match recovery::resolve_goal(&v, total, free) {
				Ok(goal) => {
					self.free_goal = goal;
					self.editing = None;
					self.input.blur();
					if goal.is_some() {
						self.request_options(bus);
					}
				}
				Err(error) => self.notice = error,
			}
			return;
		}
		if action == Action::Find {
			if self.browsing() {
				if let Err(e) = filters::Filters::parse(&v) {
					self.notice = e;
					return;
				}
				self.file_search(bus, self.find_scope.root, v);
				return;
			}
			if v.is_empty() {
				self.editing = None;
				self.input.blur();
				self.leave_list();
				return;
			}
			if let Err(e) = filters::Filters::parse(&v) {
				self.notice = e;
				return;
			}
			self.search_in(bus, self.find_scope.clone(), v, list::BY_SIZE, true);
			return;
		}
		let p = PathBuf::from(v);
		if !p.is_absolute() {
			self.notice = i18n::msg(Msg::NoticeNeedAbsPath).into();
			return;
		}
		if matches!(
			action,
			Action::EditArchiveDest | Action::StageArchive(_) | Action::StageArchiveInsight(_)
		) {
			self.accept_archive_dest(p);
			self.persist_settings();
			return;
		}
		let label = p.display().to_string();
		let exclude_dot_dirs = self.exclude_dot_dirs;
		match action {
			Action::Scan | Action::Load => {
				self.launch_path(p, bus);
			}
			Action::Save => {
				if let Some(d) = self.data.clone() {
					self.start(bus, label, move |m| data::save(&d.t, &p, m).map(Output::Saved));
				}
			}
			Action::Compare => {
				let current = self.data.clone();
				self.start(bus, label, move |m| {
					let t = data::load(&p, m)?;
					let other = current.ok_or_else(|| i18n::msg(Msg::NoticeNeedOpenFirst).to_owned())?;
					if let Some(id) = other.source_id {
						places::verify(Path::new(&other.t.root_path), id)?;
					}
					let data = if other.t.scanned_at_unix_secs >= t.scanned_at_unix_secs {
						let mut d = Data::new_with_options(other.t.clone(), Some(&t), m, exclude_dot_dirs)?;
						d.source_id = other.source_id;
						d
					} else {
						return Err(
							library::tr("現在より前の記録を選んでください", "Choose a record earlier than the current scan").into(),
						);
					};
					Ok(Output::Tree(Arc::new(data)))
				});
			}
			_ => {}
		}
	}

	fn launch_path(&mut self, p: PathBuf, bus: &EventLoopProxy<Answer>) {
		if self.refresh.is_some() {
			self.notice = i18n::msg(Msg::RefreshScanning).into();
			return;
		}
		self.fresh = None;
		if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("unsnap")) {
			self.start(bus, p.display().to_string(), move |m| {
				data::load(&p, m).map(|t| Output::ArchiveView(Arc::new(t)))
			});
			return;
		}
		self.last_scan = Some(p.clone());
		let file_table = if self.fast_drive_scan {
			FileTableUse::AskForApproval
		} else {
			FileTableUse::Never
		};
		let label = p.display().to_string();
		if p.is_dir() {
			if self.data.as_ref().is_some_and(|d| same_root(&d.t.root_path, &label)) {
				self.start_refresh(p, file_table, bus);
				return;
			}
			if let Some(record) = unstorage_scan::organize::folder_identity(&p)
				.ok()
				.zip(RecordStore::for_user())
				.and_then(|(id, s)| s.bound(id).list(&label).into_iter().next())
			{
				self.open_record(record, file_table, bus);
				return;
			}
			if self.data.is_some() {
				self.start_refresh(p, file_table, bus);
				return;
			}
		}
		self.scan_now(p, file_table, bus);
	}

	fn scan_now(&mut self, p: PathBuf, file_table: FileTableUse, bus: &EventLoopProxy<Answer>) {
		let (exclude_dot_dirs, keep_record) = (self.exclude_dot_dirs, self.keep_records);
		self.start(bus, p.display().to_string(), move |m| {
			scan_target(&p, m, file_table, exclude_dot_dirs, keep_record).map(Output::Tree)
		});
	}

	/// Shows the newest record of the last scan right away and scans again beside it.
	fn open_last_record(&mut self, bus: &EventLoopProxy<Answer>) {
		if let Some(record) = RecordStore::for_user().and_then(|s| s.latest()) {
			// Nobody asked for this scan, so no approval dialog may appear.
			let file_table = if self.fast_drive_scan {
				FileTableUse::WithoutAsking
			} else {
				FileTableUse::Never
			};
			self.open_record(record, file_table, bus);
		}
	}

	fn open_record(&mut self, record: Record, file_table: FileTableUse, bus: &EventLoopProxy<Answer>) {
		let exclude_dot_dirs = self.exclude_dot_dirs;
		self.start(bus, i18n::msg(Msg::GrowthLoading).to_owned(), move |m| {
			let t = Arc::new(data::load(&record.path, m)?);
			let Some(id) = places::connected(&record, &t) else {
				return Ok(Output::ArchiveView(t));
			};
			let mut data = Data::new_with_options(t, None, m, exclude_dot_dirs)?;
			data.source_id = Some(id);
			Ok(Output::VerifiedRecord(Arc::new(data), file_table))
		});
	}

	fn start_refresh(&mut self, p: PathBuf, file_table: FileTableUse, bus: &EventLoopProxy<Answer>) {
		self.modal = ModalKind::None;
		self.editing = None;
		self.input.blur();
		self.refresh = Some(self.scan_beside(p, file_table, bus));
	}

	fn scan_beside(&self, p: PathBuf, file_table: FileTableUse, bus: &EventLoopProxy<Answer>) -> Job {
		let m = Arc::new(Meter::default());
		let job = Job {
			began: Instant::now(),
			m: m.clone(),
			label: p.display().to_string(),
		};
		let (exclude_dot_dirs, keep_record) = (self.exclude_dot_dirs, self.keep_records);
		let tx = bus.clone();
		std::thread::spawn(move || {
			let result = scan_target(&p, &m, file_table, exclude_dot_dirs, keep_record);
			let _ = tx.send_event(Ok(Output::Refreshed(m, result)));
		});
		job
	}

	/// The background scan opens folders one by one and could read the drive's file table instead.
	pub(super) fn can_hurry(&self) -> bool {
		self.fast_drive_scan
			&& self.hurry.is_none()
			&& self.refresh.as_ref().is_some_and(|j| {
				let scan = &j.m.scan;
				unstorage_scan::may_have_file_table(&j.label)
					&& scan.stage() == unstorage_scan::ScanStage::WalkingDirectories
					&& !scan.assembling.load(Relaxed)
					&& !scan.cancelled.load(Relaxed)
			})
	}

	/// Once approved, the fast scan takes over. Until then the slower one goes on, so declining costs nothing.
	fn hand_over_refresh(&mut self) {
		let reading = |j: &Job| j.m.scan.stage() == unstorage_scan::ScanStage::ReadingFileTable;
		if self.hurry.as_ref().is_some_and(reading) {
			self.stop_refresh();
			self.refresh = self.hurry.take();
		}
	}

	fn stop_refresh(&self) {
		if let Some(j) = &self.refresh {
			j.m.scan.cancelled.store(true, Relaxed);
		}
	}

	fn finish_refresh(&mut self, meter: &Arc<Meter>, result: Result<Arc<Data>, String>) {
		let is = |job: &Option<Job>| job.as_ref().is_some_and(|j| Arc::ptr_eq(&j.m, meter));
		let cancelled = meter.scan.cancelled.load(Relaxed);
		if is(&self.hurry) {
			let job = self.hurry.take();
			if result.is_err() {
				if !cancelled {
					self.notice = i18n::msg(Msg::RefreshNotHurried).into();
				}
				return;
			}
			self.stop_refresh();
			self.refresh = job;
		} else if !is(&self.refresh) {
			// A scan another one replaced.
			return;
		}
		let secs = self.refresh.take().map_or(0., |j| j.began.elapsed().as_secs_f32());
		if let Some(waiting) = self.hurry.take() {
			waiting.m.scan.cancelled.store(true, Relaxed);
		}
		match result {
			Ok(data) => self.fresh = Some((data, secs)),
			Err(_) if !cancelled && meter.scan.stage() == unstorage_scan::ScanStage::ReadingFileTable => {
				// The slower scan was given up for this one.
				self.notice = i18n::msg(Msg::RefreshNotHurried).into();
				self.refresh_next = Some(FileTableUse::Never);
			}
			Err(e) => self.notice = e,
		}
	}

	/// Moves on with background scans whenever nothing the user is doing would be interrupted.
	fn refresh_branch(&mut self, bus: &EventLoopProxy<Answer>) {
		if self.refresh.is_some() || self.fresh.is_some() {
			self.notice = i18n::msg(Msg::RefreshBusyWait).into();
			return;
		}
		let Some(d) = self.data.clone() else { return };
		let n = if self.active_tab == WorkspaceTab::Disk {
			self.disc.picked().unwrap_or(self.disc.root())
		} else {
			self.selected.unwrap_or(Id(0))
		};
		let target = if d.dir(n) { n } else { d.t.parent[n.0 as usize] };
		let exclude = self.exclude_dot_dirs;
		self.start(bus, d.path(target), move |m| {
			library::refresh(&d, target, m, exclude).map(|(fresh, _)| Output::Partial(fresh))
		});
	}
	fn settle(&mut self, bus: &EventLoopProxy<Answer>) {
		self.preview_query(bus);
		self.hand_over_refresh();
		if self.job.is_some() {
			return;
		}
		if let Some(file_table) = self.refresh_next.take() {
			if let Some(d) = &self.data {
				let root = PathBuf::from(&d.t.root_path);
				self.start_refresh(root, file_table, bus);
			} else if let Some(p) = self.last_scan.clone() {
				// The record could not be read.
				self.scan_now(p, file_table, bus);
			}
		}
		if self.fresh.is_some() && !self.is_occupied() {
			self.show_fresh(bus);
		}
		self.seek_cause(bus);
		self.seek_old_builds(bus);
	}

	/// Looks for old versions below the `target/` folders on show, one after another. Reading Cargo's notes takes a moment,
	/// so it happens beside.
	fn seek_old_builds(&mut self, bus: &EventLoopProxy<Answer>) {
		if self.old_builds.values().any(Option::is_none) {
			return;
		}
		let Some(d) = self.data.clone() else {
			return;
		};
		let wanted = |i: usize| {
			let ins = d.insights.get(i).filter(|i| i.kind == InsightKind::RustTargetSurgical)?;
			ins.node
				.filter(|n| !d.t.is_virtual_guest_node(*n) && !self.old_builds.contains_key(n))
		};
		let target = match self.active_tab {
			WorkspaceTab::Suggestions => self.selected_insight.into_iter().chain(0..d.insights.len()).find_map(wanted),
			WorkspaceTab::Disk if self.disc.shows_growth() => {
				let picked = self.disc.picked().map_or_default(|n| self.suggestions_for(&d, n));
				picked.into_iter().find_map(wanted)
			}
			WorkspaceTab::Explorer => {
				let picked = self.selected.map_or_default(|n| self.suggestions_for(&d, n));
				picked.into_iter().find_map(wanted)
			}
			_ => None,
		};
		let Some(target) = target else {
			return;
		};
		self.old_builds.insert(target, None);
		let tx = bus.clone();
		std::thread::spawn(move || {
			let found = old_builds_below(&d, target);
			let _ = tx.send_event(Ok(Output::OldBuilds(d, target, found)));
		});
	}

	/// Names what fills the drive once there is something to warn about. The view never waits for it.
	fn seek_cause(&mut self, bus: &EventLoopProxy<Answer>) {
		let wanted = self.horizon.is_some() || self.active_tab == WorkspaceTab::Explorer;
		if !wanted || self.cause_search.is_some() || self.refresh.is_some() || self.fresh.is_some() {
			return;
		}
		let Some(d) = self.data.clone().filter(|d| d.earlier.is_none()) else {
			return;
		};
		let Some(index) = cause_record(&self.records, d.t.scanned_at_unix_secs) else {
			return;
		};
		let m = Arc::new(Meter::default());
		self.cause_search = Some(m.clone());
		let (record, tx) = (self.records[index].clone(), bus.clone());
		std::thread::spawn(move || {
			let cause = data::load(&record.path, &m).ok().and_then(|old| find_cause(&d, &old, index, &m));
			let _ = tx.send_event(Ok(Output::Cause(m, cause)));
		});
	}

	fn show_fresh(&mut self, bus: &EventLoopProxy<Answer>) {
		if self.adopt_fresh() {
			self.compare_with_record(0, bus);
		}
	}

	fn is_occupied(&self) -> bool {
		self.modal != ModalKind::None
			|| self.context_menu.is_some()
			|| self.editing.is_some()
			|| self.press.is_some()
			|| self.drag.is_some()
			|| self.listing != Listing::Folders
			|| (self.data.as_ref().is_some_and(|d| d.earlier.is_some()) && !self.disc.shows_growth())
	}

	/// Replaces the open tree with the new scan and keeps the place, the selection and the basket.
	/// Returns whether what grew was on show and has to be worked out again.
	fn adopt_fresh(&mut self) -> bool {
		let Some((new, secs)) = self.fresh.take() else {
			return false;
		};
		let Some(old) = self.data.clone().filter(|d| same_root(&d.t.root_path, &new.t.root_path)) else {
			self.open_tree(new, secs);
			return false;
		};
		if old.source_id != new.source_id {
			if self.basket.items().is_empty() && self.basket.mcp_proposals().is_empty() {
				self.open_tree(new, secs);
			}
			self.notice = library::tr(
				"場所が変わったため選択を引き継ぎません",
				"Location changed. Selection was not transferred",
			)
			.into();
			return false;
		}
		let moved = |n: Id| new.t.resolve_subpath(&old.path(n));
		let nearest = |n: Id| {
			let mut at = n;
			while at.is_some() {
				if let Some(found) = moved(at) {
					return found;
				}
				at = old.t.parent[at.0 as usize];
			}
			Id(0)
		};
		let (tab, sort, desc) = (self.active_tab, self.sort, self.desc);
		let many: HashSet<_> = self.selection.many.iter().copied().filter_map(moved).collect();
		let selected = if many.is_empty() {
			self.selected.map(nearest)
		} else {
			self.selected.and_then(moved).or_else(|| many.iter().copied().min_by_key(|id| id.0))
		};
		let row = self.offset;
		let expanded: HashSet<Id> = self.expanded.iter().copied().filter_map(moved).collect();
		let scopes: HashMap<Id, usize> = self
			.insight_scope_choice
			.iter()
			.filter_map(|(&n, &choice)| Some((moved(n)?, choice)))
			.collect();
		let insight = self
			.selected_insight
			.and_then(|i| old.insights.get(i))
			.and_then(|i| new.insights.iter().position(|o| o.rule_id == i.rule_id && o.path == i.path));
		let growth = self.disc.shows_growth();
		let offset = self.insights_offset;
		let disc_root = nearest(self.disc.root());
		let disc_picked = self.disc.picked().and_then(moved);
		let mut basket = CleanupBasket::new();
		let mut dropped = 0_usize;
		for item in self.basket.items().iter().chain(self.basket.mcp_proposals()) {
			let kept = moved(item.node).is_some_and(|node| {
				let (i, j) = (item.node.0 as usize, node.0 as usize);
				if old.dir(item.node) != new.dir(node)
					|| (!new.dir(node)
						&& (old.t.logical_bytes[i] != new.t.logical_bytes[j]
							|| old.t.mtime_unix_secs[i] != new.t.mtime_unix_secs[j]
							|| (old.t.stamp[i] != 0 && new.t.stamp[j] != 0 && old.t.stamp[i] != new.t.stamp[j])))
				{
					return false;
				}
				let candidate = StagedCandidate {
					node,
					reclaimable_bytes: match item.action {
						// Which versions are old is looked up again later; until then the amount stays as it was shown.
						PlannedAction::RemoveOldBuilds => item.reclaimable_bytes.min(new.t.allocated_bytes[node.0 as usize]),
						_ => new.removable(node),
					},
					..item.clone()
				};
				// An adopted suggestion was accepted by the user already.
				let adopted = !self.basket.mcp_proposals().contains(item);
				basket.stage(&new.t, candidate).is_ok() && (!item.proposed_by_mcp || !adopted || basket.adopt_mcp_proposal(node))
			});
			dropped += usize::from(!kept);
		}

		let tabs = self.files.remap_tabs(&old, &new);
		let pins = self.desk.pins.iter().copied().filter_map(moved).collect();
		self.open_tree(new.clone(), secs);
		self.desk.pins = pins;
		self.files.restore_tabs(tabs);
		self.basket = basket;
		self.insight_scope_choice = scopes;
		self.active_tab = tab;
		self.selected_insight = insight;
		self.insights_offset = offset;
		(self.sort, self.desc) = (sort, desc);
		self.expanded = expanded;
		self.selected = selected;
		self.show_listing(Listing::Folders);
		if many.len() > 1 {
			let mut visible = HashSet::new();
			visible.extend(self.rows.iter().copied().filter(|n| many.contains(n)));
			if visible.len() > 1 {
				self.selection.many = visible;
			}
		}
		self.offset = row;
		self.disc.open(disc_root);
		if let Some(n) = disc_picked {
			self.disc.pick(n);
		}
		self.refresh_basket_visuals();
		if dropped > 0 {
			self.notice = i18n::fmt(Msg::RefreshDroppedFmt, &[("n", &dropped.to_string())]);
		}
		growth && !self.records.is_empty()
	}

	fn living_record(&mut self, index: usize) -> Option<Record> {
		let wanted = self.records.get(index)?.clone();
		if wanted.path.exists() {
			return Some(wanted);
		}
		self.records.retain(|r| r.path.exists());
		self.notice = library::tr("選んだ時点の記録は残っていません", "The selected record is no longer available").into();
		None
	}

	fn compare_with_record(&mut self, index: usize, bus: &EventLoopProxy<Answer>) {
		let (Some(d), Some(record)) = (self.data.clone(), self.living_record(index)) else {
			return;
		};
		let label = i18n::msg(Msg::GrowthLoading).to_owned();
		self.start(bus, label, move |m| {
			let old = data::load(&record.path, m)?;
			if let Some(id) = d.source_id {
				places::verify(Path::new(&d.t.root_path), id)?;
			}
			Ok(Output::Compared(Arc::new(d.with_earlier(&old, m)?)))
		});
	}

	fn copy_wsl_inspect_cmd(&mut self, id: Id) {
		let Some(d) = &self.data else {
			return;
		};
		let raw = d.path(id);
		let guest = split_virtual_guest_path(&raw).map_or_else(|| "/".to_owned(), |(_, g)| g);
		let escaped = guest.replace('\'', "'\\''");
		// Without a name, the command would look into the default distribution instead.
		let owner = resolve_vhdx_host_path(&raw, &d.t.root_path)
			.ok_or_else(|| raw.clone())
			.and_then(|disk| resolve_wsl_distro_for_vhdx(&disk));
		let distro = match owner {
			Ok(name) => name,
			Err(e) => {
				self.notice = e;
				return;
			}
		};
		let cmd = format!("wsl -d \"{distro}\" -- sh -lc 'cd '\''{escaped}'\'' && pwd && du -sh .'");
		self.notice = match arboard::Clipboard::new().and_then(|mut c| c.set_text(cmd.clone())) {
			Ok(()) => i18n::fmt(Msg::NoticeCopiedWslCmdFmt, &[("cmd", &cmd)]),
			Err(e) => e.to_string(),
		};
	}

	fn copy_vhdx_compact_cmd(&mut self, id: Id) {
		let Some(d) = &self.data else {
			return;
		};
		let raw = d.path(id);
		let vhdx_path = raw
			.strip_suffix(r"\[vhdx-unreclaimed-slack]")
			.or_else(|| raw.strip_suffix("/[vhdx-unreclaimed-slack]"))
			.unwrap_or(&raw);
		let stop = resolve_wsl_distro_for_vhdx(Path::new(vhdx_path))
			.map_or_else(|_| String::new(), |name| format!("wsl --terminate \"{name}\"\n"));
		let quoted = vhdx_path.replace('\'', "''");
		let cmd = format!(
			"# Run in an elevated PowerShell. The disk is free about a minute after the last WSL distribution has ended.\n{stop}Optimize-VHD -Path '{quoted}' -Mode Full"
		);
		self.notice = match arboard::Clipboard::new().and_then(|mut c| c.set_text(cmd)) {
			Ok(()) => i18n::msg(Msg::NoticeCopiedVhdxCmd).into(),
			Err(e) => e.to_string(),
		};
	}

	fn act(&mut self, a: Action, bus: &EventLoopProxy<Answer>) {
		use Action::{
			AddAllSafeToBasket, AdoptMcp, AskCompactVhdx, AskEmptyRecycleBin, AskRelease, AskRelief, Back, Cancel, ClearBasket, Close,
			CloseContextMenu, CloseOverlay, Compare, CompareRecord, ConfirmCompactVhdx, ConfirmEmptyRecycleBin, ConfirmExecClean,
			ConfirmRelease, ConfirmRelief, Copy, CopyHiberfilOffCmd, CopyVhdxCompactCmd, CopyWslInspectCmd, DirectDeleteSingle, DiscGrowth,
			DiscList, DiscOpen, DiscPick, DiscReview, DiscUp, DismissMcp, DismissReport, EditArchiveDest, ExportMarkdown, ExportScript,
			Find, HurryRefresh, JumpToNode, Lang, LaunchQuick, LaunchVolume, List, ListMenu, Load, Open, OpenHistoryDetailLog, OpenSteam,
			OpenWindowsStorageSettings, PickInsightScope, RestoreHeld, RevealHeld, RevealNodeOs, Row, Save, Scan, SelectHistory,
			SelectInsight, SetDeleteDefault, SetDeleteMethod, SetTheme, SetVisualTier, ShowBasket, ShowCustody, ShowDisk, ShowFresh,
			ShowHistory, ShowInsights, ShowLocations, ShowSettings, Sort, StageArchive, StageArchiveInsight, StageWhole, StopRefresh,
			Submit, Toggle, ToggleAutoShrinkVhdx, ToggleCheck, ToggleCheckInsight, ToggleExcludeDotDirs, ToggleFastDriveScan,
			ToggleKeepRecords, Track, Unpm, Unstage, Up,
		};
		self.notice.clear();
		if self.job.is_some() && !matches!(a, Cancel | StopRefresh | SetTheme(_) | SetVisualTier(_) | Lang) {
			self.notice = i18n::msg(Msg::JobBusyWait).into();
			return;
		}
		let changes_disk = matches!(
			a,
			ConfirmExecClean | ConfirmEmptyRecycleBin | ConfirmCompactVhdx(_) | ConfirmRelease(_) | ConfirmRelief | RestoreHeld(_)
		);
		if !matches!(a, Action::Places(_) | Action::RunCommand(_) | Submit) {
			self.places.dismiss();
		}
		if matches!(
			a,
			ConfirmExecClean
				| ConfirmCompactVhdx(_)
				| ConfirmRelief
				| Open(_)
				| DirectDeleteSingle(_)
				| RevealNodeOs(_)
				| Action::RefreshSelection
				| Action::Files(_)
		) && let Some(d) = &self.data
			&& let Some(id) = d.source_id
			&& let Err(e) = places::verify(Path::new(&d.t.root_path), id)
		{
			self.notice = e;
			return;
		}
		if changes_disk {
			if self.refresh.is_some() {
				self.notice = i18n::msg(Msg::RefreshBusyWait).into();
				return;
			}
			// It would describe the disk as it was before this change.
			self.fresh = None;
		}
		if !matches!(a, CloseContextMenu) {
			self.context_menu = None;
		}
		match a {
			#[cfg(windows)]
			Action::RefreshNtfs => self.refresh_ntfs(bus),
			Action::RefreshSelection => self.refresh_branch(bus),
			Action::Commands => self.open_commands(),
			Action::Places(op) => self.place_action(op, bus),
			Action::Rules => self.rules_list(None),
			Action::ReviewRule(i) => self.rules_list(Some(i)),
			Action::RemoveRule(i) => self.remove_rule(i),
			Action::RunCommand(i) => self.run_command(Some(i), bus),
			Action::Pin(n) => {
				if self.desk.pins.contains(&n) {
					self.desk.pins.retain(|&id| id != n);
				} else {
					self.desk.pins.push(n);
				}
				self.open_commands();
			}
			Action::Protect(id, next) => {
				let Some(d) = self.data.clone() else {
					return;
				};
				if d.t.is_virtual_guest_node(id) {
					return;
				}
				let raw = d.path(id);
				let path = Path::new(&raw);
				match unstorage_core::protection::Protection::set(path, d.protection.exact(path), next) {
					Ok(_) => {
						self.unstage_overlapping(&d, id);
						self.data = Some(d.with_recomputed_insights(self.exclude_dot_dirs));
						self.selected_insight = None;
						self.insights_offset = 0;
						self.refresh_basket_visuals();
						self.notice = library::tr(
							"保護設定を保存し、重なる予定を解除しました",
							"Protection saved. Overlapping plans cleared.",
						)
						.into();
					}
					Err(e) => self.notice = format!("{} · {e}", library::tr("保護を変更できません", "Cannot change protection")),
				}
			}
			Action::Purpose(goal) => {
				if self.data.is_none() {
					self.purpose = if self.purpose == Some(goal) { None } else { Some(goal) };
				} else {
					self.modal = ModalKind::None;
					match goal {
						0 => self.act(Action::ShowInsights, bus),
						1 => {
							self.act(Action::ShowDisk, bus);
							if self.records.is_empty() && self.data.as_ref().is_none_or(|d| d.earlier.is_none()) {
								self.notice = if i18n::is_ja() {
									"比較する前回の記録がありません"
								} else {
									"No earlier scan to compare"
								}
								.into();
							} else {
								self.act(Action::DiscGrowth(true), bus);
							}
						}
						2..=4 => {
							let mode = if goal == 4 {
								library::Mode::Environments
							} else {
								library::Mode::Folder
							};
							if goal == 3 {
								self.files.compare_on_open = true;
							}
							self.file_action(library::Cmd::Open(Id(0), mode), bus);
						}
						_ => {}
					}
				}
			}
			Action::Files(cmd) => self.file_action(cmd, bus),
			Back if self.browsing() => self.file_action(library::Cmd::Prev, bus),
			Up if self.browsing() => self.file_action(library::Cmd::Up, bus),
			Open(n) if self.browsing() => {
				if self.data.as_ref().is_some_and(|d| d.dir(n)) {
					self.file_action(library::Cmd::Open(n, library::Mode::Folder), bus);
				} else {
					self.act(Action::RevealNodeOs(n), bus);
				}
			}
			CloseContextMenu => {
				self.context_menu = None;
			}
			ShowLocations => {
				self.editing = None;
				self.input.blur();
				self.launcher = Some(data::discover_launcher_inventory());
				self.launcher_scroll = 0;
				self.modal = if self.modal == ModalKind::Locations && self.data.is_some() {
					ModalKind::None
				} else {
					ModalKind::Locations
				};
			}
			ShowInsights => {
				if self.data.is_none() {
					self.notice = i18n::msg(Msg::NoticeNeedOpenFirst).into();
					return;
				}
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::Suggestions;
			}
			ShowDisk => {
				if self.browsing() {
					self.show_listing(Listing::Folders);
				}
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::Disk;
			}
			DiscPick(id) if self.active_tab == WorkspaceTab::Explorer => self.show_in_folders(id),
			DiscPick(id) => self.disc.pick(id),
			DiscOpen(id) => {
				if let Some(d) = &self.data
					&& d.dir(id)
					&& !d.hidden[id.0 as usize]
					&& d.t.children_of(id).next().is_some()
				{
					if self.active_tab != WorkspaceTab::Disk {
						self.active_tab = WorkspaceTab::Disk;
						self.disc.show_growth(false);
					}
					self.disc.navigate(id);
					self.hover = None;
				}
			}
			DiscUp => {
				if self.active_tab == WorkspaceTab::Explorer {
					let id = self.tree_disc.root();
					if id != Id(0) {
						self.expanded.remove(&id);
						self.show_in_folders(id);
					}
				} else if let Some(d) = &self.data {
					self.disc.up(d);
				}
				self.hover = None;
			}
			DiscReview(id) => self.review_from_disc(id),
			DiscGrowth(on) => {
				let compared = self.data.as_ref().is_some_and(|d| d.earlier.is_some());
				if on && !compared && !self.records.is_empty() {
					self.compare_with_record(0, bus);
				} else {
					self.disc.show_growth(on);
				}
			}
			CompareRecord(index) => self.compare_with_record(index, bus),
			Action::ClearPreviews => {
				self.files.purge();
				self.notice = library::tr("プレビューを解放しました", "Previews cleared").into();
			}
			ToggleFastDriveScan => {
				self.fast_drive_scan = !self.fast_drive_scan;
				self.persist_settings();
			}
			ToggleKeepRecords => {
				self.keep_records = !self.keep_records;
				if !self.keep_records {
					self.places.cancel();
				}
				self.persist_settings();
			}
			DiscList(id) => {
				if self.data.is_some() {
					self.active_tab = WorkspaceTab::Explorer;
					self.show_in_folders(id);
				}
			}
			ShowCustody => {
				self.refresh_custody();
				self.custody_offset = 0;
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::Custody;
			}
			RestoreHeld(index) => self.restore_held(index, None, bus),
			Action::RestoreAs(index) => {
				if let Some(entry) = self.custody.get(index) {
					let initial = entry.original.display().to_string();
					self.editing = Some(a);
					self.set_input_text(&initial);
				}
			}
			Action::Postpone(index, forever) => {
				if let Some(entry) = self.custody.get(index) {
					self.notice = match CustodyStore::for_user()
						.ok_or_else(|| "no custody folder".to_owned())
						.and_then(|s| s.postpone(entry, forever))
					{
						Ok(()) => library::tr("預かり期限を変更しました", "Custody deadline updated").to_owned(),
						Err(e) => e,
					};
					self.refresh_custody();
				}
			}
			RevealHeld(index) => {
				if let Some(entry) = self.custody.get(index)
					&& let Err(e) = unpm::reveal_in_file_manager(&entry.folder().join("payload").to_string_lossy())
				{
					self.notice = e;
				}
			}
			AskRelease(index) => self.modal = ModalKind::ConfirmRelease(index),
			ConfirmRelease(index) => {
				self.modal = ModalKind::None;
				self.release_held(index, bus);
			}
			AskRelief => {
				self.relief.show_from_top();
				self.modal = ModalKind::ConfirmRelief;
			}
			ConfirmRelief => {
				self.modal = ModalKind::None;
				self.run_relief(bus);
			}
			ShowHistory => {
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::History;
				if self.selected_history.is_none() && !self.history_logs.is_empty() {
					self.selected_history = Some(0);
				}
			}
			ShowSettings => {
				self.local_usage = super::persistence::local_usage();
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::Settings;
			}
			CloseOverlay => {
				self.planner = planner::Review::default();
				if self.modal != ModalKind::None {
					self.modal = ModalKind::None;
				} else if self.active_tab == WorkspaceTab::Basket
					|| self.active_tab == WorkspaceTab::Custody
					|| self.active_tab == WorkspaceTab::History
					|| self.active_tab == WorkspaceTab::Settings
				{
					self.active_tab = WorkspaceTab::Disk;
				} else if self.active_tab == WorkspaceTab::Disk {
					// Going up is all Esc does here; at the drive it stays put and never closes the window.
					if let Some(d) = self.data.clone() {
						self.disc.up(&d);
					}
				} else {
					self.active_tab = WorkspaceTab::Disk;
				}
			}
			SelectInsight(ins_idx) => {
				self.selected_insight = (self.selected_insight != Some(ins_idx)).then_some(ins_idx);
			}
			PickInsightScope(target, choice) => self.pick_scope(target, choice),
			AddAllSafeToBasket => self.add_all_safe_to_basket(),
			ToggleCheckInsight(ins_idx) => {
				let Some(d) = self.data.clone() else {
					return;
				};
				let Some(ins) = d.insights.get(ins_idx).cloned() else {
					return;
				};
				if !self.insight_can_be_checked(&d, &ins) {
					return;
				}
				let targets = Self::insight_effective_targets(&d, &ins);
				if targets.is_empty() {
					return;
				}
				if targets.len() == 1 && Some(targets[0]) == ins.node {
					self.act(ToggleCheck(targets[0]), bus);
					return;
				}
				let any_checked = targets.iter().any(|&n| self.is_target_or_branch_checked(n));
				if any_checked {
					for n in targets {
						self.unstage_overlapping(&d, n);
					}
					self.notice = i18n::msg(Msg::NoticeUnchecked).into();
				} else {
					for n in targets {
						if !self.can_check_node(&d, n) {
							continue;
						}
						self.unstage_overlapping(&d, n);
						let _ = self.basket.stage(
							&d.t,
							StagedCandidate {
								node: n,
								action: PlannedAction::MoveToTrash,
								reclaimable_bytes: d.removable(n),
								reason: ins.factual_title.clone(),
								proposed_by_mcp: false,
							},
						);
					}
					self.refresh_basket_visuals();
					self.notice = i18n::fmt(Msg::NoticeCheckedFmt, &[("size", &size(self.staged_total_bytes))]);
				}
			}
			StageArchiveInsight(i) => self.stage_archive_insight(i),
			LaunchVolume(idx) => {
				let inv = self.ensure_launcher().clone();
				let ordered = data::ordered_launcher_volumes(&inv.storage);
				if let Some(entry) = ordered.get(idx) {
					let p = entry.entry.path.clone();
					self.launch_path(p, bus);
				}
			}
			LaunchQuick(idx) => {
				let inv = self.ensure_launcher().clone();
				if let Some(q) = inv.quick_folders.get(idx) {
					if self.refresh.is_some() || !self.basket.items().is_empty() {
						self.notice = if i18n::is_ja() {
							"走査を完了し、バスケットを空にしてください"
						} else {
							"Finish scanning and empty the Basket first"
						}
						.into();
						return;
					}
					let p = q.path.clone();
					self.fresh = None;
					self.last_scan = Some(p.clone());
					self.scan_quick_files(p, bus);
				}
			}
			Scan | Load | Save | Compare | Find | EditArchiveDest => {
				if self.data.is_none() && !matches!(a, Scan | Load | EditArchiveDest) {
					self.notice = i18n::msg(Msg::NoticeNeedOpenFirst).into();
					return;
				}
				self.modal = ModalKind::None;
				self.editing = Some(a);
				if a == Find {
					self.find_scope = self.current_scope();
				}
				let initial = match a {
					Find if self.browsing() => self.files.query(),
					Find if self.active_tab == WorkspaceTab::Explorer => self.query.clone(),
					Scan => self.last_scan.as_ref().map_or_else(String::new, |p| p.display().to_string()),
					EditArchiveDest => self.archive_dest.as_ref().map_or_else(String::new, |p| p.display().to_string()),
					_ => String::new(),
				};
				self.set_input_text(&initial);
			}
			List(listing) => {
				if self.active_tab == WorkspaceTab::Disk {
					self.active_tab = WorkspaceTab::Explorer;
					(self.sort, self.desc) = (list::BY_SIZE, true);
					self.selected = None;
					if listing == Listing::Folders {
						self.split = true;
						if let Some(n) = self.disc.picked() {
							self.show_in_folders(n);
							return;
						}
					}
				}
				self.show_listing(listing);
			}
			ListMenu(node) => {
				if let Some((r, _)) = self.hits.iter().find(|(_, action)| *action == a) {
					self.context_menu = Some(ContextMenuState { node, x: r.x, y: r.y });
				}
			}
			Close => {
				self.input.blur();
				self.editing = None;
			}
			Submit => self.submit(bus),
			StopRefresh => {
				self.stop_refresh();
				if let Some(j) = &self.hurry {
					j.m.scan.cancelled.store(true, Relaxed);
				}
			}
			HurryRefresh => {
				if self.can_hurry()
					&& let Some(root) = self.refresh.as_ref().map(|j| PathBuf::from(&j.label))
				{
					self.hurry = Some(self.scan_beside(root, FileTableUse::Require, bus));
				}
			}
			ShowFresh => self.show_fresh(bus),
			Cancel => {
				if let Some(j) = &self.job {
					j.m.scan.cancelled.store(true, Relaxed);
				}
			}
			SetTheme(t) => {
				self.theme = t.min(3);
				self.persist_settings();
			}
			SetVisualTier(t) => {
				self.visual_tier = t.clamp(1, 3);
				self.persist_settings();
			}
			Lang => {
				i18n::cycle();
				self.say_again();
			}
			Unpm => match unpm::launch_bundled_manager() {
				Ok(msg) | Err(msg) => self.notice = msg,
			},
			Toggle(n) => self.toggle(n),
			Back => match self.active_tab {
				WorkspaceTab::Disk => {
					if let Some(d) = self.data.clone() {
						if !self.disc.travel(false) {
							self.disc.up(&d);
						}
						self.hover = None;
					}
				}
				WorkspaceTab::Explorer => self.leave_list(),
				_ => {}
			},
			Open(id) => self.enter_or_expand(id, bus),
			JumpToNode(n) => {
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::Explorer;
				if self.data.is_some() {
					self.show_in_folders(n);
				}
			}
			Row(id) => self.select_row(id, false, false),
			Action::Batch(add) => self.batch(add),
			Action::ClearSelection => {
				self.selection = list::Selection::default();
				self.selected = None;
			}
			Action::ToggleSplit => {
				self.split = !self.split;
				self.persist_settings();
			}
			Action::Map => {
				self.atlas.map = !self.atlas.map;
				self.persist_settings();
			}
			Action::MapDepth => {
				self.atlas.map = true;
				self.atlas.depth = (self.atlas.depth + 1) % 3;
			}
			Action::MapColor => {
				self.atlas.map = true;
				self.atlas.color = (self.atlas.color + 1) % 5;
				self.persist_settings();
			}

			Action::ExpandMap => self.atlas.full = !self.atlas.full,
			Action::Space(cmd) => self.space_command(cmd, bus),
			Action::EditGoal => {
				self.editing = Some(a);
				self.set_input_text(&self.free_goal.map_or_else(String::new, |goal| {
					if goal % (1 << 30) == 0 {
						format!("{} GiB", goal >> 30)
					} else {
						format!("{goal} B")
					}
				}));
			}
			Action::ReviewRemaining => {
				self.active_tab = WorkspaceTab::Explorer;
				self.sort = list::BY_SIZE;
				self.desc = true;
				self.show_listing(Listing::Remaining);
			}
			Action::Breakdown(root, by_kind) => {
				if let Some(d) = self.growth_data().or_else(|| self.data.clone()) {
					self.start(bus, i18n::msg(Msg::Types).into(), move |m| {
						Ok(Output::Groups(breakdown::Summary::build(&d, root, by_kind, m)?))
					});
				}
			}
			Action::SortGroups(col) => {
				self.summary.sort(col);
				self.offset = 0;
			}
			Action::GroupFiles(index) => {
				if let Some(scope) = self.summary.scope(index) {
					self.summary.offset = self.offset;
					self.search_in(bus, scope, String::new(), list::BY_SIZE, true);
				}
			}
			Action::SearchHere(root) => {
				self.find_scope = breakdown::Scope::folder(root);
				self.editing = Some(Find);
				self.set_input_text("");
			}
			Action::Across => self.search_records(bus),
			Action::RecordHit(i) => self.open_hit(i, bus),
			Action::RecordPage(next) => {
				if let Some((_, hits, start)) = &mut self.finder.records {
					if next && *start + 6 < hits.len() {
						*start += 6;
					} else if !next {
						*start = start.saturating_sub(6);
					}
				}
			}
			Action::SearchAll => self.find_scope = breakdown::Scope::default(),
			Action::FilterPreset(key) => self.filter_preset(key),
			Up => {
				self.planner = planner::Review::default();
				if self.modal != ModalKind::None {
					self.modal = ModalKind::None;
					return;
				}
				self.leave_list();
			}
			Copy | Action::CopyDetails | Action::CopyNames => {
				let selected = if self.active_tab == WorkspaceTab::Disk {
					self.disc.picked()
				} else {
					self.selected
				};
				if let (Some(d), Some(id)) = (&self.data, selected) {
					let format_row = |n: Id| match a {
						Action::CopyNames => d.name(n).to_string(),
						Action::CopyDetails => format!("{}\t{}", d.t.allocated_bytes[n.0 as usize], d.path(n)),
						_ => d.path(n),
					};
					let value = if !self.selection.many.is_empty() && self.active_tab == WorkspaceTab::Explorer {
						self.visible_selection()
							.filter(|n| self.selection.many.contains(n))
							.map(format_row)
							.collect::<Vec<_>>()
							.join("\n")
					} else {
						format_row(id)
					};
					self.notice = match arboard::Clipboard::new().and_then(|mut c| c.set_text(value)) {
						Ok(()) => i18n::msg(Msg::NoticeCopiedPath).into(),
						Err(e) => e.to_string(),
					};
				}
			}
			CopyWslInspectCmd(id) => self.copy_wsl_inspect_cmd(id),
			CopyVhdxCompactCmd(id) => self.copy_vhdx_compact_cmd(id),
			CopyHiberfilOffCmd => {
				self.notice = match arboard::Clipboard::new().and_then(|mut c| c.set_text("powercfg /h off")) {
					Ok(()) => i18n::msg(Msg::NoticeCopiedHiberfilCmd).into(),
					Err(e) => e.to_string(),
				};
			}
			OpenWindowsStorageSettings => {
				#[cfg(windows)]
				{
					if let Err(e) = unpm::open_external_uri("ms-settings:storagesense") {
						self.notice = e;
					} else {
						self.notice = i18n::msg(Msg::NoticeOpenedWinStorage).into();
					}
				}
			}
			RevealNodeOs(id) => {
				if let Some(d) = &self.data {
					if d.t.is_virtual_guest_node(id) {
						self.copy_wsl_inspect_cmd(id);
					} else if let Err(e) = unpm::reveal_in_file_manager(&d.path(id)) {
						self.notice = e;
					}
				}
			}
			OpenSteam => {
				if let Err(e) = unpm::open_external_uri("steam://nav/games") {
					self.notice = e;
				}
			}
			ToggleCheck(id) | DirectDeleteSingle(id) => {
				let Some(d) = self.data.clone() else {
					return;
				};
				let caps = self.capabilities(&d, id);
				if caps.can_empty_recycle_bin {
					self.modal = ModalKind::ConfirmEmptyTrash;
					return;
				}
				if caps.is_staged || caps.is_partial {
					if matches!(a, DirectDeleteSingle(_)) {
						self.cached_plan = None;
						self.active_tab = WorkspaceTab::Basket;
						self.basket_offset = 0;
					} else {
						self.unstage_overlapping(&d, id);
						self.notice = i18n::msg(Msg::NoticeUnchecked).into();
					}
				} else if caps.can_stage_delete && self.has_parts_to_tidy(&d, id) {
					self.stage_parts(&d, id);
				} else if caps.can_stage_delete {
					self.stage_whole(&d, id);
				}
			}
			StageWhole(id) => {
				if let Some(d) = self.data.clone()
					&& self.capabilities(&d, id).can_stage_delete
				{
					self.stage_whole(&d, id);
				}
			}
			StageArchive(id) => self.stage_archive(id),
			Unstage(id) => {
				if let Some(d) = self.data.clone() {
					self.last_exec_errors.remove(&id);
					self.unstage_overlapping(&d, id);
					self.notice = i18n::msg(Msg::NoticeUnchecked).into();
				}
			}
			ShowBasket => {
				if self.data.is_none() {
					self.notice = i18n::msg(Msg::NoticeNeedOpenFirst).into();
					return;
				}
				self.cached_plan = None;
				self.modal = ModalKind::None;
				self.active_tab = WorkspaceTab::Basket;
				self.basket_offset = 0;
			}
			SetDeleteMethod(direct) => self.list_direct_delete = Some(direct),
			SetDeleteDefault(direct) => {
				self.list_direct_delete = None;
				self.prefer_direct_delete = direct;
				self.persist_settings();
			}
			ToggleAutoShrinkVhdx => {
				self.auto_compact_vhdx = !self.auto_compact_vhdx;
				self.persist_settings();
			}
			ToggleExcludeDotDirs => {
				self.exclude_dot_dirs = !self.exclude_dot_dirs;
				self.persist_settings();
				if let Some(d) = self.data.clone() {
					self.data = Some(d.with_recomputed_insights(self.exclude_dot_dirs));
					self.selected_insight = None;
					self.insights_offset = 0;
					self.refresh_basket_visuals();
				}
			}
			DismissReport => {
				self.last_report = None;
				if self.phase == AppPhase::ExecutionReport {
					self.phase = AppPhase::Ready;
				}
			}
			SelectHistory(idx) => {
				if idx < self.history_logs.len() {
					self.selected_history = Some(idx);
				}
			}
			OpenHistoryDetailLog(idx) => {
				if let Some(path) = self.history_logs.get(idx).and_then(|e| e.detail_log_path.as_deref()) {
					if let Err(err) = unpm::reveal_in_file_manager(path) {
						self.notice = err;
					}
				} else {
					"Full detail log file is not recorded for this entry.".clone_into(&mut self.notice);
				}
			}
			AskEmptyRecycleBin => {
				if self.data.is_some() {
					self.modal = ModalKind::ConfirmEmptyTrash;
				}
			}
			ConfirmEmptyRecycleBin => self.execute_empty_recycle_bin(bus),
			AskCompactVhdx(id) => {
				if self.data.is_some() {
					self.modal = ModalKind::ConfirmCompactVhdx(id);
				}
			}
			ConfirmCompactVhdx(id) => self.execute_compact_vhdx_now(id, bus),
			AdoptMcp(id) => {
				let _ = self.basket.adopt_mcp_proposal(id);
				self.refresh_basket_visuals();
			}
			DismissMcp(id) => {
				let _ = self.basket.dismiss_mcp_proposal(id);
				self.refresh_basket_visuals();
			}
			ClearBasket => {
				self.basket = CleanupBasket::new();
				self.list_direct_delete = None;
				self.last_exec_errors.clear();
				self.refresh_basket_visuals();
				if self.active_tab == WorkspaceTab::Basket {
					self.active_tab = WorkspaceTab::Suggestions;
				}
			}
			ExportMarkdown => self.export_markdown_file(),
			ExportScript => self.export_safe_script_file(),
			ConfirmExecClean => {
				let direct = self.deletes_directly();
				self.execute_cleanup_batch(bus, self.basket.clone(), direct, self.auto_compact_vhdx);
			}
			Sort(i) => {
				let desc = if self.sort == i { !self.desc } else { i != 0 };
				if self.listing == Listing::Search {
					if let Some(d) = self.growth_data().or_else(|| self.data.clone()) {
						// Keep the existing selection and visible rows intact until the sort succeeds.
						let mut rows = self.rows.clone();
						self.start(bus, i18n::msg(Msg::SortingRows).into(), move |m| {
							m.phase(4, rows.len());
							m.check()?;
							d.order_checked(&mut rows, i, desc, m)?;
							m.check()?;
							Ok(Output::Sorted(rows, i, desc))
						});
					}
				} else {
					(self.sort, self.desc) = (i, desc);
					if matches!(self.listing, Listing::Files | Listing::FilesIn(_)) {
						if let Some(d) = self.growth_data().or_else(|| self.data.clone()) {
							d.order(&mut self.rows, i, desc);
						}
					} else {
						self.refill();
					}
					self.reveal = true;
				}
			}
			Action::Invert => self.invert_visible(),
			Track | Action::ResizeMap => {}
		}
	}

	fn export_markdown_file(&mut self) {
		let Some(d) = &self.data else {
			return;
		};
		let out_path = unique_export_path("unstorage-report", "md");
		match File::create_new(&out_path) {
			Ok(file) => {
				let mut writer = BufWriter::new(file);
				if let Err(e) = export_markdown_report(&d.t, Some(&self.basket), None, ExportFilter::default(), &mut writer) {
					self.notice = e.to_string();
					return;
				}
				let len = out_path.metadata().map_or(0, |m| m.len());
				self.notice = i18n::fmt(
					Msg::NoticeSavedFmt,
					&[("size", &size(len)), ("path", &out_path.display().to_string())],
				);
			}
			Err(e) => self.notice = e.to_string(),
		}
	}

	fn export_safe_script_file(&mut self) {
		let Some(d) = &self.data else {
			return;
		};
		let plan = preflight_cleanup_basket(&d.t, &self.basket, PreflightOptions::default());
		let (ext, script) = if cfg!(windows) {
			("ps1", plan.render_powershell_script(false))
		} else {
			("sh", plan.render_posix_sh_script(false))
		};
		let out_path = unique_export_path("unstorage-cleanup", ext);
		match File::create_new(&out_path) {
			Ok(mut file) => {
				if let Err(e) = file.write_all(script.as_bytes()) {
					self.notice = e.to_string();
					return;
				}
				self.notice = i18n::fmt(
					Msg::NoticeSavedFmt,
					&[("size", &size(script.len() as u64)), ("path", &out_path.display().to_string())],
				);
			}
			Err(e) => self.notice = e.to_string(),
		}
	}

	fn execute_empty_recycle_bin(&mut self, bus: &EventLoopProxy<Answer>) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let recycle_node = Self::recycle_bin_node(&d).map(|(nid, _)| nid);
		let root_path = PathBuf::from(&d.t.root_path);
		let free_before = query_volume_space(&root_path).map(|(_, free)| free);
		let label = i18n::msg(Msg::Cat0Recycle).to_owned();
		self.start_exec(bus, label, move |m| {
			m.phase(8, 1);
			let remaining_bytes = empty_system_recycle_bin(&root_path)?;
			m.done.store(1, Relaxed);
			let new_volume_free = query_volume_space(&root_path).map(|(_, free)| free);
			Ok(Output::RecycleBinEmptied {
				recycle_node,
				remaining_bytes,
				free_before,
				new_volume_free,
			})
		});
	}

	fn execute_compact_vhdx_now(&mut self, id: Id, bus: &EventLoopProxy<Answer>) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let raw_src = d.path(id);
		let Some(vhdx_host) = resolve_vhdx_host_path(&raw_src, &d.t.root_path) else {
			self.notice = "圧縮対象の .vhdx ファイルパスを特定できませんでした".into();
			return;
		};
		let root_path = PathBuf::from(&d.t.root_path);
		let free_before = Self::probe_host_volume(&d.t.root_path).map(|(_, free)| free);
		let label = vhdx_host.display().to_string();
		self.start_exec(bus, label, move |m| {
			m.phase(8, 1);
			let rep = compact_vhdx_file(&vhdx_host)?;
			m.done.store(1, Relaxed);
			let probe_root = if root_path.as_os_str().is_empty() {
				&rep.vhdx_path
			} else {
				&root_path
			};
			let probe_host = resolve_vhdx_host_path(&probe_root.to_string_lossy(), &probe_root.to_string_lossy())
				.unwrap_or_else(|| rep.vhdx_path.clone());
			let new_volume_free = query_volume_space(&probe_host).map(|(_, free)| free);
			Ok(Output::VhdxCompacted {
				target_node: id,
				before_bytes: rep.before_bytes,
				after_bytes: rep.after_bytes,
				reclaimed_bytes: rep.reclaimed_bytes,
				free_before,
				new_volume_free,
			})
		});
	}

	fn execute_cleanup_batch(
		&mut self,
		bus: &EventLoopProxy<Answer>,
		basket_snapshot: CleanupBasket,
		direct_delete: bool,
		auto_shrink_vhdx: bool,
	) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let root_path = PathBuf::from(&d.t.root_path);
		let free_before = Self::probe_host_volume(&d.t.root_path).map(|(_, free)| free);
		let mode = if direct_delete {
			ExecutionMode::ExecuteDirectDelete
		} else {
			ExecutionMode::HoldInCustody
		};
		self.last_exec_errors.clear();
		let label = i18n::msg(Msg::ExecModalTitle).to_owned();
		let checks = self.files.checks.clone();
		let reviewed = self.ensure_validated_plan();
		self.start_exec(bus, label, move |m| {
			checks.verify(&d, &basket_snapshot, m)?;
			let plan = preflight_live_basket(&d.t, &basket_snapshot);
			if plan.items.iter().any(|i| {
				i.is_executable()
					&& i.archive_volume.is_some()
					&& !reviewed.as_ref().is_some_and(|old| {
						old.items
							.iter()
							.any(|p| p.node == i.node && p.action == i.action && p.archive_volume == i.archive_volume && p.is_executable())
					})
			}) {
				return Err(library::tr(
					"退避先が変わりました。再確認してください。",
					"Archive destination changed. Review it again.",
				)
				.to_owned());
			}
			let predicted = recovery::Estimate::executable(&plan).gains(direct_delete).0;
			let sample_paths: Vec<String> = plan
				.items
				.iter()
				.take(12)
				.map(|it| unstorage_core::friendly_display_path(&it.source_path))
				.collect();
			let mut vhdx_jobs: Vec<(Option<Id>, PathBuf)> = Vec::new();
			let non_vhdx_items: Vec<_> = plan
				.items
				.iter()
				.filter(|item| {
					if matches!(item.action, PlannedAction::CompactVhdxSlack) && item.is_executable() {
						if let Some(vhdx_host) = resolve_vhdx_host_path(&item.source_path, &plan.root_path) {
							vhdx_jobs.push((Some(item.node), vhdx_host));
						}
						false
					} else {
						true
					}
				})
				.cloned()
				.collect();

			let total_steps = (non_vhdx_items.len() + usize::from(!vhdx_jobs.is_empty() || auto_shrink_vhdx)).max(1);
			m.phase(8, total_steps);
			let mut ok = 0_usize;
			let mut untouched = 0_usize;
			let mut direct_freed_bytes = 0_u64;
			let mut trash_bytes = 0_u64;
			let mut held_bytes = 0_u64;
			let mut archive_bytes = 0_u64;
			let mut completed_nodes = Vec::new();
			let mut cleared_paths = Vec::new();
			let mut failed_errors: Vec<(Id, String)> = Vec::new();
			let mut log = RunLog::start(current_unix_secs());
			let mut touched_wsl_distros: HashSet<String> = HashSet::new();
			let mut compacted_distros: HashSet<String> = HashSet::new();
			let mut vhdx_before_sum: Option<u64> = None;
			let mut vhdx_after_sum: Option<u64> = None;

			for (idx, item) in non_vhdx_items.iter().enumerate() {
				if m.scan.cancelled.load(Relaxed) {
					let rem = &non_vhdx_items[idx..];
					untouched += rem.len();
					for left in rem {
						failed_errors.push((left.node, i18n::msg(Msg::RunStopped).into()));
						log.push(&ExecutedItemLog {
							status: "cancelled".to_owned(),
							action: "pending".to_owned(),
							path: left.source_path.clone(),
							bytes: 0,
							error: Some("cancelled by user".to_owned()),
						});
					}
					break;
				}
				m.done.store(idx, Relaxed);
				let single_plan = unstorage_core::plan::ValidatedCleanupPlan {
					root_path: plan.root_path.clone(),
					scanned_at_unix_secs: plan.scanned_at_unix_secs,
					items: vec![item.clone()],
					executable_immediate_freed_bytes: 0,
					executable_trash_bytes: 0,
					blocked_item_count: usize::from(!item.is_executable()),
					missing_item_count: 0,
					unconfirmed_mcp_proposal_count: 0,
				};
				log.begin(&item.source_path);
				let sum = execute_cleanup_plan_deferred_trim(&single_plan, &d.t, mode);
				ok += sum.succeeded_count;
				untouched += sum.failed_untouched_count + sum.skipped_blocked_count;
				direct_freed_bytes = direct_freed_bytes.saturating_add(sum.direct_freed_bytes);
				trash_bytes = trash_bytes.saturating_add(sum.trash_moved_bytes);
				held_bytes = held_bytes.saturating_add(sum.held_bytes);
				archive_bytes = archive_bytes.saturating_add(sum.archive_moved_bytes);
				// Among temporary files, only those count that were announced. What was in use had never been part of it.
				let left: usize = idle_temp_parts(&d.t, item.node).map_or_else(
					|| sum.outcomes.iter().map(left_behind).sum(),
					|parts| parts.into_iter().filter(|&n| std::fs::symlink_metadata(d.path(n)).is_ok()).count(),
				);
				if sum.succeeded_count > 0 && left > 0 {
					ok = ok.saturating_sub(1);
					untouched += 1;
				}
				let status = if left > 0 { "partial" } else { "ok" };
				for outcome in sum.outcomes {
					match outcome {
						ItemOutcome::DeletedDirectly {
							source_path,
							freed_bytes,
							locked_skipped_count,
							kept_count,
						} => {
							log.push(&ExecutedItemLog {
								status: status.to_owned(),
								action: "delete_direct".to_owned(),
								path: source_path.to_string_lossy().into_owned(),
								bytes: freed_bytes,
								error: (locked_skipped_count + kept_count > 0)
									.then(|| format!("in use: {locked_skipped_count}, kept: {kept_count}")),
							});
						}
						ItemOutcome::HeldInCustody {
							source_path,
							bytes,
							locked_skipped_count,
							kept_count,
						} => {
							log.push(&ExecutedItemLog {
								status: status.to_owned(),
								action: "hold_custody".to_owned(),
								path: source_path.to_string_lossy().into_owned(),
								bytes,
								error: (locked_skipped_count + kept_count > 0)
									.then(|| format!("in use: {locked_skipped_count}, kept: {kept_count}")),
							});
						}
						ItemOutcome::MovedToTrash {
							source_path,
							bytes,
							kept_count,
							..
						} => {
							log.push(&ExecutedItemLog {
								status: status.to_owned(),
								action: "move_to_trash".to_owned(),
								path: source_path.to_string_lossy().into_owned(),
								bytes,
								error: (kept_count > 0).then(|| format!("kept: {kept_count}")),
							});
						}
						ItemOutcome::MovedToArchive {
							source_path,
							destination_path,
							bytes,
							left_count,
						} => {
							log.push(&ExecutedItemLog {
								status: status.to_owned(),
								action: "move_to_archive".to_owned(),
								path: format!("{} -> {}", source_path.display(), destination_path.display()),
								bytes,
								error: (left_count > 0).then(|| format!("originals left: {left_count}")),
							});
						}
						ItemOutcome::VhdxCompacted {
							vhdx_path,
							reclaimed_bytes,
							..
						} => {
							log.push(&ExecutedItemLog {
								status: "ok".to_owned(),
								action: "compact_vhdx".to_owned(),
								path: vhdx_path.to_string_lossy().into_owned(),
								bytes: reclaimed_bytes,
								error: None,
							});
						}
						ItemOutcome::ManualVhdxCompactionRequired {
							vhdx_path,
							projected_slack_bytes,
						} => {
							log.push(&ExecutedItemLog {
								status: "manual".to_owned(),
								action: "compact_vhdx_manual".to_owned(),
								path: vhdx_path.to_string_lossy().into_owned(),
								bytes: projected_slack_bytes,
								error: None,
							});
						}
						ItemOutcome::DryRunReady {
							source_path,
							projected_bytes,
						} => {
							log.push(&ExecutedItemLog {
								status: "dry_run".to_owned(),
								action: "dry_run".to_owned(),
								path: source_path.to_string_lossy().into_owned(),
								bytes: projected_bytes,
								error: None,
							});
						}
						ItemOutcome::FailedUntouched { source_path, error } => {
							log.push(&ExecutedItemLog {
								status: "failed".to_owned(),
								action: "untouched".to_owned(),
								path: source_path.to_string_lossy().into_owned(),
								bytes: 0,
								error: Some(error.clone()),
							});
							failed_errors.push((item.node, error));
						}
						ItemOutcome::SkippedBlocked { source_path, reason } => {
							log.push(&ExecutedItemLog {
								status: "skipped".to_owned(),
								action: "blocked".to_owned(),
								path: source_path.to_string_lossy().into_owned(),
								bytes: 0,
								error: Some(reason.clone()),
							});
							failed_errors.push((item.node, reason));
						}
					}
				}
				if sum.succeeded_count > 0 {
					if left > 0 {
						failed_errors.push((item.node, i18n::fmt(Msg::PartlyLeftFmt, &[("n", &left.to_string())])));
					} else {
						if cleared_paths.len() < 256
							&& !d.t.is_virtual_guest_node(item.node)
							&& std::fs::symlink_metadata(&item.source_path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
						{
							cleared_paths.push(item.source_path.clone());
						}
						completed_nodes.push(item.node);
					}
					if let Some((vhdx_host, _)) = parse_wsl_virtual_target(&item.source_path, &plan.root_path) {
						if direct_delete && let Ok(distro) = resolve_wsl_distro_for_vhdx(&vhdx_host) {
							touched_wsl_distros.insert(distro);
						}
						if auto_shrink_vhdx {
							vhdx_jobs.push((None, vhdx_host));
						}
					}
				}
				m.done.store(idx + 1, Relaxed);
			}

			if m.scan.cancelled.load(Relaxed) {
				for (node, host) in &vhdx_jobs {
					if let Some(id) = node {
						untouched += 1;
						failed_errors.push((*id, i18n::msg(Msg::RunStopped).into()));
						log.push(&ExecutedItemLog {
							status: "cancelled".into(),
							action: "compact_vhdx".into(),
							path: host.to_string_lossy().into_owned(),
							bytes: 0,
							error: Some("cancelled by user".into()),
						});
					}
				}
			} else if !vhdx_jobs.is_empty() {
				let mut seen_vhdx: HashSet<String> = HashSet::new();
				for (opt_node, vhdx_host) in vhdx_jobs {
					let key = vhdx_host.to_string_lossy().to_ascii_lowercase();
					if seen_vhdx.insert(key) {
						log.begin(&vhdx_host.to_string_lossy());
						match compact_vhdx_file(&vhdx_host) {
							Ok(rep) => {
								if let Some(d_name) = rep.distro {
									compacted_distros.insert(d_name);
								}
								vhdx_before_sum = Some(vhdx_before_sum.unwrap_or(0).saturating_add(rep.before_bytes));
								vhdx_after_sum = Some(vhdx_after_sum.unwrap_or(0).saturating_add(rep.after_bytes));
								log.push(&ExecutedItemLog {
									status: "ok".to_owned(),
									action: "compact_vhdx".to_owned(),
									path: vhdx_host.to_string_lossy().into_owned(),
									bytes: rep.reclaimed_bytes,
									error: None,
								});
								if opt_node.is_some() {
									ok += 1;
									direct_freed_bytes = direct_freed_bytes.saturating_add(rep.reclaimed_bytes);
								}
								if let Some(nid) = opt_node {
									completed_nodes.push(nid);
								}
								for idx_n in 0..d.t.len() {
									let nid = Id(idx_n as u32);
									if Self::is_vhdx_slack_node(&d, nid)
										&& resolve_vhdx_host_path(&d.t.node_path(nid), &d.t.root_path)
											.is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&vhdx_host.to_string_lossy()))
									{
										completed_nodes.push(nid);
									}
								}
							}
							Err(err) if opt_node.is_none() => {
								log.push(&ExecutedItemLog {
									status: "skipped".to_owned(),
									action: "compact_vhdx_auto".to_owned(),
									path: vhdx_host.to_string_lossy().into_owned(),
									bytes: 0,
									error: Some(err),
								});
							}
							Err(err) => {
								log.push(&ExecutedItemLog {
									status: "failed".to_owned(),
									action: "compact_vhdx".to_owned(),
									path: vhdx_host.to_string_lossy().into_owned(),
									bytes: 0,
									error: Some(err.clone()),
								});
								untouched += 1;
								if let Some(nid) = opt_node {
									failed_errors.push((nid, err));
								}
							}
						}
					} else if let Some(nid) = opt_node {
						ok += 1;
						completed_nodes.push(nid);
					}
				}
				m.done.store(total_steps, Relaxed);
			}

			// Run `fstrim /` ONCE per unique WSL2 distro whose files were deleted without a full VHDX compaction.
			for distro in touched_wsl_distros {
				if !compacted_distros.contains(&distro) {
					trim_wsl_distro(&distro);
				}
			}

			let probe_host = resolve_vhdx_host_path(&d.t.root_path, &d.t.root_path).unwrap_or_else(|| root_path.clone());
			let new_volume_free = query_volume_space(&probe_host).map(|(_, free)| free);
			Ok(Output::Executed {
				ok,
				untouched,
				direct_freed_bytes,
				trash_bytes,
				held_bytes,
				archive_bytes,
				completed_nodes,
				failed_errors,
				free_before,
				new_volume_free,
				vhdx_before: vhdx_before_sum,
				vhdx_after: vhdx_after_sum,
				predicted,
				cleared_paths,
				sample_paths,
				detail_log_path: log.finish(),
			})
		});
	}

	fn pointer_action(&mut self, a: Action, x: f32, y: f32) -> Action {
		let last = self.click.take();
		if let Action::Row(n) | Action::DiscPick(n) = a {
			if let Some((id, time, px, py)) = last
				&& id == n
				&& time.elapsed().as_millis() <= 450
				&& (x - px).abs() <= 5.
				&& (y - py).abs() <= 5.
			{
				return if matches!(a, Action::DiscPick(_)) && self.active_tab == WorkspaceTab::Disk {
					Action::DiscOpen(n)
				} else {
					Action::Open(n)
				};
			}
			self.click = Some((n, Instant::now(), x, y));
		}
		a
	}

	fn enter_or_expand(&mut self, n: Id, bus: &EventLoopProxy<Answer>) {
		let Some(d) = self.data.clone() else {
			return;
		};
		self.hover = None;
		if d.dir(n) && self.listing == Listing::Folders {
			self.toggle(n);
		} else if d.is_unexpanded_vhdx(n) {
			let vhdx_path = PathBuf::from(d.path(n));
			let label = vhdx_path.display().to_string();
			let earlier_unix = d.earlier;
			let before_clone = d.before.clone();
			let vanished_clone = d.vanished.clone();
			let compared_clone = d.compared.clone();
			let exclude_dot_dirs = self.exclude_dot_dirs;
			self.start(bus, label, move |m| {
				m.phase(7, 1);
				let mut cloned = (*d.t).clone();
				expand_vhdx_node_in_tree(&mut cloned, n, &vhdx_path, None).map_err(|e| e.to_string())?;
				let mut next_data = Data::new_with_options(Arc::new(cloned), None, m, exclude_dot_dirs)?;
				next_data.source_id = d.source_id;
				if let Some(ts) = earlier_unix {
					next_data.earlier = Some(ts);
					next_data.before = before_clone;
					next_data.before.resize(next_data.t.len(), 0);
					next_data.vanished = vanished_clone;
					next_data.removed = d.removed.clone();
					next_data.compared = compared_clone.map(|mut sizes| {
						sizes.extend_from_slice(&next_data.t.allocated_bytes[sizes.len()..]);
						sizes
					});
				}
				Ok(Output::ExpandedVhdx(Arc::new(next_data), n))
			});
		} else if self.listing != Listing::Folders {
			self.show_in_folders(n);
		}
	}
}

fn scan_target(p: &Path, m: &Meter, file_table: FileTableUse, exclude_dot_dirs: bool, keep_record: bool) -> Result<Arc<Data>, String> {
	#[cfg(windows)]
	let cursor = unstorage_scan::usn::Cursor::begin(p).ok();
	let source_id = unstorage_scan::organize::folder_identity(p).ok();
	let t = Arc::new(data::open_any_target(p, m, file_table)?);
	if let Some(id) = source_id {
		places::verify(p, id)?;
	}
	let mut data = Data::new_with_options(t.clone(), None, m, exclude_dot_dirs)?;
	data.source_id = source_id;
	#[cfg(windows)]
	let data = Data { cursor, ..data };
	if keep_record
		&& let Some(id) = source_id
		&& let Some(store) = RecordStore::for_user().map(|s| s.bound(id))
	{
		// The result is shown right away. A failed record only means there is nothing to compare with later.
		std::thread::spawn(move || {
			if let Err(e) = store.keep(&t) {
				eprintln!("{}: {e}", library::tr("自動記録を保存できません", "Automatic record failed"));
			}
		});
	}
	Ok(Arc::new(data))
}

fn old_builds_below(d: &Data, target: Id) -> OldBuilds {
	let mut out = OldBuilds::default();
	for profile in analyze_cargo_output(&d.t, target).profiles {
		let Some(build) = d.t.children_of(profile.node).find(|&n| d.t.node_name(n) == "build") else {
			continue;
		};
		// Folders of an older Cargo, or notes nobody can read: there is simply nothing to offer.
		let Ok(old) = find_old_builds(Path::new(&d.path(build))) else {
			continue;
		};
		let names: HashSet<(&str, &str)> = old
			.iter()
			.filter_map(|p| Some((p.parent()?.file_name()?.to_str()?, p.file_name()?.to_str()?)))
			.collect();
		let sizes: Vec<u64> =
			d.t.children_of(build)
				.flat_map(|package| d.t.children_of(package).map(move |version| (package, version)))
				.filter(|&(package, version)| names.contains(&(d.t.node_name(package), d.t.node_name(version))))
				.map(|(_, version)| d.t.allocated_bytes[version.0 as usize])
				.collect();
		if !sizes.is_empty() {
			out.folders.push((build, sizes.iter().sum(), sizes.len()));
		}
	}
	out
}

/// The newest record from at least half a day before `now`, so that one task does not stand for the trend; otherwise
/// the oldest one. `records` are newest first.
fn cause_record(records: &[Record], now: i64) -> Option<usize> {
	records
		.iter()
		.position(|r| now - r.scanned_at >= 12 * 3600)
		.or_else(|| records.len().checked_sub(1))
}

fn find_cause(d: &Data, old: &ArenaTree, record: usize, m: &Meter) -> Option<(Arc<Data>, Option<Cause>)> {
	let compared = Arc::new(d.with_earlier(old, m).ok()?);
	let cause = growth::main_spot(&compared).map(|top| Cause {
		name: disc::spot_label(&compared, top.node),
		grown: top.grown,
		age_secs: d.t.scanned_at_unix_secs - old.scanned_at_unix_secs,
		record,
	});
	Some((compared, cause))
}

fn current_unix_secs() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn unique_export_path(prefix: &str, ext: &str) -> PathBuf {
	let ts = current_unix_secs();
	let base_dir = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
	for seq in 0..1000_u32 {
		let file_name = if seq == 0 {
			format!("{prefix}-{ts}.{ext}")
		} else {
			format!("{prefix}-{ts}-{seq}.{ext}")
		};
		let candidate = base_dir.join(file_name);
		if !candidate.exists() {
			return candidate;
		}
	}
	base_dir.join(format!("{prefix}-{ts}-fallback.{ext}"))
}

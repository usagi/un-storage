//! Cross-platform parallel filesystem scanner and WSL2 `.vhdx` / `ext4` virtual-disk slack analyzer.
//!
//! Architecture:
//! - Multi-threaded work queue (`std::thread::scope`) enumerates directories concurrently with zero lock
//!   contention on [`ArenaTree`] or [`unstorage_core::SegmentPool`].
//! - Monotonic directory tickets (`parent_ticket < child_ticket`) guarantee strict topological `parent < child`
//!   ordering when assembling the [`ArenaTree`], enabling single-pass bottom-up rollup and sibling-manifest
//!   semantic classification (`Cargo.toml` + `target/`, `package.json` + `node_modules/`, etc.).
//! - Platform-aware `MetadataExt` handling (100% `#![forbid(unsafe_code)]`):
//!   - **Windows**: reads `WIN32_FIND_DATAW` cached on `DirEntry::metadata()` without extra per-file open calls;
//!     distinguishes reparse points (junctions/symlinks), `OneDrive` / Cloud Files unmaterialized placeholders
//!     (`allocated_bytes = 0`), and sparse files.
//!   - **Unix / GNU/Linux**: uses `blocks() * 512` for exact sparse physical allocation, deduplicates hardlinks
//!     (`nlink() > 1`) via `(dev, ino)`, and respects `--one-file-system` device boundaries.

#[cfg(unix)]
use std::collections::HashSet;
use std::collections::VecDeque;
use std::fs::{self, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use unstorage_core::{ArenaTree, ColdDataPolicy, NameKind, NodeFlags, NodeId, ReclaimCategory};

mod archive;
mod crew;
pub mod custody;
mod disposal;
pub mod executor;
pub mod ext4;
#[cfg(windows)]
mod fast;
#[cfg(any(windows, test))]
mod mft;
mod old_builds;
mod scanned;
pub mod steam;
pub mod vhdx;
mod vhdx_log;
pub mod volumes;
pub mod wsl;

pub use custody::{CUSTODY_DAYS, CustodyEntry, CustodyStore, HoldReport, ReleaseReport};
pub use executor::{
	ExecutionMode, ExecutionSummary, ItemOutcome, PreflightOptions, RemovalReport, VhdxCompactOutcome, compact_vhdx_file,
	delete_path_directly_guarded, empty_system_recycle_bin, execute_cleanup_plan, execute_cleanup_plan_deferred_trim,
	measure_recycle_bin_bytes, move_path_to_archive, move_path_to_system_trash, parse_wsl_virtual_target, preflight_cleanup_basket,
	resolve_vhdx_host_path, resolve_wsl_distro_for_vhdx, trim_wsl_distro, validate_wsl_guest_delete_path,
};
pub use ext4::{Ext4Error, Ext4SuperblockInfo};
pub use old_builds::find_old_builds;
pub use scanned::Scanned;
pub use steam::{SteamGameAdvice, SteamPlayState, discover_steam_games, parse_appmanifest_acf};
pub use vhdx::{VhdxError, VhdxGeometry, VhdxImage};
pub use volumes::{
	DetailedStorageEntry, SystemStorageEntry, SystemStorageReport, SystemTargetKind, VolumeBackingKind, discover_system_storage,
	discover_system_storage_report, query_volume_identity, query_volume_space,
};
pub use wsl::{
	DiscoveredVhdx, VhdxInspectError, VhdxInspectionMode, VhdxInspectionReport, discover_wsl_vhdx_files, expand_vhdx_node_in_tree,
	inspect_vhdx, inspect_vhdx_slack_fast,
};

/// Magic signature at offset 0 of a Microsoft VHDX File Type Identifier (`"vhdxfile"`).
pub const VHDX_FILE_SIGNATURE: &[u8; 8] = b"vhdxfile";

/// Summary of an inspected WSL2 / Hyper-V `.vhdx` virtual disk file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VhdxSlackSummary {
	pub host_allocated_bytes: u64,
	pub guest_used_bytes: Option<u64>,
	pub has_valid_vhdx_signature: bool,
}

impl VhdxSlackSummary {
	/// Reclaimable slack bytes on the host filesystem if `guest_used_bytes` is known.
	#[must_use]
	pub fn reclaimable_slack_bytes(&self) -> Option<u64> {
		self.guest_used_bytes.map(|used| self.host_allocated_bytes.saturating_sub(used))
	}
}

/// Checks whether the first 8 bytes of `reader` match the `"vhdxfile"` VHDX specification signature.
#[must_use]
pub fn has_vhdx_magic<R: Read>(mut reader: R) -> bool {
	let mut buf = [0_u8; 8];
	reader.read_exact(&mut buf).is_ok() && &buf == VHDX_FILE_SIGNATURE
}

#[cfg(windows)]
pub use fast::{FILE_TABLE_COMMAND, serve_file_table};

/// Whether a whole NTFS drive may be scanned from its file table, which is much faster but needs administrator rights.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileTableUse {
	Never,
	/// Only when the program already has the rights.
	#[default]
	WhenAllowed,
	/// Also when this computer is set up to grant the rights without a dialog. Never makes one appear.
	WithoutAsking,
	/// Show the Windows approval dialog when needed. Declining it falls back to walking the directories.
	AskForApproval,
	/// Like [`Self::AskForApproval`], but fails instead of walking the directories.
	Require,
}

/// Whether `root` is a whole drive whose file table could be read, given an NTFS drive and administrator rights.
#[must_use]
pub fn may_have_file_table(root: &str) -> bool {
	#[cfg(windows)]
	return fast::drive_letter(root).is_some();
	#[cfg(not(windows))]
	{
		let _ = root;
		false
	}
}

/// What a scan is doing at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStage {
	WalkingDirectories,
	WaitingForApproval,
	ReadingFileTable,
}

/// Options controlling parallel directory traversal and semantic post-processing.
#[derive(Debug, Clone)]
pub struct ScanOptions {
	/// Worker thread count (`0` = automatic based on `available_parallelism`, capped to `1..=16`).
	pub threads: usize,
	/// Stay on the same filesystem / device ID as the scan root (default: `true` on Unix).
	pub one_file_system: bool,
	/// Deduplicate multi-hardlink files (`nlink > 1`) on Unix so shared blobs are counted once.
	pub deduplicate_hardlinks: bool,
	/// Transparently expand `.vhdx` (`ext4`) virtual disks inline into `[rootfs]` + `[vhdx-unreclaimed-slack]`.
	pub expand_vhdx: bool,
	pub file_table: FileTableUse,
	/// Policy for tagging large untouched files as `ColdArchiveCandidate`.
	pub cold_policy: ColdDataPolicy,
}

impl Default for ScanOptions {
	fn default() -> Self {
		Self {
			threads: 0,
			one_file_system: true,
			deduplicate_hardlinks: true,
			expand_vhdx: false,
			file_table: FileTableUse::default(),
			cold_policy: ColdDataPolicy::default(),
		}
	}
}

/// Completed scan result bundling the [`ArenaTree`] with performance telemetry.
#[derive(Debug)]
pub struct ScanReport {
	pub tree: ArenaTree,
	pub elapsed_ms: u128,
	pub directories_scanned: usize,
	pub access_denied_count: usize,
	pub cloud_placeholder_count: usize,
	pub hardlink_deduped_count: usize,
	/// The drive was read from its file table instead of directory by directory.
	pub from_file_table: bool,
	/// Why the file table could not be used although it was asked for.
	pub file_table_error: Option<String>,
}

/// High-speed parallel directory scanner returning an [`ArenaTree`] and telemetry [`ScanReport`].
///
/// # Errors
/// Returns `std::io::Error` if the root path metadata cannot be read.
pub fn scan_directory_with_options(root: &Path, options: &ScanOptions) -> std::io::Result<ScanReport> {
	scan_with_progress(root, options, &ScanProgress::default())
}

/// Counters for one scan. The number of directories discovered can grow until enumeration ends.
#[derive(Default)]
pub struct ScanProgress {
	pub folders: AtomicUsize,
	pub pending: AtomicUsize,
	pub provisional_bytes: std::sync::atomic::AtomicU64,
	pub entries: AtomicUsize,
	pub denied: AtomicUsize,
	pub assembled: AtomicUsize,
	pub assembling: AtomicBool,
	pub cancelled: AtomicBool,
	stage: AtomicU8,
}
impl ScanProgress {
	#[must_use]
	pub fn stage(&self) -> ScanStage {
		match self.stage.load(Ordering::Relaxed) {
			1 => ScanStage::WaitingForApproval,
			2 => ScanStage::ReadingFileTable,
			_ => ScanStage::WalkingDirectories,
		}
	}

	#[cfg(windows)]
	fn set_stage(&self, stage: ScanStage) {
		let raw = match stage {
			ScanStage::WalkingDirectories => 0,
			ScanStage::WaitingForApproval => 1,
			ScanStage::ReadingFileTable => 2,
		};
		self.stage.store(raw, Ordering::Relaxed);
	}

	fn check(&self) -> std::io::Result<()> {
		if self.cancelled.load(Ordering::Relaxed) {
			Err(std::io::ErrorKind::Interrupted.into())
		} else {
			Ok(())
		}
	}
}
/// Scan with cooperative cancellation. Partial trees are never returned as complete.
/// # Errors
/// Returns root metadata errors or Interrupted on cancellation.
pub fn scan_with_progress(root: &Path, options: &ScanOptions, progress: &ScanProgress) -> std::io::Result<ScanReport> {
	progress.check()?;
	let started = Instant::now();
	let root_meta = fs::symlink_metadata(root)?;
	let now_unix = current_unix_secs();

	let canonical_display = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
	let display_root = strip_windows_verbatim_prefix(&canonical_display.to_string_lossy());
	let root_name_opt = root.file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty());

	let root_mtime = extract_mtime_secs(&root_meta);
	let root_is_reparse_or_link = is_reparse_or_symlink(&root_meta);

	if !root_meta.is_dir() || root_is_reparse_or_link {
		let mut tree = ArenaTree::with_capacity(1);
		tree.scanned_at_unix_secs = now_unix;
		let (logical, allocated, extra_flags) = extract_file_metrics(&root_meta);
		let flags = if root_is_reparse_or_link {
			extra_flags.union(NodeFlags::IS_SYMLINK_OR_JUNCTION)
		} else {
			extra_flags
		};
		tree.add_node(
			NodeId::NONE,
			root_name_opt.unwrap_or(&display_root),
			logical,
			allocated,
			root_mtime,
			flags,
		);
		tree.root_path = display_root;
		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(now_unix, options.cold_policy);
		return Ok(ScanReport {
			tree,
			elapsed_ms: started.elapsed().as_millis(),
			directories_scanned: 0,
			access_denied_count: 0,
			cloud_placeholder_count: usize::from(flags.contains(NodeFlags::IS_CLOUD_PLACEHOLDER)),
			hardlink_deduped_count: 0,
			from_file_table: false,
			file_table_error: None,
		});
	}

	#[cfg(unix)]
	let root_dev = {
		use std::os::unix::fs::MetadataExt;
		root_meta.dev()
	};
	#[cfg(not(unix))]
	let root_dev = 0_u64;

	let (from_table, file_table_error) = scan_file_table(&display_root, options, progress)?;
	let mut report = if let Some(report) = from_table {
		report
	} else {
		let worker_count = resolve_worker_count(options.threads);
		let batches = run_parallel_dir_walk(root.to_path_buf(), root_dev, worker_count, options, progress);
		progress.check()?;
		progress.assembling.store(true, Ordering::Relaxed);
		assemble_report_from_batches(
			&batches,
			display_root,
			root_name_opt,
			root_mtime,
			now_unix,
			options.cold_policy,
			progress,
		)?
	};
	report.file_table_error = file_table_error;
	if let Some((vol_total, vol_free)) = query_volume_space(root) {
		report.tree.volume_total_bytes = vol_total;
		report.tree.volume_free_bytes = vol_free;
	}
	if options.expand_vhdx {
		expand_discovered_vhdx_leaves(&mut report.tree);
	}
	progress.check()?;
	report.elapsed_ms = started.elapsed().as_millis();
	Ok(report)
}

#[cfg(windows)]
fn scan_file_table(root: &str, options: &ScanOptions, progress: &ScanProgress) -> std::io::Result<(Option<ScanReport>, Option<String>)> {
	let Some(letter) = fast::drive_letter(root).filter(|_| options.file_table != FileTableUse::Never) else {
		if options.file_table == FileTableUse::Require {
			return Err(std::io::ErrorKind::Unsupported.into());
		}
		return Ok((None, None));
	};
	let result = fast::scan(letter, options.file_table, options.cold_policy, progress);
	progress.check()?;
	let error = match result {
		Ok(tree) => {
			let count = |flag| tree.flags.iter().filter(|f| f.contains(flag)).count();
			return Ok((
				Some(ScanReport {
					elapsed_ms: 0,
					directories_scanned: count(NodeFlags::IS_DIR) - count(NodeFlags::IS_DIR.union(NodeFlags::IS_SYMLINK_OR_JUNCTION)),
					access_denied_count: 0,
					cloud_placeholder_count: count(NodeFlags::IS_CLOUD_PLACEHOLDER),
					hardlink_deduped_count: 0,
					from_file_table: true,
					file_table_error: None,
					tree,
				}),
				None,
			));
		}
		Err(e) if options.file_table == FileTableUse::Require => return Err(e),
		Err(e) => (options.file_table == FileTableUse::AskForApproval).then(|| e.to_string()),
	};
	// Not NTFS, not approved, or unreadable: the directory walk works everywhere and starts from zero.
	progress.set_stage(ScanStage::WalkingDirectories);
	progress.assembling.store(false, Ordering::Relaxed);
	for counter in [&progress.entries, &progress.folders, &progress.assembled] {
		counter.store(0, Ordering::Relaxed);
	}
	Ok((None, error))
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn scan_file_table(_: &str, _: &ScanOptions, _: &ScanProgress) -> std::io::Result<(Option<ScanReport>, Option<String>)> {
	Ok((None, None))
}

fn expand_discovered_vhdx_leaves(tree: &mut ArenaTree) {
	let vhdx_nodes: Vec<NodeId> = (0..tree.len())
		.filter_map(|idx| {
			(!tree.flags[idx].contains(NodeFlags::IS_DIR) && tree.category[idx] == ReclaimCategory::VirtualDiskSlack)
				.then(|| u32::try_from(idx).ok().map(NodeId))
				.flatten()
		})
		.collect();

	for node in vhdx_nodes {
		let path = PathBuf::from(tree.node_path(node));
		let _ = expand_vhdx_node_in_tree(tree, node, &path, None);
	}
}

fn assemble_report_from_batches(
	batches: &[ScannedDirBatch],
	display_root: String,
	root_name: Option<&str>,
	root_mtime: i64,
	now_unix: i64,
	cold_policy: ColdDataPolicy,
	progress: &ScanProgress,
) -> std::io::Result<ScanReport> {
	let mut total_entries = 1_usize;
	for b in batches {
		total_entries = total_entries.saturating_add(b.entries.len());
	}

	let mut tree = ArenaTree::with_capacity(total_entries);
	tree.scanned_at_unix_secs = now_unix;

	let mut root_flags = NodeFlags::IS_DIR;
	if batches.first().is_some_and(|b| b.access_denied) {
		root_flags = root_flags.union(NodeFlags::ACCESS_DENIED);
	}
	let root_id = tree.add_node(NodeId::NONE, root_name.unwrap_or(&display_root), 0, 0, root_mtime, root_flags);
	tree.root_path = display_root;

	let mut ticket_to_node = vec![NodeId::NONE; batches.len()];
	if !ticket_to_node.is_empty() {
		ticket_to_node[0] = root_id;
	}

	let mut access_denied_count = usize::from(root_flags.contains(NodeFlags::ACCESS_DENIED));
	let mut cloud_placeholder_count = 0_usize;
	let mut hardlink_deduped_count = 0_usize;

	let mut kinds = vec![NameKind::of(tree.node_name(root_id))];
	for batch in batches {
		progress.check()?;
		progress.assembled.store(tree.len(), Ordering::Relaxed);
		let parent_id = ticket_to_node[batch.ticket as usize];
		debug_assert!(
			parent_id.is_some(),
			"topological ticket order guarantees parent is already inserted"
		);

		let mut name_start = 0;
		for entry in &batch.entries {
			let name = &batch.names[name_start..entry.name_end];
			name_start = entry.name_end;
			let mut flags = entry.flags;
			if let Some(child_ticket) = entry.child_dir_ticket
				&& batches.get(child_ticket as usize).is_some_and(|cb| cb.access_denied)
			{
				flags = flags.union(NodeFlags::ACCESS_DENIED);
				access_denied_count += 1;
			}
			if flags.contains(NodeFlags::IS_CLOUD_PLACEHOLDER) {
				cloud_placeholder_count += 1;
			}
			if flags.contains(NodeFlags::IS_HARDLINK_DEDUPED) {
				hardlink_deduped_count += 1;
			}

			let symbol = tree.segments.intern(name);
			if symbol.0 as usize == kinds.len() {
				kinds.push(NameKind::of(name));
			}
			let node_id = tree.add_symbol(
				parent_id,
				symbol,
				kinds[symbol.0 as usize],
				entry.logical_bytes,
				entry.allocated_bytes,
				entry.mtime_unix_secs,
				flags,
			);
			if let Some(child_ticket) = entry.child_dir_ticket {
				ticket_to_node[child_ticket as usize] = node_id;
			}
		}
	}

	progress.assembled.store(tree.len(), Ordering::Relaxed);
	tree.rollup_subtree_sizes();
	progress.check()?;
	tree.refine_semantic_categories(now_unix, cold_policy);

	Ok(ScanReport {
		tree,
		elapsed_ms: 0,
		directories_scanned: batches.len(),
		access_denied_count,
		cloud_placeholder_count,
		hardlink_deduped_count,
		from_file_table: false,
		file_table_error: None,
	})
}

/// Parallel cross-platform directory scanner building an [`ArenaTree`] without following directory symlinks/junctions.
///
/// # Errors
/// Returns an `std::io::Error` if the root path metadata cannot be read.
pub fn scan_directory_portable(root: &Path) -> std::io::Result<ArenaTree> {
	scan_directory_with_options(root, &ScanOptions::default()).map(|report| report.tree)
}

#[derive(Debug)]
struct RawScannedEntry {
	/// Where the name ends in [`ScannedDirBatch::names`]; it starts where the previous one ends.
	name_end: usize,
	logical_bytes: u64,
	allocated_bytes: u64,
	mtime_unix_secs: i64,
	flags: NodeFlags,
	child_dir_ticket: Option<u32>,
}

#[derive(Debug)]
struct ScannedDirBatch {
	ticket: u32,
	access_denied: bool,
	entries: Vec<RawScannedEntry>,
	/// All names in a row, because millions of separate strings take seconds to free.
	names: String,
}

struct WorkQueueState {
	queue: VecDeque<(u32, PathBuf)>,
	in_flight: usize,
	done: bool,
}

fn run_parallel_dir_walk(
	root: PathBuf,
	root_dev: u64,
	worker_count: usize,
	options: &ScanOptions,
	progress: &ScanProgress,
) -> Vec<ScannedDirBatch> {
	let next_ticket = AtomicU32::new(1);
	let mut init_queue = VecDeque::with_capacity(256);
	init_queue.push_back((0_u32, root));

	let shared = Mutex::new(WorkQueueState {
		queue: init_queue,
		in_flight: 1,
		done: false,
	});
	let cv = Condvar::new();
	let results: Mutex<Vec<ScannedDirBatch>> = Mutex::new(Vec::with_capacity(256));

	#[cfg(unix)]
	let seen_inodes: Mutex<HashSet<(u64, u64)>> = Mutex::new(HashSet::new());

	std::thread::scope(|scope| {
		for _ in 0..worker_count {
			scope.spawn(|| {
				let mut local_batches = Vec::with_capacity(64);
				loop {
					let task = {
						let mut guard = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
						loop {
							if progress.cancelled.load(Ordering::Relaxed) {
								guard.done = true;
								cv.notify_all();
								break None;
							}
							if let Some(item) = guard.queue.pop_front() {
								break Some(item);
							}
							if guard.in_flight == 0 {
								guard.done = true;
								cv.notify_all();
								break None;
							}
							guard = cv.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
							if guard.done {
								break None;
							}
						}
					};

					let Some((ticket, dir_path)) = task else {
						break;
					};

					let mut subdirs_to_enqueue = Vec::new();
					let batch = scan_one_directory(
						ticket,
						&dir_path,
						root_dev,
						options,
						&next_ticket,
						&mut subdirs_to_enqueue,
						#[cfg(unix)]
						&seen_inodes,
					);
					let bytes = batch.entries.iter().map(|e| e.allocated_bytes).fold(0u64, u64::saturating_add);
					progress.provisional_bytes.fetch_add(bytes, Ordering::Relaxed);
					progress.folders.fetch_add(1, Ordering::Relaxed);
					progress.entries.fetch_add(batch.entries.len(), Ordering::Relaxed);
					if batch.access_denied {
						progress.denied.fetch_add(1, Ordering::Relaxed);
					}
					local_batches.push(batch);

					let mut guard = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
					let spawned = subdirs_to_enqueue.len();
					if spawned > 0 {
						guard.in_flight += spawned;
						guard.queue.extend(subdirs_to_enqueue);
					}
					guard.in_flight -= 1;
					progress.pending.store(guard.in_flight, Ordering::Relaxed);
					if guard.in_flight == 0 && guard.queue.is_empty() {
						guard.done = true;
						cv.notify_all();
					} else if spawned == 1 {
						cv.notify_one();
					} else if spawned > 1 {
						cv.notify_all();
					}
				}

				if !local_batches.is_empty() {
					let mut out = results.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
					out.extend(local_batches);
				}
			});
		}
	});

	let mut all_batches = results.into_inner().unwrap_or_default();
	if !progress.cancelled.load(Ordering::Relaxed) {
		all_batches.sort_unstable_by_key(|b| b.ticket);
	}
	all_batches
}

fn scan_one_directory(
	ticket: u32,
	dir_path: &Path,
	root_dev: u64,
	options: &ScanOptions,
	next_ticket: &AtomicU32,
	subdirs_out: &mut Vec<(u32, PathBuf)>,
	#[cfg(unix)] seen_inodes: &Mutex<HashSet<(u64, u64)>>,
) -> ScannedDirBatch {
	let _ = (root_dev, options);
	let Ok(read_dir) = fs::read_dir(dir_path) else {
		return ScannedDirBatch {
			ticket,
			access_denied: true,
			entries: Vec::new(),
			names: String::new(),
		};
	};

	let mut entries = Vec::new();
	let mut names = String::new();
	for dir_entry_res in read_dir {
		let Ok(entry) = dir_entry_res else {
			continue;
		};
		names.push_str(&entry.file_name().to_string_lossy());
		entries.push(inspect_dir_entry(
			&entry,
			names.len(),
			root_dev,
			options,
			next_ticket,
			subdirs_out,
			#[cfg(unix)]
			seen_inodes,
		));
	}

	ScannedDirBatch {
		ticket,
		access_denied: false,
		entries,
		names,
	}
}

fn inspect_dir_entry(
	entry: &fs::DirEntry,
	name_end: usize,
	root_dev: u64,
	options: &ScanOptions,
	next_ticket: &AtomicU32,
	subdirs_out: &mut Vec<(u32, PathBuf)>,
	#[cfg(unix)] seen_inodes: &Mutex<HashSet<(u64, u64)>>,
) -> RawScannedEntry {
	let _ = (root_dev, options);
	let Ok(ft) = entry.file_type() else {
		return RawScannedEntry {
			name_end,
			logical_bytes: 0,
			allocated_bytes: 0,
			mtime_unix_secs: 0,
			flags: NodeFlags::ACCESS_DENIED,
			child_dir_ticket: None,
		};
	};

	if ft.is_symlink() {
		return RawScannedEntry {
			name_end,
			logical_bytes: 0,
			allocated_bytes: 0,
			mtime_unix_secs: 0,
			flags: NodeFlags::IS_SYMLINK_OR_JUNCTION,
			child_dir_ticket: None,
		};
	}

	let Ok(meta) = entry.metadata() else {
		let denied_flags = if ft.is_dir() {
			NodeFlags::IS_DIR.union(NodeFlags::ACCESS_DENIED)
		} else {
			NodeFlags::ACCESS_DENIED
		};
		return RawScannedEntry {
			name_end,
			logical_bytes: 0,
			allocated_bytes: 0,
			mtime_unix_secs: 0,
			flags: denied_flags,
			child_dir_ticket: None,
		};
	};

	let mtime = extract_mtime_secs(&meta);
	if is_reparse_or_symlink(&meta) && ft.is_dir() {
		return RawScannedEntry {
			name_end,
			logical_bytes: 0,
			allocated_bytes: 0,
			mtime_unix_secs: mtime,
			flags: NodeFlags::IS_DIR.union(NodeFlags::IS_SYMLINK_OR_JUNCTION),
			child_dir_ticket: None,
		};
	}

	if ft.is_dir() {
		#[cfg(unix)]
		if options.one_file_system {
			use std::os::unix::fs::MetadataExt;
			if meta.dev() != root_dev {
				return RawScannedEntry {
					name_end,
					logical_bytes: 0,
					allocated_bytes: 0,
					mtime_unix_secs: mtime,
					flags: NodeFlags::IS_DIR.union(NodeFlags::IS_VIRTUAL_FS_MOUNT),
					child_dir_ticket: None,
				};
			}
		}

		let child_ticket = next_ticket.fetch_add(1, Ordering::Relaxed);
		assert!(child_ticket < u32::MAX, "directory ticket overflow");
		subdirs_out.push((child_ticket, entry.path()));
		return RawScannedEntry {
			name_end,
			logical_bytes: 0,
			allocated_bytes: 0,
			mtime_unix_secs: mtime,
			flags: NodeFlags::IS_DIR,
			child_dir_ticket: Some(child_ticket),
		};
	}

	let (logical, mut allocated, mut flags) = extract_file_metrics(&meta);
	#[cfg(unix)]
	if options.deduplicate_hardlinks {
		use std::os::unix::fs::MetadataExt;
		if meta.nlink() > 1 {
			let mut guard = seen_inodes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			if !guard.insert((meta.dev(), meta.ino())) {
				allocated = 0;
				flags = flags.union(NodeFlags::IS_HARDLINK_DEDUPED);
			}
		}
	}
	#[cfg(not(unix))]
	let _ = (&mut allocated, &mut flags);

	RawScannedEntry {
		name_end,
		logical_bytes: logical,
		allocated_bytes: allocated,
		mtime_unix_secs: mtime,
		flags,
		child_dir_ticket: None,
	}
}

fn resolve_worker_count(requested: usize) -> usize {
	if requested > 0 {
		return requested.clamp(1, 32);
	}
	std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 16))
}

fn current_unix_secs() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.ok()
		.and_then(|d| i64::try_from(d.as_secs()).ok())
		.unwrap_or(0)
}

fn extract_mtime_secs(meta: &Metadata) -> i64 {
	meta.modified()
		.ok()
		.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
		.and_then(|d| i64::try_from(d.as_secs()).ok())
		.unwrap_or(0)
}

fn strip_windows_verbatim_prefix(raw: &str) -> String {
	if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
		format!(r"\\{rest}")
	} else if let Some(rest) = raw.strip_prefix(r"\\?\") {
		rest.to_owned()
	} else {
		raw.to_owned()
	}
}

#[cfg(windows)]
fn is_reparse_or_symlink(meta: &Metadata) -> bool {
	use std::os::windows::fs::MetadataExt;
	const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
	meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_reparse_or_symlink(meta: &Metadata) -> bool {
	meta.file_type().is_symlink()
}

#[cfg(windows)]
fn extract_file_metrics(meta: &Metadata) -> (u64, u64, NodeFlags) {
	use std::os::windows::fs::MetadataExt;
	windows_file_metrics(meta.file_size(), meta.file_attributes())
}

/// Sizes and flags of a file as Windows directory listings report them.
#[cfg(any(windows, test))]
fn windows_file_metrics(logical: u64, attrs: u32) -> (u64, u64, NodeFlags) {
	const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x0200;
	const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
	const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
	const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
	const FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;
	const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

	let mut flags = NodeFlags::default();

	let is_cloud_unmaterialized = (attrs & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE))
		!= 0
		|| ((attrs & FILE_ATTRIBUTE_UNPINNED) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0);

	if is_cloud_unmaterialized {
		flags = flags.union(NodeFlags::IS_CLOUD_PLACEHOLDER);
		return (logical, 0, flags);
	}
	if (attrs & FILE_ATTRIBUTE_SPARSE_FILE) != 0 {
		flags = flags.union(NodeFlags::IS_SPARSE);
	}

	let allocated = if logical == 0 { 0 } else { logical.div_ceil(4096) * 4096 };
	(logical, allocated, flags)
}

#[cfg(unix)]
fn extract_file_metrics(meta: &Metadata) -> (u64, u64, NodeFlags) {
	use std::os::unix::fs::MetadataExt;
	let logical = meta.len();
	let allocated = meta.blocks().saturating_mul(512);
	let mut flags = NodeFlags::default();
	if allocated < logical {
		flags = flags.union(NodeFlags::IS_SPARSE);
	}
	(logical, allocated, flags)
}

#[cfg(not(any(windows, unix)))]
fn extract_file_metrics(meta: &Metadata) -> (u64, u64, NodeFlags) {
	let logical = meta.len();
	let allocated = if logical == 0 { 0 } else { logical.div_ceil(4096) * 4096 };
	(logical, allocated, NodeFlags::default())
}

/// Where tests put files. The folder for temporary files has rules of its own.
#[cfg(test)]
pub(crate) fn test_dir() -> std::path::PathBuf {
	std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.ancestors()
		.nth(2)
		.expect("workspace")
		.join("target")
		.join("test-files")
}

#[cfg(test)]
mod tests {
	use super::*;
	use unstorage_core::{ClassificationEvidence, ReclaimCategory};

	#[test]
	fn detects_vhdx_magic_and_computes_reclaimable_slack() {
		assert!(has_vhdx_magic(&b"vhdxfileMicrosoft Windows"[..]));
		assert!(!has_vhdx_magic(&b"notavhdx"[..]));

		let summary = VhdxSlackSummary {
			host_allocated_bytes: 120 * 1024 * 1024 * 1024,
			guest_used_bytes: Some(45 * 1024 * 1024 * 1024),
			has_valid_vhdx_signature: true,
		};
		assert_eq!(summary.reclaimable_slack_bytes(), Some(75 * 1024 * 1024 * 1024));
	}

	#[test]
	fn parallel_scanner_preserves_topology_and_detects_rust_workspace_target() {
		let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
		let report = scan_directory_with_options(workspace_root, &ScanOptions::default()).expect("scan workspace");
		assert!(report.tree.len() >= 10);
		assert!(report.directories_scanned >= 5);

		// Verify strict parent < child topological invariant on every single node!
		for (idx, &p) in report.tree.parent.iter().enumerate() {
			if p.is_some() {
				assert!((p.0 as usize) < idx, "topological invariant violated at node {idx}");
			}
		}

		// Because workspace root has Cargo.toml + target/, target/ must be classified with RustCargoTarget evidence!
		let root_id = report.tree.root_id().unwrap();
		let target_child = report
			.tree
			.children_of(root_id)
			.find(|&id| report.tree.node_name(id) == "target")
			.expect("workspace target/ directory must exist during cargo test");
		assert_eq!(report.tree.category[target_child.0 as usize], ReclaimCategory::RegenerableCache);
		assert_eq!(
			report.tree.evidence[target_child.0 as usize],
			ClassificationEvidence::RustCargoTarget
		);
	}
}

//! All-or-nothing removal of one cleanup item.
//!
//! An item is inspected completely before anything is touched. If any entry changed after the scan, belongs to a
//! repository, or cannot be inspected, the whole item stays exactly where it is.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use unstorage_core::{
	CUSTODY_DIR_NAME, TEMP_IDLE_SECS, is_repository_mark, is_temp_name, is_temp_shelf, pick, say, temp_depth, temp_inside,
};

use crate::archive::device;
use crate::crew::share_work;
use crate::executor::is_symlink_or_reparse;
use crate::old_builds::find_old_builds;
use crate::scanned::Scanned;

/// Why an entry was left in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeepReason {
	ChangedSinceScan(PathBuf),
	RecentlyUsed(PathBuf),
	RepositoryInside(PathBuf),
	Managed(PathBuf),
	SpecialEntry(PathBuf),
	CustodyInside(PathBuf),
	BuildRunning(PathBuf),
	OtherFileSystem(PathBuf),
	Unreadable(PathBuf),
}

impl KeepReason {
	/// Among temporary files, a change means use within the last days rather than after the scan.
	fn while_in_temp(self) -> Self {
		match self {
			Self::ChangedSinceScan(p) => Self::RecentlyUsed(p),
			other => other,
		}
	}
}

impl fmt::Display for KeepReason {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::ChangedSinceScan(p) => f.write_str(&say!(
				"走査の後に変わったため残しました。もう一度走査してください（{}）",
				"kept because it changed after the scan. Please scan again ({})",
				p.display()
			)),
			Self::RecentlyUsed(p) => f.write_str(&say!(
				"7日以内に使われたため残しました（{}）",
				"kept because it was used within the last 7 days ({})",
				p.display()
			)),
			Self::RepositoryInside(p) => f.write_str(&say!(
				"中にバージョン管理の履歴があるため残しました（{}）",
				"kept because it contains version history ({})",
				p.display()
			)),
			Self::Managed(p) => f.write_str(&say!(
				"管理対象のデータがあるため残しました（{}）",
				"Kept application or protected data ({})",
				p.display()
			)),
			Self::SpecialEntry(p) => f.write_str(&say!(
				"クラウド同期などの特別なファイルがあるため残しました（{}）",
				"kept because it holds a special file, such as one of a cloud drive ({})",
				p.display()
			)),
			Self::CustodyInside(p) => f.write_str(&say!(
				"預かり中の物が中にあるため残しました（{}）",
				"kept because it holds items in custody ({})",
				p.display()
			)),
			Self::BuildRunning(p) => f.write_str(&say!(
				"ビルド中のため残しました（{}）",
				"kept because a build is running ({})",
				p.display()
			)),
			Self::OtherFileSystem(p) => f.write_str(&say!(
				"別のドライブが中にあるため残しました（{}）",
				"kept because it holds another drive ({})",
				p.display()
			)),
			Self::Unreadable(p) => f.write_str(&say!(
				"中を確かめられないため残しました（{}）",
				"kept because its contents cannot be checked ({})",
				p.display()
			)),
		}
	}
}

/// Everything that was there when an item was inspected. Whatever comes, changes, or is swapped later is not part of
/// what may go.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen(HashSet<u64>);

impl Seen {
	/// Tells one state of one entry from every other. A large folder holds millions, so only digests are kept, and only
	/// for this run.
	pub(crate) fn digest(path: &Path, meta: &fs::Metadata) -> u64 {
		let mut hasher = DefaultHasher::new();
		path.as_os_str().hash(&mut hasher);
		let is_folder = meta.is_dir();
		is_folder.hash(&mut hasher);
		// Folders change whenever something in them goes, so their dates say nothing here.
		if !is_folder {
			meta.len().hash(&mut hasher);
			meta.modified().ok().hash(&mut hasher);
			meta.created().ok().hash(&mut hasher);
		}
		#[cfg(unix)]
		std::os::unix::fs::MetadataExt::ino(meta).hash(&mut hasher);
		hasher.finish()
	}

	pub(crate) fn insert(&mut self, digest: u64) {
		self.0.insert(digest);
	}

	pub(crate) fn covers(&self, path: &Path, meta: &fs::Metadata) -> bool {
		self.0.contains(&Self::digest(path, meta))
	}

	/// Notes everything at `path` as it is now. `None` when a part cannot be read.
	pub(crate) fn look(path: &Path) -> Option<Self> {
		let seen = Mutex::new(Self::default());
		look_at_all(path, |path, meta| {
			let digest = Self::digest(path, meta);
			lock(&seen).0.insert(digest);
			Some(())
		})?;
		Some(seen.into_inner().unwrap_or_else(PoisonError::into_inner))
	}

	pub(crate) fn covers_all_of(&self, other: &Self) -> bool {
		other.0.is_subset(&self.0)
	}
}

/// A concurrently spawned child can retain the open file description until exec.
/// Unlock explicitly before closing our handle, even on an early return.
#[derive(Debug)]
pub(crate) struct LockedFile(File);

impl LockedFile {
	pub(crate) fn acquire(file: File) -> Result<Self, TryLockError> {
		file.try_lock()?;
		Ok(Self(file))
	}
}

impl Drop for LockedFile {
	fn drop(&mut self) {
		let _ = self.0.unlock();
	}
}

/// What a complete look at an item brings along when the item is meant to go.
#[derive(Debug, Default)]
struct Taking {
	locks: Vec<LockedFile>,
	seen: Seen,
}

/// Entries of one item that passed inspection, and those that stay.
#[derive(Debug, Default)]
pub(crate) struct Disposal {
	pub units: Vec<PathBuf>,
	pub bytes: u64,
	pub kept: Vec<KeepReason>,
	/// Locks around the item. A build started meanwhile waits until the removal is over.
	pub build_locks: Vec<LockedFile>,
	/// The same for locks inside the item. A folder cannot be renamed while they are held.
	pub inner_locks: Vec<LockedFile>,
	pub seen: Seen,
}

impl Disposal {
	/// The plan, or why nothing in it may go.
	fn or_reason(self) -> Result<Self, String> {
		if self.units.is_empty() {
			let reason = self.kept.first();
			return Err(reason.map_or_else(
				|| say!("整理できるものはありませんでした", "there was nothing to clean up"),
				ToString::to_string,
			));
		}
		Ok(self)
	}
}

/// What an entry has to meet so that it may go.
#[derive(Debug, Clone, Copy)]
struct Rule<'a> {
	/// Nothing may be as new as this.
	cutoff_unix_secs: i64,
	allow_repositories: bool,
	/// Nothing may differ from this. `None` only for looks at the surroundings, after which nothing is removed.
	scanned: Option<&'a Scanned>,
}

/// Which part of an item goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
	Whole,
	/// Versions in a Cargo `build` folder that no recent build uses.
	OldBuilds,
}

fn plan_old_builds(target: &Path, rule: Rule) -> Result<Disposal, String> {
	let mut plan = Disposal {
		build_locks: hold_locks_around(target).map_err(|r| r.to_string())?,
		..Disposal::default()
	};
	for folder in find_old_builds(target)? {
		if let Err(reason) = take_inside(&folder, rule, &mut plan) {
			plan.kept.push(reason);
		}
	}
	if plan.units.is_empty() {
		return Err(plan.kept.first().map_or_else(
			|| say!("古い版はもうありません", "there are no old versions left"),
			ToString::to_string,
		));
	}
	Ok(plan)
}

pub(crate) fn no_scan_time() -> String {
	pick(
		"走査した時刻が分からないため、何も動かしていません。もう一度走査してください",
		"the time of the scan is unknown, so nothing was touched. Please scan again",
	)
	.to_owned()
}

/// Check for management markers added beside an item after its scan.
pub(crate) fn check_owner(path: &Path) -> Result<(), String> {
	use unstorage_core::ownership::{context, directory, marker, marks_folder};
	for p in path.ancestors().skip(1).take_while(|p| p.parent().is_some()) {
		let name = p.file_name().and_then(|s| s.to_str()).unwrap_or_default();
		let parent = p.parent().and_then(Path::file_name).and_then(|s| s.to_str()).unwrap_or_default();
		if directory(name).is_some() || context(parent, name).is_some() {
			return Err(KeepReason::Managed(p.to_owned()).to_string());
		}
		let entries = match fs::read_dir(p) {
			Ok(v) => v,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
			Err(_) => return Err(KeepReason::Unreadable(p.to_owned()).to_string()),
		};
		for entry in entries {
			let entry = entry.map_err(|_| KeepReason::Unreadable(p.to_owned()).to_string())?;
			if let Some(owner) = entry.file_name().to_str().and_then(marker)
				&& marks_folder(name, owner)
			{
				return Err(KeepReason::Managed(entry.path()).to_string());
			}
		}
	}
	Ok(())
}

/// Inspects `target` and returns what may be removed. Shared cache containers are judged child by child and stay themselves.
pub(crate) fn plan_disposal(target: &Path, scanned: &Scanned, part: Part) -> Result<Disposal, String> {
	if unstorage_core::protection::Protection::load().blocks(target, false) {
		return Err(KeepReason::Managed(target.to_owned()).to_string());
	}
	check_owner(target)?;
	let scanned_at_unix_secs = scanned.at_unix_secs;
	if scanned_at_unix_secs <= 0 {
		return Err(no_scan_time());
	}
	let meta = fs::symlink_metadata(target).map_err(|e| say!("`{}` を確かめられません: {e}", "cannot stat `{}`: {e}", target.display()))?;
	if is_symlink_or_reparse(&meta) {
		return Err(say!(
			"リンクのため残しました（`{}`）",
			"refusing cleanup on symlink or junction `{}`",
			target.display()
		));
	}
	let name = target
		.file_name()
		.map_or_else(String::new, |n| n.to_string_lossy().to_ascii_lowercase());
	// Other folders of that name follow the same rule, but nothing is known about what lies in them.
	let in_temp = temp_depth(&target.to_string_lossy()).or_else(|| (meta.is_dir() && is_temp_name(&name)).then_some(0));
	// Counted back from the scan, so that waiting never adds anything to what the user has seen.
	let idle_since = scanned_at_unix_secs.min(current_unix_secs()).saturating_sub(TEMP_IDLE_SECS);
	let cutoff = if in_temp.is_some() { idle_since } else { scanned_at_unix_secs };
	let rule = Rule {
		cutoff_unix_secs: cutoff,
		allow_repositories: false,
		scanned: Some(scanned),
	};
	if part == Part::OldBuilds {
		return plan_old_builds(target, rule);
	}
	let mut plan = Disposal::default();
	if let Some(temp) = temp_inside(&target.to_string_lossy()) {
		inspect(Path::new(&temp), idle_since, true).map_err(|r| r.while_in_temp().to_string())?;
	}
	if let Some(depth) = in_temp {
		keep_whole_folders_together(target, depth, cutoff).map_err(|r| r.to_string())?;
		take_idle(target, depth, rule, &mut plan);
		return plan.or_reason();
	}
	if !(meta.is_dir() && is_shared_container(&name)) {
		take(target, rule, &mut plan).map_err(|r| r.to_string())?;
		return Ok(plan);
	}
	let entries = fs::read_dir(target).map_err(|e| say!("`{}` を読めません: {e}", "cannot read `{}`: {e}", target.display()))?;
	for entry in entries {
		match entry {
			Ok(entry) => {
				if let Err(reason) = take(&entry.path(), rule, &mut plan) {
					plan.kept.push(reason);
				}
			}
			Err(_) => plan.kept.push(KeepReason::Unreadable(target.to_path_buf())),
		}
	}
	plan.or_reason()
}

/// Adds `path` as one unit if nothing speaks against it.
fn take(path: &Path, rule: Rule, plan: &mut Disposal) -> Result<(), KeepReason> {
	let around = hold_locks_around(path)?;
	take_inside(path, rule, plan)?;
	plan.build_locks.extend(around);
	Ok(())
}

/// Like [`take`], for a place whose surroundings are held already.
fn take_inside(path: &Path, rule: Rule, plan: &mut Disposal) -> Result<(), KeepReason> {
	let mut taking = Taking::default();
	let bytes = inspect_taking(path, rule, &mut taking)?;
	plan.inner_locks.append(&mut taking.locks);
	plan.seen.0.extend(taking.seen.0);
	plan.bytes = plan.bytes.saturating_add(bytes);
	plan.units.push(path.to_path_buf());
	Ok(())
}

/// Takes what lay untouched in a folder for temporary files. `depth` counts the levels below that folder, which stays.
fn take_idle(path: &Path, depth: usize, rule: Rule, plan: &mut Disposal) {
	let reason = if depth == 0 {
		KeepReason::Unreadable(path.to_path_buf())
	} else {
		match take(path, rule, plan) {
			Ok(()) => return,
			Err(reason) => reason.while_in_temp(),
		}
	};
	let named = named_entries(path).filter(|_| !matches!(reason, KeepReason::BuildRunning(_)));
	match named {
		Some(named) if is_shelf(depth, &named) => {
			for (name, _) in named {
				take_idle(&path.join(name), depth + 1, rule, plan);
			}
		}
		_ => plan.kept.push(reason),
	}
}

/// Names in the folder `path` and whether each is a real folder. `None` for anything that is not a readable folder.
fn named_entries(path: &Path) -> Option<Vec<(OsString, bool)>> {
	let is_folder = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !is_symlink_or_reparse(&m));
	if !is_folder(path) {
		return None;
	}
	let entries: Vec<fs::DirEntry> = fs::read_dir(path).ok()?.collect::<Result<_, _>>().ok()?;
	Some(entries.iter().map(|e| (e.file_name(), is_folder(&e.path()))).collect())
}

fn is_shelf(depth: usize, named: &[(OsString, bool)]) -> bool {
	let entries: Vec<_> = named.iter().map(|(name, folder)| (name.to_string_lossy(), *folder)).collect();
	is_temp_shelf(depth, entries.iter().map(|(name, folder)| (name.as_ref(), *folder)))
}

/// Refuses a part of a folder for temporary files that has to stay in one piece, whichever part was picked.
/// `depth` counts the levels between `target` and the system's folder.
fn keep_whole_folders_together(target: &Path, depth: usize, cutoff_unix_secs: i64) -> Result<(), KeepReason> {
	for (around, depth) in target.ancestors().skip(1).zip((1..depth).rev()) {
		let named = named_entries(around).ok_or_else(|| KeepReason::Unreadable(around.to_path_buf()))?;
		if named.iter().any(|(name, _)| is_repository_mark(&name.to_string_lossy())) {
			return Err(KeepReason::RepositoryInside(around.to_path_buf()));
		}
		if !is_shelf(depth, &named) {
			inspect(around, cutoff_unix_secs, true).map_err(KeepReason::while_in_temp)?;
		}
	}
	Ok(())
}

/// Makes sure that `source` may leave for another drive as a whole, and tells what is part of it. The returned locks keep
/// builds waiting meanwhile.
pub(crate) fn check_move(source: &Path, scanned: &Scanned) -> Result<(Vec<LockedFile>, Seen), String> {
	if unstorage_core::protection::Protection::load().blocks(source, true) {
		return Err(KeepReason::Managed(source.to_owned()).to_string());
	}
	check_owner(source)?;
	if scanned.at_unix_secs <= 0 {
		return Err(no_scan_time());
	}
	let path = source.to_string_lossy();
	if temp_depth(&path).is_some() || temp_inside(&path).is_some() {
		let plan = plan_disposal(source, scanned, Part::Whole)?;
		if plan.units != [source] {
			return Err(KeepReason::RecentlyUsed(source.to_path_buf()).to_string());
		}
	}
	let around = hold_locks_around(source).map_err(|r| r.to_string())?;
	// Locks inside are given back at once: a locked file cannot be copied.
	let rule = Rule {
		cutoff_unix_secs: scanned.at_unix_secs,
		allow_repositories: true,
		scanned: Some(scanned),
	};
	let mut taking = Taking::default();
	inspect_taking(source, rule, &mut taking).map_err(|r| r.to_string())?;
	Ok((around, taking.seen))
}

const BUILD_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// Takes one of Cargo's locks. `None` when it does not exist or the drive knows no locks. A lock that cannot be opened,
/// for example one of another user, may be held, so the item stays.
fn try_build_lock(lock: &Path) -> Result<Option<LockedFile>, KeepReason> {
	let file = match File::options().read(true).write(true).open(lock) {
		Ok(file) => file,
		Err(_) if fs::symlink_metadata(lock).is_err_and(|e| e.kind() == ErrorKind::NotFound) => return Ok(None),
		Err(_) => return Err(KeepReason::Unreadable(lock.to_path_buf())),
	};
	match LockedFile::acquire(file) {
		Ok(guard) => Ok(Some(guard)),
		Err(TryLockError::WouldBlock) => Err(KeepReason::BuildRunning(lock.parent().unwrap_or(lock).to_path_buf())),
		// Drives without file locks cannot tell; Cargo builds there without them, too.
		Err(TryLockError::Error(e)) if knows_no_locks(&e) => Ok(None),
		Err(TryLockError::Error(_)) => Err(KeepReason::Unreadable(lock.to_path_buf())),
	}
}

fn is_build_lock(path: &Path) -> bool {
	path.file_name().is_some_and(|n| BUILD_LOCKS.iter().any(|lock| n == *lock))
}

fn knows_no_locks(e: &std::io::Error) -> bool {
	// ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED, or ENOSYS and EOPNOTSUPP.
	let codes = if cfg!(windows) { [1, 50] } else { [38, 95] };
	e.kind() == ErrorKind::Unsupported || e.raw_os_error().is_some_and(|c| codes.contains(&c))
}

/// Refuses `target` while Cargo builds around it. Locks further in are taken by [`inspect_taking`] on its way.
fn hold_locks_around(target: &Path) -> Result<Vec<LockedFile>, KeepReason> {
	let mut held = Vec::new();
	for dir in target.ancestors().skip(1) {
		for name in BUILD_LOCKS {
			held.extend(try_build_lock(&dir.join(name))?);
		}
	}
	Ok(held)
}

/// Returns the logical size of `path` when nothing under it is newer than `cutoff`, foreign to cleanup, or unreadable.
pub(crate) fn inspect(path: &Path, cutoff_unix_secs: i64, allow_repositories: bool) -> Result<u64, KeepReason> {
	let meta = fs::symlink_metadata(path).map_err(|_| KeepReason::Unreadable(path.to_path_buf()))?;
	let rule = Rule {
		cutoff_unix_secs,
		allow_repositories,
		scanned: None,
	};
	inspect_on(path, &meta, device(&meta), rule, None)
}

/// Like [`inspect`], but refuses folders in which Cargo is building, and notes everything it saw in `taking`.
fn inspect_taking(path: &Path, rule: Rule, taking: &mut Taking) -> Result<u64, KeepReason> {
	let meta = fs::symlink_metadata(path).map_err(|_| KeepReason::Unreadable(path.to_path_buf()))?;
	inspect_on(path, &meta, device(&meta), rule, Some(taking))
}

/// What the threads work on: a folder to list, or some entries of one.
enum Work {
	Folder(PathBuf),
	Entries(Vec<PathBuf>),
}

/// Adds the entries of `folder` to `more`, in portions that several threads can share.
fn list_folder(folder: &Path, more: &mut Vec<Work>) -> std::io::Result<()> {
	const PORTION: usize = 128;
	let mut portion = Vec::new();
	for entry in fs::read_dir(folder)? {
		portion.push(entry?.path());
		if portion.len() == PORTION {
			more.push(Work::Entries(std::mem::take(&mut portion)));
		}
	}
	if !portion.is_empty() {
		more.push(Work::Entries(portion));
	}
	Ok(())
}

/// Calls `note` for `path` and everything in it, from several threads and in no particular order. Links are not followed.
/// `None` when a part cannot be read, or once `note` returns `None`.
pub(crate) fn look_at_all(path: &Path, note: impl Fn(&Path, &fs::Metadata) -> Option<()> + Sync) -> Option<()> {
	let is_complete = AtomicBool::new(true);
	let look = |work: Work, more: &mut Vec<Work>| -> Option<()> {
		match work {
			Work::Folder(folder) => list_folder(&folder, more).ok()?,
			Work::Entries(entries) => {
				for path in entries {
					let meta = fs::symlink_metadata(&path).ok()?;
					note(&path, &meta)?;
					if meta.is_dir() && !is_symlink_or_reparse(&meta) {
						more.push(Work::Folder(path));
					}
				}
			}
		}
		Some(())
	};
	share_work(Work::Entries(vec![path.to_path_buf()]), |work, more| {
		let is_read = look(work, more).is_some();
		is_complete.fetch_and(is_read, Relaxed);
		is_read
	});
	is_complete.into_inner().then_some(())
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
	m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn inspect_on(path: &Path, meta: &fs::Metadata, home: Option<u64>, rule: Rule, taking: Option<&mut Taking>) -> Result<u64, KeepReason> {
	let locks = taking.is_some().then(|| Mutex::new(Vec::new()));
	let entries_seen = taking.is_some().then(|| Mutex::new(HashSet::from([Seen::digest(path, meta)])));
	let check = |inner: &Path, meta: &fs::Metadata| inspect_entry(inner, meta, home, rule, locks.as_ref(), inner != path);
	let mut total = check(path, meta)?;
	if meta.is_dir() {
		let bytes = AtomicU64::new(0);
		let refused = Mutex::new(None);
		let look = |work: Work, more: &mut Vec<Work>| -> Result<(), KeepReason> {
			match work {
				Work::Folder(folder) => list_folder(&folder, more).map_err(|_| KeepReason::Unreadable(folder)),
				Work::Entries(entries) => {
					let mut digests = Vec::new();
					for inner in entries {
						let Ok(meta) = fs::symlink_metadata(&inner) else {
							return Err(KeepReason::Unreadable(inner));
						};
						bytes.fetch_add(check(&inner, &meta)?, Relaxed);
						if entries_seen.is_some() {
							digests.push(Seen::digest(&inner, &meta));
						}
						if meta.is_dir() {
							more.push(Work::Folder(inner));
						}
					}
					if let Some(seen) = &entries_seen {
						lock(seen).extend(digests);
					}
					Ok(())
				}
			}
		};
		share_work(Work::Folder(path.to_path_buf()), |work, more| {
			look(work, more)
				.map_err(|reason| lock(&refused).get_or_insert(reason).clone())
				.is_ok()
		});
		if let Some(reason) = refused.into_inner().unwrap_or_else(PoisonError::into_inner) {
			return Err(reason);
		}
		total = total.saturating_add(bytes.into_inner());
	}
	if let (Some(taking), Some(locks), Some(seen)) = (taking, locks, entries_seen) {
		taking.locks = locks.into_inner().unwrap_or_else(PoisonError::into_inner);
		taking.seen = Seen(seen.into_inner().unwrap_or_else(PoisonError::into_inner));
	}
	Ok(total)
}

/// Judges one entry alone and returns the size of a file.
fn inspect_entry(
	path: &Path,
	meta: &fs::Metadata,
	home: Option<u64>,
	rule: Rule,
	locks: Option<&Mutex<Vec<LockedFile>>>,
	inside_checked: bool,
) -> Result<u64, KeepReason> {
	if device(meta) != home {
		return Err(KeepReason::OtherFileSystem(path.to_path_buf()));
	}
	if rule.scanned.is_some()
		&& let Some(name) = path.file_name().and_then(|n| n.to_str())
	{
		use unstorage_core::ownership::{directory, file, marker};
		if marker(name).is_some() || (if meta.is_dir() { directory(name) } else { file(name) }).is_some() {
			return Err(KeepReason::Managed(path.to_path_buf()));
		}
	}
	if path.file_name().is_some_and(|n| n == CUSTODY_DIR_NAME) {
		return Err(KeepReason::CustodyInside(path.to_path_buf()));
	}
	if !rule.allow_repositories && path.file_name().is_some_and(|n| is_repository_mark(&n.to_string_lossy())) {
		return Err(KeepReason::RepositoryInside(path.to_path_buf()));
	}
	if let Some(locks) = locks
		&& meta.is_file()
		&& is_build_lock(path)
	{
		let taken = try_build_lock(path)?;
		lock(locks).extend(taken);
	}
	// Dates are compared by the second, so the second of the scan itself counts as later.
	if newest_unix_secs(meta) >= rule.cutoff_unix_secs {
		return Err(KeepReason::ChangedSinceScan(path.to_path_buf()));
	}
	if !meta.file_type().is_symlink() && is_symlink_or_reparse(meta) {
		return Err(KeepReason::SpecialEntry(path.to_path_buf()));
	}
	// Something moved here keeps its old dates, so those alone do not tell it from what was there.
	if rule.scanned.is_some_and(|s| !s.holds(path, meta, inside_checked)) {
		return Err(KeepReason::ChangedSinceScan(path.to_path_buf()));
	}
	if meta.file_type().is_symlink() {
		return Ok(0);
	}
	Ok(if meta.is_dir() { 0 } else { meta.len() })
}

/// Permanently removes an inspected entry. Links are removed themselves and never followed. Other file systems stay,
/// and so does everything that `seen` does not cover, because it came or changed after the inspection.
/// Returns `(freed_bytes, entries_that_stayed)`.
pub(crate) fn remove_unit(path: &Path, seen: &Seen) -> (u64, usize) {
	let Ok(meta) = fs::symlink_metadata(path) else {
		return (0, 1);
	};
	let home = device(&meta);
	if !seen.covers(path, &meta) {
		return (0, 1);
	}
	if !is_real_folder(&meta, home) {
		return remove_entry(path, &meta, home).map_or((0, 1), |bytes| (bytes, 0));
	}
	let freed = AtomicU64::new(0);
	let left = AtomicUsize::new(0);
	// Every folder comes after the one it lies in.
	let folders = Mutex::new(vec![path.to_path_buf()]);
	let not_empty = Mutex::new(HashSet::new());
	// Without its lock, a folder is open to the next build, so locks go last.
	let build_locks = Mutex::new(Vec::new());
	let stays = |path: &Path| {
		left.fetch_add(1, Relaxed);
		lock(&not_empty).extend(path.parent().map(Path::to_path_buf));
	};
	share_work(Work::Folder(path.to_path_buf()), |work, more| {
		match work {
			Work::Folder(folder) => {
				if list_folder(&folder, more).is_err() {
					left.fetch_add(1, Relaxed);
					lock(&not_empty).insert(folder);
				}
			}
			Work::Entries(entries) => {
				for inner in entries {
					match fs::symlink_metadata(&inner) {
						Ok(meta) if !seen.covers(&inner, &meta) => stays(&inner),
						Ok(meta) if is_real_folder(&meta, home) => {
							lock(&folders).push(inner.clone());
							more.push(Work::Folder(inner));
						}
						Ok(meta) if meta.is_file() && is_build_lock(&inner) => lock(&build_locks).push((inner, meta)),
						Ok(meta) => match remove_entry(&inner, &meta, home) {
							Some(bytes) => {
								freed.fetch_add(bytes, Relaxed);
							}
							None => stays(&inner),
						},
						Err(_) => stays(&inner),
					}
				}
			}
		}
		true
	});
	let is_all_gone = left.load(Relaxed) == 0;
	for (inner, meta) in build_locks.into_inner().unwrap_or_else(PoisonError::into_inner) {
		match is_all_gone.then(|| remove_entry(&inner, &meta, home)) {
			Some(Some(bytes)) => {
				freed.fetch_add(bytes, Relaxed);
			}
			Some(None) => stays(&inner),
			// It goes on marking the folder of what stayed.
			None => lock(&not_empty).extend(inner.parent().map(Path::to_path_buf)),
		}
	}
	for folder in folders.into_inner().unwrap_or_else(PoisonError::into_inner).iter().rev() {
		if lock(&not_empty).contains(folder) {
			lock(&not_empty).extend(folder.parent().map(Path::to_path_buf));
		} else if fs::remove_dir(folder).is_err() {
			stays(folder);
		}
	}
	(freed.into_inner(), left.into_inner())
}

fn is_real_folder(meta: &fs::Metadata, home: Option<u64>) -> bool {
	meta.is_dir() && !is_symlink_or_reparse(meta) && device(meta) == home
}

/// Removes a file or a link and returns the freed bytes. `None` when it stays.
fn remove_entry(path: &Path, meta: &fs::Metadata, home: Option<u64>) -> Option<u64> {
	if device(meta) != home {
		return None;
	}
	if meta.file_type().is_symlink() {
		// Directory links and junctions need `remove_dir` on Windows; neither call touches the link target.
		return fs::remove_file(path).or_else(|_| fs::remove_dir(path)).is_ok().then_some(0);
	}
	if is_symlink_or_reparse(meta) || meta.is_dir() {
		return None;
	}
	fs::remove_file(path).is_ok().then_some(meta.len())
}

fn is_shared_container(lowercase_name: &str) -> bool {
	matches!(
		lowercase_name,
		"dxcache"
			| "d3dscache"
			| "glcache"
			| "nv_cache"
			| "optixcache"
			| "dxccache"
			| "vkcache"
			| "crashdumps"
			| "squirreltemp"
			| "downloader"
			| "ipad temporary files"
			| "iphone temporary files"
	)
}

/// Later of modification and creation time: a copied-in file keeps its old modification time but gets a new creation time.
pub(crate) fn newest_unix_secs(meta: &fs::Metadata) -> i64 {
	[meta.modified(), meta.created()]
		.into_iter()
		.flatten()
		.filter_map(|t| t.duration_since(UNIX_EPOCH).ok())
		.map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
		.max()
		.unwrap_or(i64::MAX)
}

pub(crate) fn current_unix_secs() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Refuses a Recycle Bin move that Windows would silently turn into a permanent deletion, or that would push out older items.
#[cfg(windows)]
pub(crate) fn ensure_recycle_bin_fits(target: &Path, bytes: u64) -> Result<(), String> {
	use std::os::windows::process::CommandExt;
	use std::process::Command;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;
	const BIT_BUCKET: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume";
	const DEFAULT_SHARE: u64 = 20;

	let run = |program: &str, args: &[&str]| {
		Command::new(program)
			.args(args)
			.creation_flags(CREATE_NO_WINDOW)
			.output()
			.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
			.map_err(|e| say!("{program} を実行できません: {e}", "cannot run {program}: {e}"))
	};
	let raw = target.to_string_lossy();
	let drive = raw
		.trim_start_matches(r"\\?\")
		.get(..2)
		.filter(|d| d.ends_with(':'))
		.ok_or_else(|| {
			say!(
				"`{}` はごみ箱のある場所ではないため、動かしていません",
				"there is no Recycle Bin where `{}` is, so it was not moved",
				target.display()
			)
		})?
		.to_owned();
	let volume = run("mountvol.exe", &[&format!(r"{drive}\"), "/L"])?;
	let guid = volume
		.split_once('{')
		.and_then(|(_, rest)| rest.split_once('}'))
		.map(|(g, _)| g.to_owned())
		.ok_or_else(|| {
			say!(
				"{drive} のごみ箱を確かめられないため、動かしていません",
				"the Recycle Bin of {drive} cannot be checked, so nothing was moved"
			)
		})?;
	let limits = parse_bin_limits(&run("reg.exe", &["query", &format!(r"{BIT_BUCKET}\{{{guid}}}")])?);
	if limits.nuke_on_delete {
		return Err(say!(
			"{drive} はごみ箱を使わない設定のため、動かしていません",
			"{drive} is set to not use the Recycle Bin, so nothing was moved"
		));
	}
	let root = PathBuf::from(format!(r"{drive}\"));
	let capacity = limits
		.max_bytes
		.or_else(|| crate::volumes::query_volume_space(&root).map(|(total, _)| total / DEFAULT_SHARE))
		.ok_or_else(|| {
			say!(
				"{drive} のごみ箱の上限を確かめられないため、動かしていません",
				"the size limit of the Recycle Bin of {drive} cannot be checked, so nothing was moved"
			)
		})?;
	let used = crate::executor::measure_recycle_bin_bytes(&root).unwrap_or(0);
	if used.saturating_add(bytes) > capacity {
		return Err(say!(
			"ごみ箱に入りきらないため、動かしていません（必要 {}、残り {}）。ごみ箱を空にするか、別ドライブへ移してください",
			"it does not fit in the Recycle Bin, so it was not moved (needs {}, {} left). Empty the Recycle Bin or move it to another drive",
			unstorage_core::format_bytes(bytes),
			unstorage_core::format_bytes(capacity.saturating_sub(used)),
		));
	}
	Ok(())
}

#[cfg(windows)]
#[derive(Debug, Default, PartialEq, Eq)]
struct BinLimits {
	max_bytes: Option<u64>,
	nuke_on_delete: bool,
}

#[cfg(windows)]
fn parse_bin_limits(reg_output: &str) -> BinLimits {
	let value = |name: &str| {
		reg_output.lines().find_map(|line| {
			let mut parts = line.split_whitespace();
			(parts.next()? == name && parts.next()? == "REG_DWORD")
				.then(|| u64::from_str_radix(parts.next()?.trim_start_matches("0x"), 16).ok())
				.flatten()
		})
	};
	BinLimits {
		max_bytes: value("MaxCapacity").map(|mib| mib.saturating_mul(1 << 20)),
		nuke_on_delete: value("NukeOnDelete").is_some_and(|v| v != 0),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	struct Fixture(PathBuf);

	impl Fixture {
		fn new(tag: &str) -> Self {
			let base = crate::test_dir().join(format!("unstorage_disposal_{tag}_{}", std::process::id()));
			let _ = fs::remove_dir_all(&base);
			fs::create_dir_all(&base).unwrap();
			Self(base)
		}
	}

	impl Drop for Fixture {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	#[test]
	#[cfg(target_os = "linux")]
	fn lock_ends_with_the_guard_even_if_a_child_still_has_the_descriptor() {
		let fx = Fixture::new("inherited");
		let path = fx.0.join("lock");
		let file = File::options().create_new(true).read(true).write(true).open(&path).unwrap();
		let guard = LockedFile::acquire(file).unwrap();
		let inherited = guard.0.try_clone().unwrap();
		let other = File::open(&path).unwrap();
		assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
		drop(guard);
		other.try_lock().unwrap();
		drop(inherited);
		other.unlock().unwrap();
	}

	#[test]
	fn a_running_build_keeps_its_output() {
		let fx = Fixture::new("build");
		let debug = fx.0.join("target").join("debug");
		let caches = debug.join("incremental");
		fs::create_dir_all(caches.join("app-1abc")).unwrap();
		fs::write(caches.join("app-1abc").join("a.bin"), "cache").unwrap();
		let lock = File::create(debug.join(".cargo-lock")).unwrap();
		let later = current_unix_secs() + 5;

		lock.lock().unwrap();
		for item in [&caches, &debug, &fx.0.join("target")] {
			assert!(
				plan_disposal(item, &Scanned::on_disk(item, later), Part::Whole)
					.unwrap_err()
					.contains("a build is running"),
				"{}",
				item.display()
			);
		}
		lock.unlock().unwrap();

		// A build started during the removal waits for it.
		let plan = plan_disposal(&caches, &Scanned::on_disk(&caches, later), Part::Whole).unwrap();
		assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
		assert_eq!(remove_unit(&plan.units[0], &plan.seen), (5, 0));
		drop(plan);
		lock.try_lock().unwrap();
		lock.unlock().unwrap();
		assert!(plan_disposal(&fx.0.join("target"), &Scanned::on_disk(&fx.0.join("target"), later), Part::Whole).is_ok());
	}

	#[test]
	fn new_project_marker_blocks_a_sibling_but_not_loose_downloads() {
		let fx = Fixture::new("projects");
		for (folder, block) in [("film", true), ("Downloads", false), ("Temp", false), ("tmp", false)] {
			let base = fx.0.join(folder);
			fs::create_dir_all(&base).unwrap();
			let item = base.join("raw.png");
			fs::write(&item, b"frame").unwrap();
			assert!(check_owner(&item).is_ok());
			fs::write(base.join("edit.prproj"), b"project").unwrap();
			assert_eq!(check_owner(&item).is_err(), block);
		}
	}
	#[test]
	fn newly_installed_game_blocks_actions_even_on_unchanged_sibling() {
		let fx = Fixture::new("managed");
		let item = fx.0.join("assets");
		fs::create_dir_all(&item).unwrap();
		let path = item.join("x.dat");
		fs::write(&path, b"keep").unwrap();
		let scanned = Scanned::on_disk(&item, current_unix_secs() + 10);
		fs::create_dir(fx.0.join(".egstore")).unwrap();
		assert!(plan_disposal(&item, &scanned, Part::Whole).is_err());
		assert!(check_move(&item, &scanned).is_err());
		assert_eq!(fs::read(path).unwrap(), b"keep");
	}
	#[test]
	fn repository_or_later_change_keeps_the_whole_item() {
		let fx = Fixture::new("keep");
		let item = fx.0.join("cache");
		fs::create_dir_all(item.join("tool").join(".git")).unwrap();
		fs::write(item.join("tool").join("source.txt"), "mine").unwrap();
		let now = current_unix_secs();
		assert!(
			plan_disposal(&item, &Scanned::on_disk(&item, now + 5), Part::Whole)
				.unwrap_err()
				.contains(".git")
		);
		fs::remove_dir(item.join("tool").join(".git")).unwrap();
		assert!(plan_disposal(&item, &Scanned::on_disk(&item, now - 3600), Part::Whole).is_err());
		assert!(plan_disposal(&item, &Scanned::on_disk(&item, 0), Part::Whole).is_err());
		assert!(item.join("tool").join("source.txt").exists());
		let plan = plan_disposal(&item, &Scanned::on_disk(&item, now + 5), Part::Whole).unwrap();
		assert_eq!((plan.units.len(), plan.bytes), (1, 4));
	}

	#[test]
	fn recent_temp_files_stay() {
		let fx = Fixture::new("temp");
		let temp = fx.0.join("Temp");
		fs::create_dir_all(temp.join("running-app")).unwrap();
		fs::write(temp.join("running-app").join("state"), "live").unwrap();
		assert!(plan_disposal(&temp, &Scanned::on_disk(&temp, current_unix_secs() + 5), Part::Whole).is_err());
		assert!(temp.join("running-app").join("state").exists());
	}

	#[test]
	fn whatever_is_picked_inside_temp_follows_the_same_rule() {
		let fx = Fixture::new("temp-parts");
		let temp = fx.0.join("AppData").join("Local").join("Temp");
		let sessions = temp.join("tool").join("sessions");
		for name in ["live", "done"] {
			fs::create_dir_all(sessions.join(name).join("work")).unwrap();
			fs::write(sessions.join(name).join("notes.txt"), name).unwrap();
			fs::write(sessions.join(name).join("work").join("a.bin"), "12345").unwrap();
		}
		// All of it is new, so nothing goes, whichever level was picked.
		let later = current_unix_secs() + 5;
		for picked in [
			&temp,
			&temp.join("tool"),
			&sessions,
			&sessions.join("done"),
			&sessions.join("done").join("work"),
		] {
			let refused = plan_disposal(picked, &Scanned::on_disk(picked, later), Part::Whole).unwrap_err();
			assert!(refused.contains("within the last 7 days"), "{refused}");
		}

		// Seen from a later day, only `live` was used since.
		let used = SystemTime::now() + std::time::Duration::from_secs(3600);
		let file = File::options().write(true).open(sessions.join("live").join("notes.txt")).unwrap();
		file.set_modified(used).unwrap();
		for (picked, depth) in [(&temp, 0), (&temp.join("tool"), 1), (&sessions, 2)] {
			let mut plan = Disposal::default();
			let scanned = Scanned::on_disk(picked, later);
			let rule = Rule {
				cutoff_unix_secs: later,
				allow_repositories: false,
				scanned: Some(&scanned),
			};
			take_idle(picked, depth, rule, &mut plan);
			assert_eq!(plan.units, [sessions.join("done")]);
			assert!(matches!(&plan.kept[..], [KeepReason::RecentlyUsed(_)]));
		}
	}

	#[test]
	fn a_folder_that_stays_in_one_piece_keeps_every_part_of_it() {
		let fx = Fixture::new("temp-piece");
		let temp = fx.0.join("AppData").join("Local").join("Temp");
		let (app, data) = (temp.join("app"), temp.join("app").join("data"));
		fs::create_dir_all(&data).unwrap();
		fs::write(data.join("old.bin"), "12345").unwrap();
		let later = current_unix_secs() + 5;
		// Nothing but folders in `app`: each of them is judged on its own.
		keep_whole_folders_together(&data, 2, later).unwrap();
		// A file next to them ties them together, as long as anything in `app` is in use.
		fs::write(app.join("lock"), "live").unwrap();
		let used = SystemTime::now() + std::time::Duration::from_secs(3600);
		let lock = File::options().write(true).open(app.join("lock")).unwrap();
		lock.set_modified(used).unwrap();
		for (picked, depth) in [(&data, 2), (&data.join("old.bin"), 3)] {
			let kept = keep_whole_folders_together(picked, depth, later).unwrap_err();
			assert_eq!(kept, KeepReason::RecentlyUsed(app.join("lock")));
		}
		keep_whole_folders_together(&data, 2, later + 7200).unwrap();
		fs::create_dir(app.join(".git")).unwrap();
		assert!(matches!(
			keep_whole_folders_together(&data, 2, later + 7200),
			Err(KeepReason::RepositoryInside(_))
		));
	}

	#[test]
	fn a_build_is_noticed_from_far_below_and_far_above() {
		let fx = Fixture::new("far-lock");
		let project = fx.0.join("app");
		let profile = project.join("target").join("x86_64-unknown-linux-gnu").join("debug");
		let deep = profile.join("incremental").join("app-1").join("s-1");
		fs::create_dir_all(&deep).unwrap();
		fs::write(deep.join("a.bin"), "12345").unwrap();
		let lock = File::create(profile.join(".cargo-lock")).unwrap();
		lock.lock().unwrap();
		let later = current_unix_secs() + 5;
		for picked in [&deep.join("a.bin"), &deep, &project] {
			assert!(
				plan_disposal(picked, &Scanned::on_disk(picked, later), Part::Whole)
					.unwrap_err()
					.contains("a build is running")
			);
			assert!(
				check_move(picked, &Scanned::on_disk(picked, later))
					.unwrap_err()
					.contains("a build is running")
			);
		}
		lock.unlock().unwrap();
		assert!(plan_disposal(&project, &Scanned::on_disk(&project, later), Part::Whole).is_ok());
	}

	#[cfg(windows)]
	#[test]
	fn junction_is_removed_without_touching_its_target() {
		let fx = Fixture::new("junction");
		let precious = fx.0.join("precious");
		let item = fx.0.join("node_modules");
		fs::create_dir_all(&precious).unwrap();
		fs::create_dir_all(&item).unwrap();
		fs::write(precious.join("keep.txt"), "keep").unwrap();
		let made = std::process::Command::new("cmd")
			.args(["/C", "mklink", "/J"])
			.arg(item.join("link"))
			.arg(&precious)
			.output()
			.unwrap();
		assert!(made.status.success());
		let plan = plan_disposal(&item, &Scanned::on_disk(&item, current_unix_secs() + 5), Part::Whole).unwrap();
		assert_eq!(remove_unit(&plan.units[0], &plan.seen), (0, 0));
		assert!(!item.exists());
		assert_eq!(fs::read_to_string(precious.join("keep.txt")).unwrap(), "keep");
	}

	#[cfg(windows)]
	#[test]
	fn reads_recycle_bin_limits() {
		let text = "\r\nHKEY_CURRENT_USER\\X\r\n    MaxCapacity    REG_DWORD    0x799\r\n    NukeOnDelete    REG_DWORD    0x1\r\n";
		assert_eq!(
			parse_bin_limits(text),
			BinLimits {
				max_bytes: Some(0x799 << 20),
				nuke_on_delete: true
			}
		);
		assert_eq!(parse_bin_limits("ERROR"), BinLimits::default());
	}

	#[test]
	fn old_builds_go_one_by_one_and_never_during_a_build() {
		use crate::old_builds::tests::Profile;
		let p = Profile::new("dispose");
		p.add("app", 1, 0, &[]);
		let old = p.add("app", 2, 9, &[]);
		let changed = p.add("lib", 3, 9, &[]);
		let later = current_unix_secs() + 5;
		fs::write(changed.join("note.txt"), "mine").unwrap();
		File::options()
			.write(true)
			.open(changed.join("note.txt"))
			.unwrap()
			.set_modified(SystemTime::now() + std::time::Duration::from_secs(60))
			.unwrap();
		let plan = plan_disposal(&p.build(), &Scanned::on_disk(&p.build(), later), Part::OldBuilds).unwrap();
		assert_eq!(plan.units, [old]);
		assert!(matches!(&plan.kept[..], [KeepReason::ChangedSinceScan(_)]));
		drop(plan);

		let lock = File::options().write(true).open(p.build().with_file_name(".cargo-lock")).unwrap();
		lock.lock().unwrap();
		assert!(
			plan_disposal(&p.build(), &Scanned::on_disk(&p.build(), later), Part::OldBuilds)
				.unwrap_err()
				.contains("a build is running")
		);
	}

	#[test]
	fn a_whole_build_folder_keeps_builds_waiting_while_it_goes() {
		use crate::old_builds::tests::Profile;
		let p = Profile::new("whole-lock");
		p.add("app", 1, 9, &[]);
		let profile = p.build().parent().unwrap().to_path_buf();
		let lock = profile.join(".cargo-lock");
		let plan = plan_disposal(&profile, &Scanned::on_disk(&profile, current_unix_secs() + 5), Part::Whole).unwrap();
		assert!(matches!(
			File::options().write(true).open(&lock).unwrap().try_lock(),
			Err(TryLockError::WouldBlock)
		));
		// Holding the lock must not keep the folder itself from going.
		assert_eq!(remove_unit(&plan.units[0], &plan.seen).1, 0);
		assert!(!profile.exists());
	}

	#[test]
	fn a_large_folder_goes_completely_or_not_at_all() {
		let area = Fixture::new("large");
		let item = area.0.join("item");
		for i in 0..60 {
			let dir = item.join(format!("a{i}")).join("deep").join("er");
			fs::create_dir_all(&dir).unwrap();
			for j in 0..10 {
				fs::write(dir.join(format!("{j}.o")), b"1234").unwrap();
			}
		}
		for j in 0..700 {
			fs::write(item.join(format!("{j}.o")), b"12").unwrap();
		}
		let all = 60 * 10 * 4 + 700 * 2;
		let now = current_unix_secs();
		let repo = item.join("a59").join("deep").join(".git");
		fs::create_dir(&repo).unwrap();
		assert_eq!(inspect(&item, now + 5, false), Err(KeepReason::RepositoryInside(repo.clone())));
		fs::remove_dir(&repo).unwrap();
		assert_eq!(inspect(&item, now + 5, false), Ok(all));

		// A file in use stays with the folders around it, and counts once.
		#[cfg(windows)]
		{
			use std::os::windows::fs::OpenOptionsExt;
			let busy = item.join("a7").join("deep").join("er").join("3.o");
			let open = File::options().read(true).share_mode(0).open(&busy).unwrap();
			assert_eq!(remove_unit(&item, &Seen::look(&item).unwrap()), (all - 4, 1));
			drop(open);
			assert_eq!(fs::read(&busy).unwrap(), b"1234");
			assert_eq!(fs::read_dir(&item).unwrap().count(), 1);
			assert_eq!(remove_unit(&item, &Seen::look(&item).unwrap()), (4, 0));
		}
		#[cfg(not(windows))]
		assert_eq!(remove_unit(&item, &Seen::look(&item).unwrap()), (all, 0));
		assert!(!item.exists());
	}

	#[test]
	fn something_else_in_the_place_of_what_was_scanned_stays() {
		let fx = Fixture::new("replaced");
		for (item, other) in [("a.bin", "old.bin"), ("cache", "old")] {
			let (item, other) = (fx.0.join(item), fx.0.join(other));
			if item.extension().is_some() {
				fs::write(&item, "cache").unwrap();
				fs::write(&other, "my own older file").unwrap();
			} else {
				fs::create_dir(&item).unwrap();
				fs::write(item.join("x"), "cache").unwrap();
				fs::create_dir(&other).unwrap();
				fs::write(other.join("x"), "mine, and older").unwrap();
			}
			let scanned = Scanned::on_disk(&item, current_unix_secs() + 5);
			assert!(plan_disposal(&item, &scanned, Part::Whole).is_ok());
			fs::rename(&item, fx.0.join("away")).unwrap();
			fs::rename(&other, &item).unwrap();
			assert!(
				plan_disposal(&item, &scanned, Part::Whole)
					.unwrap_err()
					.contains("changed after the scan")
			);
			assert!(check_move(&item, &scanned).is_err());
			let away = fx.0.join("away");
			let _ = fs::remove_file(&away).or_else(|_| fs::remove_dir_all(&away));
		}
	}

	#[test]
	fn what_comes_or_changes_after_the_check_stays() {
		let fx = Fixture::new("late");
		let item = fx.0.join("item");
		fs::create_dir_all(item.join("a")).unwrap();
		fs::create_dir_all(item.join("b")).unwrap();
		for name in ["a/1", "a/2", "a/4", "b/3"] {
			fs::write(item.join(name), "1234").unwrap();
		}
		let scanned = current_unix_secs() + 5;
		let plan = plan_disposal(&item, &Scanned::on_disk(&item, scanned), Part::Whole).unwrap();

		let touched = File::options().write(true).open(item.join("a").join("1")).unwrap();
		touched
			.set_modified(SystemTime::now() + std::time::Duration::from_secs(60))
			.unwrap();
		// Moved in: its dates are as old as those of the rest.
		fs::write(fx.0.join("mine.txt"), "mine").unwrap();
		fs::rename(fx.0.join("mine.txt"), item.join("a").join("mine.txt")).unwrap();
		fs::create_dir(item.join("new")).unwrap();
		// Swapped for another file of the same name, just as old.
		let swapped = item.join("a").join("4");
		fs::write(fx.0.join("older"), "other").unwrap();
		fs::rename(fx.0.join("older"), &swapped).unwrap();

		assert_eq!(remove_unit(&item, &plan.seen), (8, 4));
		assert_eq!(fs::read_to_string(&swapped).unwrap(), "other");
		assert_eq!(fs::read_to_string(item.join("a").join("mine.txt")).unwrap(), "mine");
		assert!(item.join("a").join("1").exists() && item.join("new").exists());
		assert!(!item.join("a").join("2").exists() && !item.join("b").exists());
	}
}

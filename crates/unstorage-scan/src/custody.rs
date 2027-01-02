//! Seven-day custody: cleanup items are renamed into a holding folder on the same volume instead of being deleted.
//!
//! Layout: `<root>/<id>/custody.json` plus `<root>/<id>/payload/<n>/<original name>`. The record is written before the
//! first rename, so an interrupted run never leaves a payload whose origin is unknown. Nothing here overwrites an
//! existing file, and links are never followed.

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};
use unstorage_core::{CUSTODY_DIR_NAME, pick, say};

use crate::archive::number;
use crate::disposal::{LockedFile, Part, Seen, current_unix_secs, inspect, lock, look_at_all, plan_disposal, remove_unit};
use crate::executor::{is_symlink_or_reparse, refuse_protected_path};
use crate::scanned::Scanned;

pub const CUSTODY_DAYS: i64 = 7;
const LOCK_FILE: &str = "custody.lock";
const RECORD_FILE: &str = "custody.json";
const ROOTS_FILE: &str = "custody-roots.txt";

/// One held cleanup item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustodyEntry {
	dir: PathBuf,
	/// Path the user cleaned up (for a shared cache container, the container itself).
	pub original: PathBuf,
	pub held_at_unix_secs: i64,
	pub expires_at_unix_secs: i64,
	pub bytes: u64,
	/// Stays until the user decides: it could not go back, or it changed in custody.
	pub kept: bool,
	/// Original path of each payload slot, by slot number.
	units: Vec<PathBuf>,
	/// See [`Held::seal`]. Without one, nothing shows that the item is still the same,
	/// so it never goes by itself: held by an earlier version, or cut off while it was being held.
	seal: Option<u64>,
}

/// One look at everything held.
struct Held {
	/// Digest of names, sizes, dates, and numbers of the files.
	seal: u64,
	/// Every entry the digest was made from.
	seen: Seen,
	is_as_checked: bool,
}

/// What the digest of a held item takes from one entry besides its name.
enum Facts {
	/// Dates of folders change when a part in use is released later, so only files carry one.
	Folder,
	/// Size, both dates, and the number.
	File([Vec<u8>; 4]),
}

impl Facts {
	fn of(path: &Path, meta: &fs::Metadata) -> Option<Self> {
		if meta.is_dir() && !is_symlink_or_reparse(meta) {
			return Some(Self::Folder);
		}
		let nanos = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
		Some(Self::File([
			meta.len().to_le_bytes().to_vec(),
			nanos(meta.modified().ok()?).to_le_bytes().to_vec(),
			meta.created().map_or(0, nanos).to_le_bytes().to_vec(),
			// Another file may have all of the above in common. On drives without numbers, that has to do.
			number(path, meta).unwrap_or(0).to_le_bytes().to_vec(),
		]))
	}
}

/// Whether nothing is there. A path that cannot be read is something.
fn is_gone(path: &Path) -> bool {
	fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

impl CustodyEntry {
	#[must_use]
	pub fn id(&self) -> String {
		self.dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
	}

	#[must_use]
	pub fn folder(&self) -> &Path {
		&self.dir
	}

	/// Full days until the item is released, rounded up; `0` once it is due.
	#[must_use]
	pub fn days_left(&self, now_unix_secs: i64) -> i64 {
		(self.expires_at_unix_secs - now_unix_secs + 86_399).div_euclid(86_400).max(0)
	}

	/// A clock that jumped behind the hold time never makes an item due, and neither does time alone once it is kept.
	#[must_use]
	pub fn is_due(&self, now_unix_secs: i64) -> bool {
		!self.kept && now_unix_secs >= self.held_at_unix_secs && now_unix_secs >= self.expires_at_unix_secs
	}

	fn slot(&self, index: usize) -> PathBuf {
		self.dir.join("payload").join(index.to_string())
	}

	fn stored(&self, index: usize) -> Option<PathBuf> {
		Some(self.slot(index).join(self.units.get(index)?.file_name()?))
	}

	/// Everything held, if all of it is as it was. `None` once anything changed, or when that cannot be told.
	fn unchanged(&self) -> Option<Seen> {
		let seal = self.seal?;
		self.look(None).filter(|now| now.seal == seal).map(|now| now.seen)
	}

	/// Everything held as it is now. `None` when a part cannot be read. `checked` is what was noted at the original places.
	fn look(&self, checked: Option<&Seen>) -> Option<Held> {
		let mut held = Held {
			seal: 0,
			seen: Seen::default(),
			is_as_checked: true,
		};
		// FNV-1a: the value is kept on disk, so it must stay the same in every version.
		let mut hash = 0xcbf2_9ce4_8422_2325_u64;
		let mut add = |bytes: &[u8]| {
			for &b in bytes.iter().chain(&[0xff]) {
				hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
			}
		};
		for (i, unit) in self.units.iter().enumerate() {
			let stored = self.stored(i)?;
			// A slot that went back or never came is empty. Anything else has to be readable.
			if is_gone(&stored) {
				continue;
			}
			let is_as_checked = AtomicBool::new(true);
			let found = Mutex::new(Vec::new());
			look_at_all(&stored, |path, meta| {
				let below = path.strip_prefix(&stored).ok()?;
				let origin = if below.as_os_str().is_empty() {
					unit.clone()
				} else {
					unit.join(below)
				};
				is_as_checked.fetch_and(checked.is_none_or(|seen| seen.covers(&origin, meta)), Relaxed);
				let one = (path.to_path_buf(), Seen::digest(path, meta), Facts::of(path, meta)?);
				lock(&found).push(one);
				Some(())
			})?;
			held.is_as_checked &= is_as_checked.into_inner();
			// The threads find things in any order, but the digest needs always the same one.
			let mut inside: HashMap<PathBuf, Vec<(PathBuf, Facts)>> = HashMap::new();
			for (path, digest, facts) in found.into_inner().unwrap_or_else(PoisonError::into_inner) {
				held.seen.insert(digest);
				inside.entry(path.parent()?.to_path_buf()).or_default().push((path, facts));
			}
			let mut open = inside.remove(&self.slot(i))?;
			while let Some((path, facts)) = open.pop() {
				add(path.strip_prefix(&self.dir).ok()?.as_os_str().as_encoded_bytes());
				if let Facts::File(numbers) = facts {
					for n in &numbers {
						add(n);
					}
				} else if let Some(mut entries) = inside.remove(&path) {
					entries.sort_by(|a, b| a.0.cmp(&b.0));
					open.append(&mut entries);
				}
			}
		}
		held.seal = hash;
		Some(held)
	}

	fn keep(&mut self) -> Result<(), String> {
		if !self.kept {
			self.kept = true;
			write_record(self)?;
		}
		Ok(())
	}

	/// Slots that still hold something, as `(slot, stored path, original path)`.
	fn present(&self) -> Vec<(usize, PathBuf, &Path)> {
		self.units
			.iter()
			.enumerate()
			.filter_map(|(i, original)| {
				let stored = self.stored(i)?;
				(!is_gone(&stored)).then_some((i, stored, original.as_path()))
			})
			.collect()
	}
}

/// What [`CustodyStore::hold`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldReport {
	pub entry: CustodyEntry,
	/// Entries that could not be moved because another process holds them.
	pub locked_count: usize,
	/// Entries of a shared cache container deliberately left in place.
	pub kept_count: usize,
}

/// Totals of a release pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseReport {
	pub freed_bytes: u64,
	pub released: Vec<PathBuf>,
	pub in_use_count: usize,
}

/// Per-user custody storage.
#[derive(Debug, Clone)]
pub struct CustodyStore {
	home: PathBuf,
}

impl CustodyStore {
	/// Storage below the per-user application data folder.
	#[must_use]
	pub fn for_user() -> Option<Self> {
		#[cfg(windows)]
		let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
		#[cfg(not(windows))]
		let base = std::env::var_os("XDG_DATA_HOME")
			.map(PathBuf::from)
			.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")));
		base.filter(|b| b.is_absolute()).map(|b| Self::at(b.join("UNStorage")))
	}

	#[must_use]
	pub const fn at(home: PathBuf) -> Self {
		Self { home }
	}

	/// Moves `target` into custody without copying a byte.
	///
	/// # Errors
	/// Returns a reason while leaving everything in place when the path is protected, anything inside changed after the
	/// scan, or the volume offers no place to hold it.
	pub fn hold(&self, target: &Path, scanned: &Scanned) -> Result<HoldReport, String> {
		self.hold_part(target, scanned, Part::Whole)
	}

	pub(crate) fn hold_part(&self, target: &Path, scanned: &Scanned, part: Part) -> Result<HoldReport, String> {
		refuse_protected_path(target)?;
		crate::organize::plain_folder(target.parent().ok_or("missing parent")?)?;
		let mut plan = plan_disposal(target, scanned, part)?;
		let root = self.root_for(target)?;
		if root.starts_with(target) {
			return Err(say!(
				"`{}` には預かり場所が入っているため、動かしていません",
				"`{}` contains the custody folder, so nothing was moved",
				target.display()
			));
		}
		let now = current_unix_secs();
		let mut entry = CustodyEntry {
			dir: create_entry_dir(&root, now)?,
			original: target.to_path_buf(),
			held_at_unix_secs: now,
			expires_at_unix_secs: now + CUSTODY_DAYS * 86_400,
			bytes: plan.bytes,
			units: std::mem::take(&mut plan.units),
			kept: false,
			seal: None,
		};
		let guard = lock_folder(&entry.dir)?;
		if let Err(e) = write_record(&entry).and_then(|()| self.remember_root(&root)) {
			discard_empty_entry(&entry, guard);
			return Err(e);
		}

		// Windows cannot rename a folder with an open file in it.
		#[cfg(windows)]
		plan.inner_locks.clear();
		let mut first_error = None;
		let mut locked_count = 0_usize;
		for (i, original) in entry.units.iter().enumerate() {
			let moved = entry.stored(i).ok_or_else(|| "no file name".to_owned()).and_then(|stored| {
				ensure_plain_dir(&entry.slot(i))
					.and_then(|()| fs::rename(original, stored))
					.map_err(|e| e.to_string())
			});
			if let Err(e) = moved {
				first_error.get_or_insert(e);
				locked_count += 1;
				let _ = fs::remove_dir(entry.slot(i));
			}
		}
		if locked_count == entry.units.len() {
			discard_empty_entry(&entry, guard);
			return Err(say!(
				"`{}` は使用中のため預かれませんでした: {}",
				"`{}` is in use and could not be put in custody: {}",
				target.display(),
				first_error.unwrap_or_default()
			));
		}
		if locked_count > 0 {
			entry.bytes = entry
				.present()
				.iter()
				.map(|(_, stored, _)| inspect(stored, i64::MAX, true).unwrap_or(0))
				.sum();
		}
		// Something may have come between the check and the move. Then time alone never deletes this item. One look answers
		// both questions, so nothing can come in between.
		let now = entry.look(Some(&plan.seen));
		entry.kept = now.as_ref().is_none_or(|now| !now.is_as_checked);
		entry.seal = now.map(|now| now.seal);
		// The first record already names every origin. Should this fail, the item stays until the user decides.
		let _ = write_record(&entry);
		Ok(HoldReport {
			entry,
			locked_count,
			kept_count: plan.kept.len(),
		})
	}

	/// Every readable entry that still holds something, soonest release first.
	#[must_use]
	pub fn entries(&self) -> Vec<CustodyEntry> {
		let mut found: Vec<CustodyEntry> = self
			.known_roots()
			.iter()
			.filter_map(|root| fs::read_dir(root).ok())
			.flat_map(Iterator::flatten)
			.filter_map(|d| read_record(&d.path()))
			.filter(|e| !e.present().is_empty())
			.collect();
		found.sort_by(|a, b| a.expires_at_unix_secs.cmp(&b.expires_at_unix_secs).then_with(|| a.dir.cmp(&b.dir)));
		found
	}

	/// Moves an entry back to where it came from. Existing files are never replaced.
	///
	/// # Errors
	/// Returns a reason when at least one part could not go back; that part stays in custody and is no longer released on its own.
	pub fn restore(&self, entry: &CustodyEntry) -> Result<(), String> {
		self.restore_to(entry, &entry.original)
	}

	/// Extend a live deadline by seven days or suspend automatic expiry permanently.
	///
	/// # Errors
	/// Refuses stale records and never resumes an item held for safety.
	pub fn postpone(&self, entry: &CustodyEntry, indefinitely: bool) -> Result<(), String> {
		let _guard = self.lock_current(entry)?;
		let mut next = entry.clone();
		if indefinitely {
			return next.keep();
		}
		if next.kept {
			return Err(say!("自動解放は停止中です", "automatic expiry is suspended"));
		}
		next.expires_at_unix_secs = next.expires_at_unix_secs.max(current_unix_secs()).saturating_add(7 * 86_400);
		write_record(&next)
	}

	/// Restore to a new absolute name on the same volume, preserving the relative layout.
	///
	/// # Errors
	/// Refuses conflicting paths, redirections and destinations inside custody.
	pub fn restore_to(&self, entry: &CustodyEntry, destination: &Path) -> Result<(), String> {
		let guard = self.lock_current(entry)?;
		if destination != entry.original
			&& (!destination.is_absolute()
				|| destination.file_name().is_none()
				|| cfg!(windows)
					&& destination.components().any(
						|p| matches!(p,Component::Normal(s) if s.to_string_lossy().ends_with(['.',' '])||s.to_string_lossy().contains(':')),
					)
				|| destination.components().any(|p| {
					matches!(p, Component::ParentDir | Component::CurDir)
						|| p.as_os_str().eq_ignore_ascii_case(std::ffi::OsStr::new(CUSTODY_DIR_NAME))
				})
				|| entry.dir.parent().is_none_or(|root| destination.starts_with(root))
				|| entry.units.iter().any(|u| !u.starts_with(&entry.original))
				|| unstorage_core::protection::Protection::load().blocks(destination, true))
		{
			return Err(say!("別の復元先を指定してください", "choose another restore destination"));
		}
		// Persist the user's decision before the first move, even if restoration is interrupted.
		entry.clone().keep()?;
		// A partial hold has no single root to rename. Reserve it before moving the first unit.
		if destination != entry.original && entry.units.iter().all(|unit| unit != &entry.original) {
			ensure_plain_dir(destination.parent().ok_or("missing parent")?)
				.and_then(|()| fs::create_dir(destination))
				.map_err(|e| say!("新しい復元先を作成できません: {e}", "cannot create a new restore destination: {e}"))?;
		}
		let parts = entry.present();
		let mut problems = Vec::new();
		for (i, stored, source) in parts {
			let redirected;
			let original = if destination == entry.original {
				source
			} else {
				let suffix = source.strip_prefix(&entry.original).map_err(|e| e.to_string())?;
				redirected = if suffix.as_os_str().is_empty() {
					destination.to_owned()
				} else {
					destination.join(suffix)
				};
				&redirected
			};
			if fs::symlink_metadata(original).is_ok() {
				problems.push(say!(
					"元の場所に新しい物があるため、預かったままにしました（{}）",
					"something new is in its original place, so it stays in custody ({})",
					original.display()
				));
				continue;
			}
			let moved = original
				.parent()
				.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))
				.and_then(ensure_plain_dir)
				.and_then(|()| restore_new(&stored, original));
			match moved {
				Ok(()) => {
					let _ = fs::remove_dir(entry.slot(i));
				}
				Err(e) => problems.push(say!(
					"戻せませんでした（{}）: {e}",
					"could not be moved back ({}): {e}",
					original.display()
				)),
			}
		}
		if entry.present().is_empty() {
			discard_empty_entry(entry, guard);
		}
		if let Some(first) = problems.first() {
			return Err(if problems.len() > 1 {
				say!("{first} ほか {} 件", "{first}, and {} more", problems.len() - 1)
			} else {
				first.clone()
			});
		}
		Ok(())
	}

	/// Permanently deletes an entry. Parts in use stay in custody together with their record.
	///
	/// # Errors
	/// Returns a reason when the entry does not belong to this store, or when it cannot be read completely.
	pub fn release(&self, entry: &CustodyEntry) -> Result<ReleaseReport, String> {
		let guard = self.lock_current(entry)?;
		let now = entry.look(None).ok_or_else(|| {
			say!(
				"`{}` の中に読めない物があるため、消していません",
				"something in `{}` cannot be read, so nothing was deleted",
				entry.original.display()
			)
		})?;
		Ok(Self::release_seen(entry, &now.seen, guard))
	}

	/// Only what was `seen` goes; anything that came since then stays.
	fn release_seen(entry: &CustodyEntry, seen: &Seen, guard: LockedFile) -> ReleaseReport {
		let mut report = ReleaseReport::default();
		for (i, stored, _) in entry.present() {
			let (freed, left) = remove_unit(&stored, seen);
			report.freed_bytes = report.freed_bytes.saturating_add(freed);
			report.in_use_count += left;
			let _ = fs::remove_dir(entry.slot(i));
		}
		if entry.present().is_empty() {
			discard_empty_entry(entry, guard);
			report.released.push(entry.original.clone());
		} else {
			let mut rest = entry.clone();
			// Parts in use are tried again next time. Something that came or changed meanwhile waits for the user.
			let now = rest.look(None);
			rest.kept |= now.as_ref().is_none_or(|now| !seen.covers_all_of(&now.seen));
			rest.seal = now.map(|now| now.seal);
			let _ = write_record(&rest);
		}
		report
	}

	/// Releases every entry whose seven days are over, except items that changed in custody. Those stay from now on.
	#[must_use]
	pub fn release_due(&self, now_unix_secs: i64) -> ReleaseReport {
		self.release_candidates(self.entries(), now_unix_secs)
	}

	fn release_candidates(&self, candidates: Vec<CustodyEntry>, now_unix_secs: i64) -> ReleaseReport {
		let mut total = ReleaseReport::default();
		for mut entry in candidates.into_iter().filter(|e| e.is_due(now_unix_secs)) {
			// A restore may have finished or marked this entry kept since enumeration.
			let Ok(guard) = self.lock_current(&entry) else {
				continue;
			};
			let Some(seen) = entry.unchanged() else {
				let _ = entry.keep();
				continue;
			};
			let one = Self::release_seen(&entry, &seen, guard);
			total.freed_bytes = total.freed_bytes.saturating_add(one.freed_bytes);
			total.in_use_count += one.in_use_count;
			total.released.extend(one.released);
		}
		total
	}

	fn lock_current(&self, entry: &CustodyEntry) -> Result<LockedFile, String> {
		self.ensure_owned(entry)?;
		let guard = lock_folder(&entry.dir)?;
		if read_record(&entry.dir).as_ref() != Some(entry) || entry.present().is_empty() {
			return Err(say!(
				"預かり内容が変わりました。一覧を確認してください",
				"the item changed; check the custody list"
			));
		}
		Ok(guard)
	}

	fn home_root(&self) -> PathBuf {
		self.home.join(CUSTODY_DIR_NAME)
	}

	#[cfg(windows)]
	fn root_for(&self, target: &Path) -> Result<PathBuf, String> {
		let drive_of = |p: &Path| match p.components().next() {
			Some(Component::Prefix(prefix)) => match prefix.kind() {
				std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) => Some(char::from(d.to_ascii_uppercase())),
				_ => None,
			},
			_ => None,
		};
		let drive = drive_of(target).ok_or_else(|| {
			say!(
				"`{}` のある場所では預かれないため、動かしていません",
				"nothing can be held where `{}` is, so it was not moved",
				target.display()
			)
		})?;
		if drive_of(&self.home) == Some(drive) {
			return Ok(self.home_root());
		}
		let user = std::env::var("USERNAME")
			.ok()
			.filter(|u| !u.is_empty() && !u.contains(['/', '\\', ':']) && u != "." && u != "..")
			.ok_or(pick(
				"利用者の名前が分からないため、預かり場所を作れません",
				"the user name is unknown, so there is no custody folder",
			))?;
		Ok(PathBuf::from(format!(r"{drive}:\")).join(CUSTODY_DIR_NAME).join(user))
	}

	/// Renaming works only within one file system, so items elsewhere are held at the top of their own.
	#[cfg(not(windows))]
	fn root_for(&self, target: &Path) -> Result<PathBuf, String> {
		use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
		let nearest = |p: &Path| p.ancestors().find_map(|a| fs::metadata(a).ok());
		let home = nearest(&self.home).ok_or(pick(
			"預かり場所のあるドライブを確かめられません",
			"the drive of the custody folder cannot be checked",
		))?;
		let device = fs::symlink_metadata(target)
			.map_err(|e| say!("`{}` を確かめられません: {e}", "`{}` cannot be checked: {e}", target.display()))?
			.dev();
		if device == home.dev() {
			return Ok(self.home_root());
		}
		let top = target
			.ancestors()
			.take_while(|a| fs::symlink_metadata(a).is_ok_and(|m| m.dev() == device))
			.last()
			.ok_or_else(|| {
				say!(
					"`{}` のあるドライブを確かめられません",
					"the drive of `{}` cannot be checked",
					target.display()
				)
			})?;
		// Nobody else may look into it or put anything there, even at the top of a shared `/tmp`.
		let root = top.join(format!("{CUSTODY_DIR_NAME}-{}", home.uid())).join(CUSTODY_DIR_NAME);
		let own = root.parent().unwrap_or(&root);
		let _ = fs::DirBuilder::new().mode(0o700).create(own);
		let is_private = fs::symlink_metadata(own).is_ok_and(|m| m.is_dir() && m.uid() == home.uid() && m.mode().trailing_zeros() >= 6);
		if is_private {
			Ok(root)
		} else {
			Err(say!(
				"`{}` に預かり場所を作れないため、動かしていません。別ドライブへ移すか、完全に削除してください",
				"no custody folder can be made in `{}`, so nothing was moved. Move it to another drive or delete it permanently",
				top.display()
			))
		}
	}

	fn known_roots(&self) -> Vec<PathBuf> {
		let mut roots = vec![self.home_root()];
		if let Ok(text) = fs::read_to_string(self.home.join(ROOTS_FILE)) {
			for root in text.lines().map(PathBuf::from) {
				let is_custody = root.is_absolute() && root.components().any(|c| c.as_os_str() == CUSTODY_DIR_NAME);
				if is_custody && !roots.contains(&root) {
					roots.push(root);
				}
			}
		}
		roots
	}

	fn remember_root(&self, root: &Path) -> Result<(), String> {
		if self.known_roots().iter().any(|r| r == root) {
			return Ok(());
		}
		let line = root.to_str().ok_or(pick(
			"預かり場所の名前を記録できません",
			"the name of the custody folder cannot be recorded",
		))?;
		fs::create_dir_all(&self.home)
			.and_then(|()| fs::OpenOptions::new().create(true).append(true).open(self.home.join(ROOTS_FILE)))
			.and_then(|mut f| writeln!(f, "{line}"))
			.map_err(|e| say!("預かり場所を記録できません: {e}", "the custody folder cannot be recorded: {e}"))
	}

	/// Refuses anything that is not a plain folder directly below a known root, so a redirected folder is never emptied.
	fn ensure_owned(&self, entry: &CustodyEntry) -> Result<(), String> {
		let parent_known = entry.dir.parent().is_some_and(|p| self.known_roots().iter().any(|r| r == p));
		let mut folders = vec![entry.dir.clone(), entry.dir.join("payload")];
		folders.extend((0..entry.units.len()).map(|i| entry.slot(i)));
		let plain = folders
			.iter()
			.filter_map(|f| fs::symlink_metadata(f).ok())
			.all(|m| m.is_dir() && !is_symlink_or_reparse(&m));
		if parent_known && plain && crate::organize::plain_folder(&entry.dir).is_ok() {
			Ok(())
		} else {
			Err(say!(
				"`{}` は預かり場所として確かめられません",
				"`{}` is not a known custody folder",
				entry.dir.display()
			))
		}
	}
}

// Do not create a missing descendant until its existing ancestors have been checked.
fn ensure_plain_dir(path: &Path) -> std::io::Result<()> {
	let mut missing = Vec::new();
	for dir in path.ancestors() {
		match fs::symlink_metadata(dir) {
			Ok(_) => {
				crate::organize::plain_folder(dir).map_err(std::io::Error::other)?;
				break;
			}
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing.push(dir),
			Err(e) => return Err(e),
		}
	}
	for dir in missing.into_iter().rev() {
		fs::create_dir(dir)?;
	}
	crate::organize::plain_folder(path).map_err(std::io::Error::other)
}

fn restore_new(from: &Path, to: &Path) -> std::io::Result<()> {
	let meta = fs::symlink_metadata(from)?;
	if is_symlink_or_reparse(&meta) {
		return Err(std::io::ErrorKind::InvalidInput.into());
	}
	#[cfg(target_os = "linux")]
	{
		use rustix::fs::{CWD, RenameFlags, renameat_with};
		renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
		Ok(())
	}
	#[cfg(not(target_os = "linux"))]
	{
		// Windows refuses directory replacement. For files, reserve the name
		// atomically. An interrupted unlink leaves the kept copy intact.
		if meta.is_dir() {
			return fs::rename(from, to);
		}
		fs::hard_link(from, to)?;
		fs::remove_file(from)
	}
}

fn create_entry_dir(root: &Path, now: i64) -> Result<PathBuf, String> {
	ensure_plain_dir(root).map_err(|e| {
		say!(
			"預かり場所 `{}` を作れません: {e}",
			"the custody folder `{}` cannot be made: {e}",
			root.display()
		)
	})?;
	for seq in 0..10_000_u32 {
		let dir = root.join(format!("{now}-{seq}"));
		match fs::create_dir(&dir) {
			Ok(()) => return Ok(dir),
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
			Err(e) => {
				return Err(say!(
					"預かり場所 `{}` に書けません: {e}",
					"cannot write to the custody folder `{}`: {e}",
					root.display()
				));
			}
		}
	}
	Err(say!(
		"預かり場所 `{}` に空きの番号がありません",
		"the custody folder `{}` has no free number",
		root.display()
	))
}

// Separate handles coordinate threads and processes. The record itself is replaced on every write.
fn lock_folder(dir: &Path) -> Result<LockedFile, String> {
	let file = fs::File::options()
		.read(true)
		.write(true)
		.create(true)
		.truncate(false)
		.open(dir.join(LOCK_FILE))
		.map_err(|e| say!("預かり項目を開けません: {e}", "cannot open the custody item: {e}"))?;
	LockedFile::acquire(file).map_err(|e| match e {
		fs::TryLockError::WouldBlock => say!("この預かり項目は処理中です", "this custody item is already being processed"),
		fs::TryLockError::Error(e) => say!("預かり項目をロックできません: {e}", "cannot lock the custody item: {e}"),
	})
}

/// Removes the record and the now empty folders. Non-recursive on purpose: anything unexpected keeps its folder.
fn discard_empty_entry(entry: &CustodyEntry, guard: LockedFile) {
	for i in 0..entry.units.len() {
		let _ = fs::remove_dir(entry.slot(i));
	}
	let _ = fs::remove_dir(entry.dir.join("payload"));
	if !entry.dir.join("payload").exists() {
		let _ = fs::remove_file(entry.dir.join(RECORD_FILE));
		drop(guard);
		let _ = fs::remove_file(entry.dir.join(LOCK_FILE));
		let _ = fs::remove_dir(&entry.dir);
	}
}

fn write_record(entry: &CustodyEntry) -> Result<(), String> {
	let as_text = |p: &Path| {
		p.to_str().map(str::to_owned).ok_or_else(|| {
			say!(
				"名前を記録できないため、動かしていません（{}）",
				"the name cannot be recorded, so it was not moved ({})",
				p.display()
			)
		})
	};
	let units = entry.units.iter().map(|u| as_text(u)).collect::<Result<Vec<_>, _>>()?;
	let record = json!({
		"version": 1,
		"original": as_text(&entry.original)?,
		"held_at": entry.held_at_unix_secs,
		"expires_at": entry.expires_at_unix_secs,
		"bytes": entry.bytes,
		"units": units,
		"kept": entry.kept,
		"seal": entry.seal.map(|s| format!("{s:016x}")),
	});
	let partial = entry.dir.join(format!("custody.{}.tmp", std::process::id()));
	let file = fs::File::create_new(&partial).map_err(|e| e.to_string())?;
	let written = Ok(file)
		.and_then(|mut f| {
			f.write_all(format!("{record:#}").as_bytes())?;
			f.sync_all()
		})
		.and_then(|()| fs::rename(&partial, entry.dir.join(RECORD_FILE)));
	written.map_err(|e| {
		let _ = fs::remove_file(&partial);
		say!(
			"預かりの記録を書けないため、動かしていません: {e}",
			"the custody record cannot be written, so nothing was moved: {e}"
		)
	})
}

fn read_record(dir: &Path) -> Option<CustodyEntry> {
	let record: Value = serde_json::from_str(&fs::read_to_string(dir.join(RECORD_FILE)).ok()?).ok()?;
	if record.get("version")?.as_u64()? != 1 {
		return None;
	}
	let units: Vec<PathBuf> = record
		.get("units")?
		.as_array()?
		.iter()
		.map(|u| u.as_str().map(PathBuf::from))
		.collect::<Option<_>>()?;
	let original = PathBuf::from(record.get("original")?.as_str()?);
	let is_plain = |p: &PathBuf| {
		p.is_absolute() && p.file_name().is_some() && p.components().all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
	};
	(is_plain(&original) && units.iter().all(is_plain)).then_some(CustodyEntry {
		dir: dir.to_path_buf(),
		original,
		held_at_unix_secs: record.get("held_at")?.as_i64()?,
		expires_at_unix_secs: record.get("expires_at")?.as_i64()?,
		bytes: record.get("bytes")?.as_u64()?,
		kept: record.get("kept").and_then(Value::as_bool).unwrap_or(false),
		units,
		seal: record
			.get("seal")
			.and_then(Value::as_str)
			.and_then(|s| u64::from_str_radix(s, 16).ok()),
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	struct Fixture {
		base: PathBuf,
		store: CustodyStore,
	}

	impl Fixture {
		fn new(tag: &str) -> Self {
			let base = crate::test_dir().join(format!("unstorage_custody_{tag}_{}", std::process::id()));
			let _ = fs::remove_dir_all(&base);
			fs::create_dir_all(base.join("work").join("cache").join("deep")).unwrap();
			fs::write(base.join("work").join("cache").join("deep").join("a.bin"), "12345").unwrap();
			let store = CustodyStore::at(base.join("home"));
			Self { base, store }
		}

		fn cache(&self) -> PathBuf {
			self.base.join("work").join("cache")
		}

		fn hold(&self) -> CustodyEntry {
			self.store
				.hold(&self.cache(), &Scanned::on_disk(&self.cache(), i64::MAX))
				.unwrap()
				.entry
		}
	}

	impl Drop for Fixture {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.base);
		}
	}

	#[test]
	fn deadline_and_alternate_restore_recheck_the_record() {
		let fx = Fixture::new("postpone");
		let entry = fx.hold();
		fx.store.postpone(&entry, false).unwrap();
		assert!(fx.store.release(&entry).is_err());
		let next = fx.store.entries().pop().unwrap();
		assert_eq!(next.expires_at_unix_secs - entry.expires_at_unix_secs, 604_800);
		fx.store.postpone(&next, true).unwrap();
		let kept = fx.store.entries().pop().unwrap();
		assert!(!kept.is_due(i64::MAX));
		assert!(fx.store.postpone(&kept, false).is_err());
		fs::write(fx.cache(), "new").unwrap();
		let dest = fx.base.join("recovered");
		fx.store.restore_to(&kept, &dest).unwrap();
		assert_eq!(fs::read(dest.join("deep/a.bin")).unwrap(), b"12345");
		assert_eq!(fs::read(fx.cache()).unwrap(), b"new");
	}

	#[test]
	fn restore_does_not_replace_an_existing_file() {
		let fx = Fixture::new("file_conflict");
		let a = fx.base.join("a");
		let b = fx.base.join("b");
		fs::write(&a, b"held").unwrap();
		fs::write(&b, b"new").unwrap();
		assert!(restore_new(&a, &b).is_err());
		assert_eq!(fs::read(a).unwrap(), b"held");
		assert_eq!(fs::read(b).unwrap(), b"new");
	}

	#[cfg(unix)]
	#[test]
	fn redirected_restore_keeps_payload_and_never_creates_descendants() {
		let fx = Fixture::new("redirect");
		let entry = fx.hold();
		let parent = fx.base.join("work");
		fs::remove_dir(&parent).unwrap();
		let other = fx.base.join("other");
		fs::create_dir(&other).unwrap();
		std::os::unix::fs::symlink(&other, &parent).unwrap();
		assert!(fx.store.restore(&entry).is_err());
		assert!(ensure_plain_dir(&parent.join("missing")).is_err());
		assert_eq!(fs::read_dir(other).unwrap().count(), 0);
		assert!(fx.store.entries()[0].kept);
		assert_eq!(fx.store.release_due(i64::MAX), ReleaseReport::default());
	}

	#[test]
	fn held_item_comes_back_unchanged() {
		let fx = Fixture::new("roundtrip");
		let entry = fx.hold();
		assert!(!fx.cache().exists());
		assert_eq!(entry.bytes, 5);
		assert_eq!(fx.store.entries(), vec![entry.clone()]);
		// The whole parent folder may be gone by then.
		fs::remove_dir(fx.base.join("work")).unwrap();
		fx.store.restore(&entry).unwrap();
		assert_eq!(fs::read_to_string(fx.cache().join("deep").join("a.bin")).unwrap(), "12345");
		assert!(fx.store.entries().is_empty() && !entry.folder().exists());
	}

	#[test]
	fn restore_and_expiry_have_only_one_winner() {
		let fx = Fixture::new("race");
		let entry = fx.hold();
		let other = CustodyStore::at(fx.base.join("home"));
		let candidates = other.entries();
		let start = std::sync::Barrier::new(2);
		let (restored, report) = std::thread::scope(|scope| {
			let expiry = scope.spawn(|| {
				start.wait();
				other.release_candidates(candidates, i64::MAX)
			});
			start.wait();
			(fx.store.restore(&entry).is_ok(), expiry.join().unwrap())
		});
		if restored {
			assert_eq!(report, ReleaseReport::default());
			assert_eq!(fs::read(fx.cache().join("deep/a.bin")).unwrap(), b"12345");
		} else {
			assert_eq!(report.released, vec![entry.original]);
			assert!(!fx.cache().exists());
		}
		assert_eq!(fx.store.entries(), Vec::<CustodyEntry>::new());
	}

	#[test]
	fn busy_items_are_skipped_until_the_lock_is_released() {
		let fx = Fixture::new("busy");
		let entry = fx.hold();
		let other = CustodyStore::at(fx.base.join("home"));
		let guard = fx.store.lock_current(&entry).unwrap();
		assert!(other.restore(&entry).is_err());
		assert!(other.release(&entry).is_err());
		assert_eq!(other.release_due(i64::MAX), ReleaseReport::default());
		assert_eq!(other.entries(), vec![entry.clone()]);
		drop(guard);
		assert_eq!(other.release_due(i64::MAX).released, vec![entry.original.clone()]);
		assert!(fx.store.restore(&entry).is_err());
		assert!(fx.store.release(&entry).is_err());
	}

	#[test]
	fn stale_expiry_list_respects_a_failed_restore() {
		let fx = Fixture::new("stale-expiry");
		let entry = fx.hold();
		let candidates = fx.store.entries();
		fs::create_dir(fx.cache()).unwrap();
		assert!(fx.store.restore(&entry).is_err());
		assert!(fx.store.entries()[0].kept);
		assert_eq!(fx.store.release_candidates(candidates, i64::MAX), ReleaseReport::default());
		assert_eq!(fs::read(entry.stored(0).unwrap().join("deep/a.bin")).unwrap(), b"12345");
	}

	#[test]
	fn restore_never_replaces_something_new() {
		let fx = Fixture::new("conflict");
		let entry = fx.hold();
		fs::create_dir(fx.cache()).unwrap();
		fs::write(fx.cache().join("new.txt"), "new").unwrap();
		assert!(fx.store.restore(&entry).is_err());
		assert_eq!(fs::read_to_string(fx.cache().join("new.txt")).unwrap(), "new");
		assert_eq!(fx.store.entries().len(), 1);
	}

	#[test]
	fn time_never_takes_what_could_not_go_back_or_changed() {
		const LATER: i64 = 8 * 86_400;
		let fx = Fixture::new("kept");
		fx.hold();
		let now = current_unix_secs();
		let entry = fx.store.entries().remove(0);
		// The same length, only newer.
		let file = entry.present()[0].1.join("deep").join("a.bin");
		let at = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
		fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
		assert_eq!(fx.store.release_due(now + LATER), ReleaseReport::default());
		assert!(fx.store.entries()[0].kept && file.exists());

		let fx = Fixture::new("stuck");
		let entry = fx.hold();
		fs::create_dir(fx.cache()).unwrap();
		assert!(fx.store.restore(&entry).is_err());
		assert_eq!(fx.store.release_due(now + LATER), ReleaseReport::default());
		// The user may still let it go.
		assert_eq!(fx.store.release(&fx.store.entries()[0]).unwrap().released.len(), 1);
	}

	#[test]
	fn an_item_without_a_digest_waits_for_the_user() {
		let fx = Fixture::new("unsealed");
		fx.hold();
		let mut entry = fx.store.entries().remove(0);
		entry.seal = None;
		write_record(&entry).unwrap();
		assert_eq!(fx.store.release_due(current_unix_secs() + 8 * 86_400), ReleaseReport::default());
		assert!(fx.store.entries()[0].kept);
		assert_eq!(fx.store.release(&fx.store.entries()[0]).unwrap().released.len(), 1);
	}

	/// The digest as earlier versions made it. Items they hold must still count as unchanged.
	fn seal_in_order(entry: &CustodyEntry) -> u64 {
		let mut hash = 0xcbf2_9ce4_8422_2325_u64;
		let mut add = |bytes: &[u8]| {
			for &b in bytes.iter().chain(&[0xff]) {
				hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
			}
		};
		for (_, stored, _) in entry.present() {
			let mut open = vec![stored];
			while let Some(path) = open.pop() {
				add(path.strip_prefix(&entry.dir).unwrap().as_os_str().as_encoded_bytes());
				let meta = fs::symlink_metadata(&path).unwrap();
				if meta.is_dir() {
					let mut inside: Vec<PathBuf> = fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()).collect();
					inside.sort();
					open.extend(inside);
				} else {
					let nanos = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
					add(&meta.len().to_le_bytes());
					add(&nanos(meta.modified().unwrap()).to_le_bytes());
					add(&meta.created().map_or(0, nanos).to_le_bytes());
					add(&number(&path, &meta).unwrap_or(0).to_le_bytes());
				}
			}
		}
		hash
	}

	#[test]
	fn the_digest_does_not_depend_on_the_order_of_the_threads() {
		let fx = Fixture::new("order");
		for folder in 0..60 {
			let at = fx.cache().join(format!("d{}", folder % 7)).join(format!("s{folder}"));
			fs::create_dir_all(at.join("empty")).unwrap();
			for file in 0..if folder == 5 { 300 } else { 9 } {
				fs::write(at.join(format!("f{file}.o")), "x").unwrap();
			}
			fs::write(at.with_extension("txt"), "beside").unwrap();
		}
		let entry = fx.hold();
		assert!(!entry.kept);
		assert_eq!(entry.seal, Some(seal_in_order(&entry)));
		assert!(entry.unchanged().is_some());
	}

	#[test]
	fn what_arrives_during_a_release_stays() {
		let fx = Fixture::new("arrives");
		fx.hold();
		let entry = fx.store.entries().remove(0);
		let seen = entry.unchanged().unwrap();
		let late = entry.present()[0].1.join("deep").join("late.txt");
		fs::write(&late, "mine").unwrap();
		assert!(!seen.covers_all_of(&entry.look(None).unwrap().seen));
		let report = CustodyStore::release_seen(&entry, &seen, fx.store.lock_current(&entry).unwrap());
		assert!(report.in_use_count > 0 && report.released.is_empty());
		assert_eq!(fs::read_to_string(&late).unwrap(), "mine");
		assert!(fx.store.entries()[0].kept);
	}

	#[test]
	fn what_came_between_the_check_and_the_move_never_goes_by_time() {
		let fx = Fixture::new("between");
		let cache = fx.cache();
		let plan = plan_disposal(&cache, &Scanned::on_disk(&cache, i64::MAX), Part::Whole).unwrap();
		let entry = fx.hold();
		assert!(!entry.kept && entry.look(Some(&plan.seen)).unwrap().is_as_checked);
		fs::write(entry.present()[0].1.join("late.txt"), "mine").unwrap();
		assert!(!entry.look(Some(&plan.seen)).unwrap().is_as_checked);
	}

	#[test]
	fn another_file_of_the_same_size_and_date_never_goes_by_time() {
		let fx = Fixture::new("twin");
		let entry = fx.hold();
		let file = entry.present()[0].1.join("deep").join("a.bin");
		let meta = fs::metadata(&file).unwrap();
		let other = file.with_file_name("other.bin");
		fs::write(&other, vec![b'Z'; usize::try_from(meta.len()).unwrap()]).unwrap();
		let opened = fs::File::options().write(true).open(&other).unwrap();
		opened.set_modified(meta.modified().unwrap()).unwrap();
		drop(opened);
		fs::rename(&other, &file).unwrap();
		assert_eq!(fx.store.release_due(i64::MAX).released, Vec::<PathBuf>::new());
		assert!(file.exists() && fx.store.entries()[0].kept);
	}

	#[test]
	fn an_older_file_put_in_the_place_of_another_is_noticed() {
		let fx = Fixture::new("swapped");
		fx.hold();
		let entry = fx.store.entries().remove(0);
		assert!(entry.unchanged().is_some());
		let file = entry.present()[0].1.join("deep").join("a.bin");
		fs::write(&file, "mine").unwrap();
		let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
		fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
		assert_eq!(fx.store.release_due(current_unix_secs() + 8 * 86_400), ReleaseReport::default());
		assert!(fx.store.entries()[0].kept && file.exists());
	}

	#[test]
	fn only_due_items_are_released() {
		let fx = Fixture::new("due");
		let entry = fx.hold();
		let held = entry.held_at_unix_secs;
		assert_eq!((entry.days_left(held), entry.days_left(held + 6 * 86_400 + 1)), (7, 1));
		for not_due in [held - 86_400, held, held + CUSTODY_DAYS * 86_400 - 1] {
			assert_eq!(fx.store.release_due(not_due), ReleaseReport::default());
			assert_eq!(fx.store.entries().len(), 1);
		}
		let done = fx.store.release_due(held + CUSTODY_DAYS * 86_400);
		assert_eq!((done.freed_bytes, done.released.len()), (5, 1));
		assert!(fx.store.entries().is_empty() && !entry.folder().exists());
	}

	#[test]
	fn changed_item_is_not_held() {
		let fx = Fixture::new("changed");
		assert!(fx.store.hold(&fx.cache(), &Scanned::on_disk(&fx.cache(), 1_000_000)).is_err());
		assert!(fx.cache().join("deep").join("a.bin").exists());
		assert_eq!(fx.store.entries(), []);
	}

	#[test]
	fn record_without_payload_or_from_elsewhere_is_harmless() {
		let fx = Fixture::new("foreign");
		let entry = fx.hold();
		let outside = CustodyEntry {
			kept: false,
			dir: fx.base.join("elsewhere"),
			..entry.clone()
		};
		fs::create_dir_all(outside.slot(0).join("cache")).unwrap();
		assert!(fx.store.release(&outside).is_err());
		assert!(outside.slot(0).join("cache").exists());
		fs::write(entry.folder().join(RECORD_FILE), "broken").unwrap();
		assert_eq!(fx.store.entries(), []);
		assert_eq!(fx.store.release_due(i64::MAX), ReleaseReport::default());
		assert!(entry.slot(0).join("cache").join("deep").join("a.bin").exists());
	}

	/// Run on purpose with `UNSTORAGE_TEST_DRIVE=Y: cargo test -- --ignored other_drive`; needs a writable spare drive.
	#[cfg(windows)]
	#[test]
	#[ignore = "needs a second drive letter"]
	fn other_drive_holds_items_at_its_own_root() {
		let drive = PathBuf::from(format!(r"{}\", std::env::var("UNSTORAGE_TEST_DRIVE").unwrap()));
		let fx = Fixture::new("drive");
		let item = drive.join("unstorage-test").join("cache");
		fs::create_dir_all(&item).unwrap();
		fs::write(item.join("a.bin"), "123").unwrap();
		let entry = fx.store.hold(&item, &Scanned::on_disk(&item, i64::MAX)).unwrap().entry;
		assert!(!item.exists() && entry.folder().starts_with(drive.join(CUSTODY_DIR_NAME)));
		assert_eq!(fx.store.entries(), vec![entry.clone()]);
		fx.store.restore(&entry).unwrap();
		assert_eq!(fs::read_to_string(item.join("a.bin")).unwrap(), "123");
		let again = fx.store.hold(&item, &Scanned::on_disk(&item, i64::MAX)).unwrap().entry;
		assert_eq!(fx.store.release(&again).unwrap().freed_bytes, 3);
		assert_eq!(fx.store.entries(), []);
		fs::remove_dir(drive.join("unstorage-test")).unwrap();
	}

	#[cfg(windows)]
	#[test]
	fn item_in_use_stays_where_it_is() {
		use std::os::windows::fs::OpenOptionsExt;
		let fx = Fixture::new("locked");
		let file = fx.cache().join("deep").join("a.bin");
		let held_open = fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
		assert!(fx.store.hold(&fx.cache(), &Scanned::on_disk(&fx.cache(), i64::MAX)).is_err());
		assert!(file.exists() && fx.store.entries().is_empty());
		drop(held_open);
		assert_eq!(fx.hold().bytes, 5);
	}

	#[test]
	fn alternate_group_restore_requires_an_unused_name() {
		use crate::old_builds::tests::Profile;
		let p = Profile::new("restore_group");
		p.add("app", 1, 0, &[]);
		p.add("app", 2, 9, &[]);
		p.add("lib", 3, 9, &[]);
		let store = CustodyStore::at(p.0.join("home"));
		let held = store
			.hold_part(&p.build(), &Scanned::on_disk(&p.build(), current_unix_secs() + 5), Part::OldBuilds)
			.unwrap()
			.entry;
		assert_eq!(held.present().len(), 2);
		let dest = p.0.join("existing");
		fs::create_dir(&dest).unwrap();
		assert!(store.restore_to(&held, &dest).is_err());
		assert_eq!(dest.read_dir().unwrap().count(), 0);
		assert_eq!(held.present().len(), 2);
		let fresh = p.0.join("fresh");
		store.restore_to(&store.entries()[0], &fresh).unwrap();
		assert_eq!(fresh.read_dir().unwrap().count(), 2);
	}

	#[test]
	fn old_builds_are_held_together_and_go_back_to_their_places() {
		use crate::old_builds::tests::Profile;
		let p = Profile::new("custody");
		let used = p.add("app", 1, 0, &[]);
		let old = [p.add("app", 2, 9, &[]), p.add("lib", 3, 9, &[])];
		let store = CustodyStore::at(p.0.join("home"));
		let held = store
			.hold_part(&p.build(), &Scanned::on_disk(&p.build(), current_unix_secs() + 5), Part::OldBuilds)
			.unwrap();
		assert_eq!(held.entry.units.len(), 2);
		assert!(used.exists() && old.iter().all(|o| !o.exists()));
		store.restore(&held.entry).unwrap();
		assert!(old.iter().all(|o| o.join("out/lib.rlib").exists()));
	}
}

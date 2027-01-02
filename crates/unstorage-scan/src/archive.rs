//! Moves items to another volume: copy, compare with the original once more, and only then remove the original.
//!
//! Only what was copied is ever removed. Anything that appears in the original meanwhile stays where it is.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use unstorage_core::say;

use crate::disposal::Seen;
use crate::executor::is_symlink_or_reparse;

/// Enough to tell one entry from another that took its place.
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
	/// Size and date. Folders have none, because those change with everything inside.
	file: Option<(u64, SystemTime)>,
	created: Option<SystemTime>,
	/// Its number in the file system. A new file soon after another of the same name gets that one's creation date.
	number: Option<u64>,
}

/// What an original looked like when it was copied. Folders come after everything inside them.
#[derive(Debug, PartialEq, Eq)]
struct Copied {
	source: PathBuf,
	destination: PathBuf,
	before: State,
	/// What the finished copy looked like. `None` when it is gone, or when what is there now was not made here.
	arrived: Option<State>,
}

impl Copied {
	/// Whether the copy is still the one that was made here.
	fn is_in_place(&self) -> bool {
		self.arrived.is_some() && look(&self.destination).ok() == self.arrived
	}

	const fn is_file(&self) -> bool {
		self.before.file.is_some()
	}
}

/// A finished copy whose original still exists.
#[derive(Debug, Default)]
pub(crate) struct VerifiedCopy {
	copied: Vec<Copied>,
}

/// What became of an original after its copy was finished.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Moved {
	/// Lengths of the files that went.
	pub bytes: u64,
	/// Entries that had to stay.
	pub left_count: usize,
}

/// Copies `source` to `destination`, which must not exist, and checks that the original did not change meanwhile.
/// Anything there that `checked` does not cover ends the copy: nobody has agreed to move it.
/// After a failure the original is untouched and the unfinished copy is gone.
pub(crate) fn copy_and_verify(source: &Path, destination: &Path, checked: &Seen) -> Result<VerifiedCopy, String> {
	let mut copy = VerifiedCopy::default();
	let device = device(&stat(source)?);
	let done = copy
		.add(source, destination, device, checked)
		.and_then(|()| copy.ensure_unchanged(source));
	match done {
		Ok(()) => Ok(copy),
		Err(e) => {
			// A file that somebody else put in the place of a copy is not ours to remove.
			for c in copy.copied.iter().filter(|c| c.is_in_place()) {
				let _ = remove(&c.destination, c.is_file());
			}
			Err(say!("{e}。元はそのまま残しました", "{e}. The original stays as it was"))
		}
	}
}

impl VerifiedCopy {
	fn add(&mut self, source: &Path, destination: &Path, device: Option<u64>, checked: &Seen) -> Result<(), String> {
		let meta = stat(source)?;
		if is_symlink_or_reparse(&meta) || self::device(&meta) != device {
			return Err(say!(
				"リンクや別のドライブが中にあるため、写せません（{}）",
				"cannot be copied because it holds a link or another drive ({})",
				source.display()
			));
		}
		if !checked.covers(source, &meta) {
			return Err(say!(
				"確かめた後に増えたか、変わりました（{}）",
				"new or changed since the check ({})",
				source.display()
			));
		}
		// Names that differ only in case are one name on most Windows drives. Never write over the first one.
		if fs::symlink_metadata(destination).is_ok() {
			return Err(say!(
				"同じ名前の物がもうあるため、写せません（{}）",
				"something of that name is already there ({})",
				destination.display()
			));
		}
		let problem = |e| say!("写せませんでした（{}）: {e}", "could not be copied ({}): {e}", source.display());
		if meta.is_dir() {
			let before = state(source, &meta)?;
			fs::create_dir(destination).map_err(problem)?;
			let arrived = Some(look(destination)?);
			let inside = fs::read_dir(source).and_then(Iterator::collect::<std::io::Result<Vec<_>>>);
			let done = inside.map_err(problem).and_then(|entries| {
				entries
					.iter()
					.try_for_each(|e| self.add(&e.path(), &destination.join(e.file_name()), device, checked))
			});
			self.copied.push(Copied {
				source: source.to_path_buf(),
				destination: destination.to_path_buf(),
				before,
				arrived,
			});
			return done;
		}
		let before = state(source, &meta)?;
		// The number tells later whether what lies there is the file made here, or one that somebody else put there.
		let (mut output, made) = make_empty(destination).map_err(problem)?;
		let done = fill(&mut output, source, destination, &meta);
		let arrived = look(destination).ok().filter(|now| now.number == made);
		let is_complete = arrived.as_ref().and_then(|a| a.file).is_some_and(|(len, _)| len == meta.len());
		self.copied.push(Copied {
			source: source.to_path_buf(),
			destination: destination.to_path_buf(),
			before,
			arrived,
		});
		if done.map_err(problem)? != meta.len() || !is_complete {
			return Err(say!(
				"写した大きさが元と違います（{}）",
				"the copy has another size than the original ({})",
				source.display()
			));
		}
		Ok(())
	}

	fn ensure_unchanged(&self, source: &Path) -> Result<(), String> {
		for c in &self.copied {
			if look(&c.source)? != c.before {
				return Err(say!(
					"写している間に元が変わりました（{}）",
					"the original changed while it was copied ({})",
					c.source.display()
				));
			}
			if !c.is_in_place() {
				return Err(say!(
					"写した先が変わったか、無くなりました（{}）",
					"the copy changed or is gone ({})",
					c.destination.display()
				));
			}
		}
		let now = count(source)?;
		if now == self.copied.len() {
			Ok(())
		} else {
			Err(say!(
				"写している間に中身が増えたか減りました（{}）",
				"something came or went while it was copied ({})",
				source.display()
			))
		}
	}

	pub(crate) const fn len(&self) -> usize {
		self.copied.len()
	}

	/// Removes the original, item by item and only what is still the same on both sides.
	pub(crate) fn remove_original(&self) -> Moved {
		let mut moved = Moved::default();
		for c in &self.copied {
			let is_same = look(&c.source).is_ok_and(|now| now == c.before) && c.is_in_place();
			if !is_same || remove(&c.source, c.is_file()).is_err() {
				moved.left_count += 1;
			} else {
				moved.bytes += c.before.file.map_or(0, |(len, _)| len);
			}
		}
		moved
	}
}

fn remove(path: &Path, is_file: bool) -> std::io::Result<()> {
	if is_file { fs::remove_file(path) } else { fs::remove_dir(path) }
}

fn stat(path: &Path) -> Result<fs::Metadata, String> {
	fs::symlink_metadata(path).map_err(|e| say!("確かめられません（{}）: {e}", "cannot be checked ({}): {e}", path.display()))
}

fn look(path: &Path) -> Result<State, String> {
	state(path, &stat(path)?)
}

fn state(path: &Path, meta: &fs::Metadata) -> Result<State, String> {
	if is_symlink_or_reparse(meta) {
		return Err(say!("リンクに変わっています", "it has become a link"));
	}
	let file = if meta.is_dir() {
		None
	} else {
		Some((meta.len(), meta.modified().map_err(|e| e.to_string())?))
	};
	let number = number(path, meta);
	// The share of WSL2 gives a folder a new creation date whenever something in it goes. Its number tells enough.
	let is_known = file.is_none() && number.is_some();
	Ok(State {
		file,
		created: if is_known { None } else { meta.created().ok() },
		number,
	})
}

#[cfg(unix)]
fn fill(output: &mut fs::File, source: &Path, _: &Path, meta: &fs::Metadata) -> std::io::Result<u64> {
	let count = std::io::copy(&mut fs::File::open(source)?, output)?;
	output.set_modified(meta.modified()?)?;
	output.set_permissions(meta.permissions())?;
	output.sync_all()?;
	Ok(count)
}
#[cfg(windows)]
fn fill(_: &mut fs::File, source: &Path, destination: &Path, _: &fs::Metadata) -> std::io::Result<u64> {
	// Keep the destination locked against rename while native copy preserves alternate streams.
	fs::copy(source, destination)
}
/// Keep the exclusive creation handle alive through the identity check.
fn make_empty(path: &Path) -> std::io::Result<(fs::File, Option<u64>)> {
	let mut options = fs::File::options();
	#[cfg(windows)]
	std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 3);
	let file = options.write(true).create_new(true).open(path)?;
	#[cfg(windows)]
	let number = winapi_util::file::information(&file).ok().map(|i| i.file_index());
	#[cfg(unix)]
	let number = Some(std::os::unix::fs::MetadataExt::ino(&file.metadata()?));
	Ok((file, number))
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn number(_: &Path, meta: &fs::Metadata) -> Option<u64> {
	Some(std::os::unix::fs::MetadataExt::ino(meta))
}

/// `None` on drives that number nothing.
#[cfg(windows)]
pub(crate) fn number(path: &Path, _: &fs::Metadata) -> Option<u64> {
	identity(path).map(|(number, _)| number)
}

/// The number of a file or folder on its drive, and how many names it has.
#[cfg(windows)]
pub(crate) fn identity(path: &Path) -> Option<(u64, u64)> {
	object_identity(path).map(|(_, id, links)| (id, links))
}

#[cfg(windows)]
pub(crate) fn object_identity(path: &Path) -> Option<(u64, u64, u64)> {
	use std::os::windows::fs::OpenOptionsExt;
	const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
	const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

	// Asks for no access at all, so a file in use can be looked at, too.
	let file = fs::OpenOptions::new()
		.access_mode(0)
		.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
		.open(path)
		.ok()?;
	let info = winapi_util::file::information(&file).ok()?;
	Some((info.volume_serial_number(), info.file_index(), info.number_of_links()))
}

fn count(path: &Path) -> Result<usize, String> {
	if !stat(path)?.is_dir() {
		return Ok(1);
	}
	let mut n = 1;
	for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
		n += count(&entry.map_err(|e| e.to_string())?.path())?;
	}
	Ok(n)
}

/// Number of the file system an entry lives on, where the system tells. Windows mounts are reparse points instead.
#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn device(meta: &fs::Metadata) -> Option<u64> {
	Some(std::os::unix::fs::MetadataExt::dev(meta))
}

#[cfg(not(unix))]
pub(crate) const fn device(_: &fs::Metadata) -> Option<u64> {
	None
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn replacement_cannot_receive_copy_bytes() {
		let f = Folder::new("replace");
		let path = f.0.join("reserved");
		let (mut file, _) = make_empty(&path).unwrap();
		#[cfg(windows)]
		assert!(fs::rename(&path, f.0.join("moved")).is_err());
		#[cfg(unix)]
		{
			fs::remove_file(&path).unwrap();
			fs::write(&path, "other").unwrap();
		}
		let src = f.0.join("src/a.txt");
		fill(&mut file, &src, &path, &fs::metadata(&src).unwrap()).unwrap();
		#[cfg(unix)]
		assert_eq!(fs::read(path).unwrap(), b"other");
	}
	#[test]
	fn what_changed_after_it_was_copied_stays() {
		let base = crate::test_dir().join(format!("unstorage_late_change_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let (from, to) = (base.join("from"), base.join("to"));
		fs::create_dir_all(&from).unwrap();
		fs::write(from.join("a.txt"), "a").unwrap();
		fs::write(from.join("b.txt"), "b").unwrap();
		let copy = copy_and_verify(&from, &to, &Seen::look(&from).unwrap()).unwrap();
		fs::write(from.join("b.txt"), "newer").unwrap();
		assert_eq!(copy.remove_original().left_count, 2);
		assert!(!from.join("a.txt").exists());
		assert_eq!(fs::read_to_string(from.join("b.txt")).unwrap(), "newer");

		// The copy is gone or was replaced before its original went: the original stays.
		let to = base.join("again");
		fs::write(from.join("c.txt"), "c").unwrap();
		let copy = copy_and_verify(&from, &to, &Seen::look(&from).unwrap()).unwrap();
		fs::remove_file(to.join("b.txt")).unwrap();
		fs::write(to.join("c.txt"), "somebody else's").unwrap();
		assert_eq!(copy.remove_original().left_count, 3);
		assert!(from.join("b.txt").exists() && from.join("c.txt").exists());

		// Not even the same size and date make another file the copy, and an empty folder counts, too.
		let to = base.join("third");
		fs::create_dir(from.join("empty")).unwrap();
		let copy = copy_and_verify(&from, &to, &Seen::look(&from).unwrap()).unwrap();
		let date = fs::metadata(to.join("c.txt")).unwrap().modified().unwrap();
		fs::rename(to.join("c.txt"), base.join("moved.txt")).unwrap();
		std::thread::sleep(std::time::Duration::from_millis(20));
		fs::write(base.join("other.txt"), "X").unwrap();
		fs::File::options()
			.write(true)
			.open(base.join("other.txt"))
			.unwrap()
			.set_modified(date)
			.unwrap();
		fs::rename(base.join("other.txt"), to.join("c.txt")).unwrap();
		fs::remove_dir(to.join("empty")).unwrap();
		assert_eq!(copy.remove_original().left_count, 3);
		assert!(from.join("c.txt").exists() && from.join("empty").exists() && !from.join("b.txt").exists());
		fs::remove_dir_all(&base).unwrap();
	}

	struct Folder(PathBuf);

	impl Folder {
		fn new(tag: &str) -> Self {
			let root = crate::test_dir().join(format!("unstorage-archive-{tag}-{}", std::process::id()));
			let _ = fs::remove_dir_all(&root);
			fs::create_dir_all(root.join("src").join("sub")).unwrap();
			fs::write(root.join("src").join("a.txt"), "a").unwrap();
			fs::write(root.join("src").join("sub").join("b.txt"), "bb").unwrap();
			Self(root)
		}
	}

	impl Drop for Folder {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	#[test]
	#[allow(clippy::permissions_set_readonly_false)]
	fn moves_everything_including_read_only_files() {
		let f = Folder::new("whole");
		let (src, dst) = (f.0.join("src"), f.0.join("dst"));
		let locked = src.join("sub").join("b.txt");
		let mut rights = fs::metadata(&locked).unwrap().permissions();
		rights.set_readonly(true);
		fs::set_permissions(&locked, rights).unwrap();
		assert_eq!(
			copy_and_verify(&src, &dst, &Seen::look(&src).unwrap())
				.unwrap()
				.remove_original()
				.left_count,
			0
		);
		assert!(!src.exists());
		assert_eq!(fs::read(dst.join("sub").join("b.txt")).unwrap(), b"bb");
		let mut rights = fs::metadata(dst.join("sub").join("b.txt")).unwrap().permissions();
		rights.set_readonly(false);
		fs::set_permissions(dst.join("sub").join("b.txt"), rights).unwrap();
	}

	#[test]
	fn a_change_during_the_copy_keeps_the_original() {
		let f = Folder::new("changed");
		let src = f.0.join("src");
		let mut copy = VerifiedCopy::default();
		copy.add(&src, &f.0.join("dst"), device(&stat(&src).unwrap()), &Seen::look(&src).unwrap())
			.unwrap();
		copy.ensure_unchanged(&src).unwrap();
		// Same length, new content.
		fs::write(src.join("a.txt"), "z").unwrap();
		let later = SystemTime::now() + std::time::Duration::from_millis(5);
		fs::File::options()
			.write(true)
			.open(src.join("a.txt"))
			.unwrap()
			.set_modified(later)
			.unwrap();
		assert!(copy.ensure_unchanged(&src).is_err());
	}

	#[test]
	fn what_appears_after_the_check_is_not_removed() {
		let f = Folder::new("late");
		let src = f.0.join("src");
		let copy = copy_and_verify(&src, &f.0.join("dst"), &Seen::look(&src).unwrap()).unwrap();
		fs::write(src.join("late.txt"), "new").unwrap();
		assert_eq!(copy.remove_original().left_count, 1);
		assert_eq!(fs::read(src.join("late.txt")).unwrap(), b"new");
	}

	#[test]
	fn what_came_after_the_check_ends_the_move() {
		let f = Folder::new("came");
		let (src, dst) = (f.0.join("src"), f.0.join("dst"));
		let checked = Seen::look(&src).unwrap();
		fs::write(src.join("late.txt"), "new").unwrap();
		assert!(copy_and_verify(&src, &dst, &checked).is_err());
		assert!(!dst.exists() && src.join("late.txt").exists() && src.join("a.txt").exists());
	}

	#[cfg(windows)]
	#[test]
	fn names_that_differ_only_in_case_are_never_merged() {
		let f = Folder::new("case");
		let src = f.0.join("mixed");
		fs::create_dir(&src).unwrap();
		let set = std::process::Command::new("fsutil")
			.args(["file", "setCaseSensitiveInfo"])
			.arg(&src)
			.arg("enable")
			.output()
			.unwrap();
		fs::write(src.join("Note.txt"), "one").unwrap();
		fs::write(src.join("note.txt"), "two").unwrap();
		if !set.status.success() || fs::read_dir(&src).unwrap().count() != 2 {
			return; // The drive of the temporary folder cannot tell such names apart.
		}
		assert!(copy_and_verify(&src, &f.0.join("dst"), &Seen::look(&src).unwrap()).is_err());
		assert!(!f.0.join("dst").exists());
		assert_eq!(fs::read_dir(&src).unwrap().count(), 2);
	}
}

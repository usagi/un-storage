//! Moves items to another volume: copy, compare with the original once more, and only then remove the original.
//!
//! Only what was copied is ever removed. Anything that appears in the original meanwhile stays where it is.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::executor::is_symlink_or_reparse;

/// What an original looked like when it was copied. Folders come after everything inside them.
#[derive(Debug, PartialEq, Eq)]
struct Copied {
	source: PathBuf,
	destination: PathBuf,
	file: Option<(u64, SystemTime)>,
	/// What the finished copy looked like. `None` for folders and for a copy that broke off.
	arrived: Option<(u64, SystemTime)>,
}

impl Copied {
	/// Whether the copy is still the one that was made here.
	fn is_in_place(&self) -> bool {
		self.file.is_none() || self.arrived.is_some() && stat(&self.destination).and_then(|m| state(&m)).ok() == self.arrived
	}
}

/// A finished copy whose original still exists.
#[derive(Debug, Default)]
pub(crate) struct VerifiedCopy {
	copied: Vec<Copied>,
}

/// Copies `source` to `destination`, which must not exist, and checks that the original did not change meanwhile.
/// After a failure the original is untouched and the unfinished copy is gone.
pub(crate) fn copy_and_verify(source: &Path, destination: &Path) -> Result<VerifiedCopy, String> {
	let mut copy = VerifiedCopy::default();
	let device = device(&stat(source)?);
	let done = copy.add(source, destination, device).and_then(|()| copy.ensure_unchanged(source));
	match done {
		Ok(()) => Ok(copy),
		Err(e) => {
			// A file that somebody else put in the place of a copy is not ours to remove.
			for c in copy.copied.iter().filter(|c| c.arrived.is_none() || c.is_in_place()) {
				let _ = remove(&c.destination, c.file.is_some());
			}
			Err(format!("{e}。元はそのまま残しました"))
		}
	}
}

impl VerifiedCopy {
	fn add(&mut self, source: &Path, destination: &Path, device: Option<u64>) -> Result<(), String> {
		let meta = stat(source)?;
		if is_symlink_or_reparse(&meta) || self::device(&meta) != device {
			return Err(format!("リンクや別のドライブが中にあるため、写せません（{}）", source.display()));
		}
		// Names that differ only in case are one name on most Windows drives. Never write over the first one.
		if fs::symlink_metadata(destination).is_ok() {
			return Err(format!("同じ名前の物がもうあるため、写せません（{}）", destination.display()));
		}
		let problem = |e| format!("写せませんでした（{}）: {e}", source.display());
		if meta.is_dir() {
			fs::create_dir(destination).map_err(problem)?;
			let inside = fs::read_dir(source).and_then(Iterator::collect::<std::io::Result<Vec<_>>>);
			let done = inside.map_err(problem).and_then(|entries| {
				entries
					.iter()
					.try_for_each(|e| self.add(&e.path(), &destination.join(e.file_name()), device))
			});
			self.copied.push(Copied {
				source: source.to_path_buf(),
				destination: destination.to_path_buf(),
				file: None,
				arrived: None,
			});
			return done;
		}
		self.copied.push(Copied {
			source: source.to_path_buf(),
			destination: destination.to_path_buf(),
			file: Some(state(&meta)?),
			arrived: None,
		});
		let bytes = fs::copy(source, destination).map_err(problem)?;
		let arrived = state(&stat(destination)?)?;
		if bytes != meta.len() || arrived.0 != bytes {
			return Err(format!("写した大きさが元と違います（{}）", source.display()));
		}
		if let Some(copied) = self.copied.last_mut() {
			copied.arrived = Some(arrived);
		}
		Ok(())
	}

	fn ensure_unchanged(&self, source: &Path) -> Result<(), String> {
		for c in &self.copied {
			let meta = stat(&c.source)?;
			let now = if meta.is_dir() { None } else { Some(state(&meta)?) };
			if is_symlink_or_reparse(&meta) || now != c.file {
				return Err(format!("写している間に元が変わりました（{}）", c.source.display()));
			}
			if !c.is_in_place() {
				return Err(format!("写した先が変わったか、無くなりました（{}）", c.destination.display()));
			}
		}
		let now = count(source)?;
		if now == self.copied.len() {
			Ok(())
		} else {
			Err(format!("写している間に中身が増えたか減りました（{}）", source.display()))
		}
	}

	pub(crate) const fn len(&self) -> usize {
		self.copied.len()
	}

	/// Removes the original, item by item and only what is still the same on both sides. Returns how many had to stay.
	pub(crate) fn remove_original(&self) -> usize {
		let is_copied = |c: &Copied| c.file.is_none() || stat(&c.source).and_then(|m| state(&m)).ok() == c.file && c.is_in_place();
		self.copied
			.iter()
			.filter(|c| !is_copied(c) || remove(&c.source, c.file.is_some()).is_err())
			.count()
	}
}

fn remove(path: &Path, is_file: bool) -> std::io::Result<()> {
	if is_file { fs::remove_file(path) } else { fs::remove_dir(path) }
}

fn stat(path: &Path) -> Result<fs::Metadata, String> {
	fs::symlink_metadata(path).map_err(|e| format!("確かめられません（{}）: {e}", path.display()))
}

fn state(meta: &fs::Metadata) -> Result<(u64, SystemTime), String> {
	Ok((meta.len(), meta.modified().map_err(|e| e.to_string())?))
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
	fn what_changed_after_it_was_copied_stays() {
		let base = crate::test_dir().join(format!("unstorage_late_change_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let (from, to) = (base.join("from"), base.join("to"));
		fs::create_dir_all(&from).unwrap();
		fs::write(from.join("a.txt"), "a").unwrap();
		fs::write(from.join("b.txt"), "b").unwrap();
		let copy = copy_and_verify(&from, &to).unwrap();
		fs::write(from.join("b.txt"), "newer").unwrap();
		assert_eq!(copy.remove_original(), 2);
		assert!(!from.join("a.txt").exists());
		assert_eq!(fs::read_to_string(from.join("b.txt")).unwrap(), "newer");

		// The copy is gone or was replaced before its original went: the original stays.
		let to = base.join("again");
		fs::write(from.join("c.txt"), "c").unwrap();
		let copy = copy_and_verify(&from, &to).unwrap();
		fs::remove_file(to.join("b.txt")).unwrap();
		fs::write(to.join("c.txt"), "somebody else's").unwrap();
		assert_eq!(copy.remove_original(), 3);
		assert!(from.join("b.txt").exists() && from.join("c.txt").exists());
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
		assert_eq!(copy_and_verify(&src, &dst).unwrap().remove_original(), 0);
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
		copy.add(&src, &f.0.join("dst"), device(&stat(&src).unwrap())).unwrap();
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
		let copy = copy_and_verify(&src, &f.0.join("dst")).unwrap();
		fs::write(src.join("late.txt"), "new").unwrap();
		assert_eq!(copy.remove_original(), 1);
		assert_eq!(fs::read(src.join("late.txt")).unwrap(), b"new");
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
		assert!(copy_and_verify(&src, &f.0.join("dst")).is_err());
		assert!(!f.0.join("dst").exists());
		assert_eq!(fs::read_dir(&src).unwrap().count(), 2);
	}
}

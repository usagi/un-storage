//! What the scan saw of one item. Whatever is not as it was then is not what the user picked, so it stays.

use std::collections::HashSet;
use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use unstorage_core::{ArenaTree, NodeFlags, NodeId};

/// Every entry of one item as the scan saw it. Cleanups cannot start without it.
#[derive(Debug)]
pub struct Scanned {
	pub(crate) at_unix_secs: i64,
	root: PathBuf,
	/// Digests. A large folder holds millions of entries, and only this run compares them.
	entries: HashSet<u64>,
}

#[derive(Hash, Clone, Copy)]
enum Kind {
	/// Dates of folders in a scan are those of the newest entry inside, so they are not compared.
	Folder,
	Link,
	File {
		len: u64,
		modified_unix_secs: i64,
		/// `0` when the scan noted none.
		stamp: u32,
	},
	/// Noted next to every [`Kind::File`].
	AnyFile,
	/// A disk image whose contents were added to the scan. Its own size is not known any more.
	OpenedImage,
}

fn digest(below_root: &str, kind: Kind) -> u64 {
	let mut hasher = DefaultHasher::new();
	below_root.hash(&mut hasher);
	kind.hash(&mut hasher);
	hasher.finish()
}

impl Scanned {
	#[must_use]
	pub fn of(tree: &ArenaTree, node: NodeId) -> Self {
		let mut entries = HashSet::new();
		let mut open = vec![(node, String::new())];
		while let Some((n, path)) = open.pop() {
			let i = n.0 as usize;
			let flags = tree.flags[i];
			let kind = if flags.contains(NodeFlags::IS_SYMLINK_OR_JUNCTION) {
				Kind::Link
			} else if flags.contains(NodeFlags::IS_DIR) {
				Kind::Folder
			} else if tree.first_child[i].is_some() {
				Kind::OpenedImage
			} else {
				Kind::File {
					len: tree.logical_bytes[i],
					modified_unix_secs: tree.mtime_unix_secs[i].max(0),
					stamp: tree.stamp[i],
				}
			};
			entries.insert(digest(&path, kind));
			if matches!(kind, Kind::File { .. }) {
				entries.insert(digest(&path, Kind::AnyFile));
			}
			if !matches!(kind, Kind::OpenedImage) {
				open.extend(tree.children_of(n).map(|c| (c, format!("{path}/{}", tree.node_name(c)))));
			}
		}
		Self {
			at_unix_secs: tree.scanned_at_unix_secs,
			root: PathBuf::from(tree.node_path(node)),
			entries,
		}
	}

	pub(crate) fn is_of(&self, path: &Path) -> bool {
		self.root == path
	}

	/// Whether `path` is still what the scan saw there. `inside_checked` says that the dates of the folder it lies in are
	/// checked, too.
	pub(crate) fn holds(&self, path: &Path, meta: &fs::Metadata, inside_checked: bool) -> bool {
		let Ok(below) = path.strip_prefix(&self.root) else {
			return false;
		};
		let mut name = String::new();
		for part in below.components() {
			name.push('/');
			name.push_str(&part.as_os_str().to_string_lossy());
		}
		let is_known_as = |kind| self.entries.contains(&digest(&name, kind));
		let kind = kind_of(meta);
		let Kind::File {
			len, modified_unix_secs, ..
		} = kind
		else {
			return is_known_as(kind);
		};
		let without_stamp = Kind::File {
			len,
			modified_unix_secs,
			stamp: 0,
		};
		is_known_as(kind)
			|| is_known_as(without_stamp)
			|| is_known_as(Kind::OpenedImage)
			|| inside_checked && is_known_as(Kind::AnyFile) && has_other_names(path)
	}

	/// The item as it is on the disk, as if a scan at `at_unix_secs` had seen it.
	#[cfg(test)]
	pub(crate) fn on_disk(root: &Path, at_unix_secs: i64) -> Self {
		let mut entries = HashSet::new();
		let mut open = vec![(root.to_path_buf(), String::new())];
		while let Some((path, name)) = open.pop() {
			let Ok(meta) = fs::symlink_metadata(&path) else {
				continue;
			};
			entries.insert(digest(&name, kind_of(&meta)));
			if meta.is_file() {
				entries.insert(digest(&name, Kind::AnyFile));
			}
			if meta.is_dir() {
				for e in fs::read_dir(&path).unwrap().flatten() {
					open.push((e.path(), format!("{name}/{}", e.file_name().to_string_lossy())));
				}
			}
		}
		Self {
			at_unix_secs,
			root: root.to_path_buf(),
			entries,
		}
	}
}

/// Windows lists a file with several names, as Cargo makes them, with the size and dates it had when that very name was
/// last used. A scan may have seen those, so a difference says nothing about such a file. The dates of the folder around
/// it still tell when another file took its place.
fn has_other_names(path: &Path) -> bool {
	#[cfg(windows)]
	{
		crate::archive::identity(path).is_some_and(|(_, names)| names > 1)
	}
	#[cfg(not(windows))]
	{
		let _ = path;
		false
	}
}

/// Boils the exact dates of a file down to what a scan of millions of files can keep. Never `0`.
pub(crate) const fn stamp(modified: u64, origin: u64) -> u32 {
	const MIX: u64 = 0x9e37_79b9_7f4a_7c15;
	let mixed = (modified.wrapping_mul(MIX) ^ origin).wrapping_mul(MIX);
	let [a, b, c, d, ..] = mixed.to_be_bytes();
	let stamp = u32::from_be_bytes([a, b, c, d]);
	if stamp == 0 { 1 } else { stamp }
}

/// From when the file was changed and created, which directory listings and the file table both give.
#[cfg(windows)]
pub(crate) fn stamp_of(meta: &fs::Metadata) -> u32 {
	use std::os::windows::fs::MetadataExt;
	stamp(meta.last_write_time(), meta.creation_time())
}

/// From when the file was changed, and its number.
#[cfg(unix)]
pub(crate) fn stamp_of(meta: &fs::Metadata) -> u32 {
	use std::os::unix::fs::MetadataExt;
	let nanos = meta.mtime().wrapping_mul(1_000_000_000).wrapping_add(meta.mtime_nsec());
	stamp(nanos.cast_unsigned(), meta.ino())
}

fn kind_of(meta: &fs::Metadata) -> Kind {
	if meta.file_type().is_symlink() {
		return Kind::Link;
	}
	if meta.is_dir() {
		return Kind::Folder;
	}
	let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
	Kind::File {
		len: meta.len(),
		modified_unix_secs: modified.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0)),
		stamp: stamp_of(meta),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::scan_directory_portable;

	#[test]
	fn a_scan_knows_its_own_folder_again_and_nothing_else() {
		let base = crate::test_dir().join(format!("unstorage_scanned_{}", std::process::id()));
		let _ = fs::remove_dir_all(&base);
		let item = base.join("item");
		fs::create_dir_all(item.join("deps")).unwrap();
		fs::write(item.join("deps").join("app.exe"), "1").unwrap();
		fs::write(item.join("notes.txt"), "mine").unwrap();
		// Windows goes on listing the second name with the old size.
		fs::hard_link(item.join("deps").join("app.exe"), item.join("app.exe")).unwrap();
		fs::write(item.join("deps").join("app.exe"), "longer").unwrap();
		let scanned = Scanned::of(&scan_directory_portable(&item).unwrap(), NodeId(0));
		let holds = |path: &Path| scanned.holds(path, &fs::symlink_metadata(path).unwrap(), path != item);
		assert!(scanned.is_of(&item));
		for name in ["", "deps", "deps/app.exe", "app.exe", "notes.txt"] {
			assert!(holds(&item.join(name)), "{name}");
		}
		// Same name, size, and second of the change, yet another file.
		let notes = item.join("notes.txt");
		let date = fs::metadata(&notes).unwrap().modified().unwrap();
		let second = UNIX_EPOCH + std::time::Duration::from_secs(date.duration_since(UNIX_EPOCH).unwrap().as_secs());
		fs::File::options().write(true).open(&notes).unwrap().set_modified(second).unwrap();
		assert!(!holds(&notes));
		fs::write(&notes, "mine, changed").unwrap();
		fs::write(item.join("new.txt"), "new").unwrap();
		assert!(!holds(&item.join("notes.txt")) && !holds(&item.join("new.txt")) && !holds(&base));
		let _ = fs::remove_dir_all(&base);
	}
}

//! A live NTFS watermark belongs to one root. It is never serialized with a snapshot.
use io::ErrorKind::InvalidData;
use std::{collections::BTreeSet, io};

#[derive(Clone, Copy, Debug)]
struct Position {
	id: u64,
	first: i64,
	next: i64,
}

fn bytes<const N: usize>(b: &[u8], at: usize) -> io::Result<[u8; N]> {
	b.get(at..at + N).and_then(|s| s.try_into().ok()).ok_or(InvalidData.into())
}
impl Position {
	fn parse(b: &[u8]) -> io::Result<Self> {
		let id = u64::from_le_bytes(bytes(b, 0)?);
		let first = i64::from_le_bytes(bytes(b, 8)?).max(i64::from_le_bytes(bytes(b, 24)?));
		let next = i64::from_le_bytes(bytes(b, 16)?);
		if first < 0 || next < first {
			return Err(InvalidData.into());
		}
		Ok(Self { id, first, next })
	}
	fn covers(self, old: Self) -> bool {
		self.id == old.id && (self.first..=self.next).contains(&old.next)
	}
}

// USN_RECORD_V2/V3. A restricted read can omit the name. Only directory
// references are used; the filesystem supplies the current paths separately.
fn page(b: &[u8], start: i64, until: i64, parents: &mut BTreeSet<u64>) -> io::Result<i64> {
	let next = i64::from_le_bytes(bytes(b, 0)?);
	if next <= start {
		return Err(InvalidData.into());
	}
	let mut rest = &b[8..];
	let mut low = start;
	while !rest.is_empty() {
		let len = u32::from_le_bytes(bytes(rest, 0)?) as usize;
		let v = u16::from_le_bytes(bytes(rest, 4)?);
		let shift = match v {
			2 => 0,
			3 => 16,
			_ => return Err(InvalidData.into()),
		};
		if !len.is_multiple_of(8) || len < 60 + shift || len > rest.len() {
			return Err(InvalidData.into());
		}
		let (r, tail) = rest.split_at(len);
		rest = tail;
		if v == 3 && (bytes::<8>(r, 16)? != [0; 8] || bytes::<8>(r, 32)? != [0; 8]) {
			return Err(InvalidData.into());
		}
		let usn = i64::from_le_bytes(bytes(r, 24 + shift)?);
		if usn < low || usn >= next {
			return Err(InvalidData.into());
		}
		low = usn + 1;
		if usn >= until {
			continue;
		}
		let reason = u32::from_le_bytes(bytes(r, 40 + shift)?);
		// A link change can alter accounting in a different subtree.
		if reason & 0x0001_0000 != 0 {
			return Err(InvalidData.into());
		}
		let parent = u64::from_le_bytes(bytes(r, 16 + shift / 2)?);
		if parent == 0 {
			return Err(InvalidData.into());
		}
		parents.insert(parent);
		if parents.len() > 4096 {
			return Err(InvalidData.into());
		}
	}
	Ok(next)
}

#[cfg(windows)]
pub use live::Cursor;

#[cfg(windows)]
mod live {
	use super::{BTreeSet, InvalidData, Position, io, page};
	use std::path::{Path, PathBuf};
	use unstorage_sys::{Journal, identity};

	#[derive(Debug, Clone, Copy)]
	pub struct Cursor {
		root: (u32, u64),
		position: Position,
	}

	fn checkpoint(root: &Path) -> io::Result<(Journal, Cursor)> {
		crate::organize::plain_folder(root).map_err(io::Error::other)?;
		let path = std::fs::canonicalize(root)?;
		let std::path::Component::Prefix(prefix) = path.components().next().ok_or(InvalidData)? else {
			return Err(InvalidData.into());
		};
		let std::path::Prefix::VerbatimDisk(drive) = prefix.kind() else {
			return Err(InvalidData.into());
		};
		let journal = Journal::open(char::from(drive))?;
		let mut buf = [0; 128];
		let n = journal.query(&mut buf)?;
		let position = Position::parse(&buf[..n])?;
		Ok((
			journal,
			Cursor {
				root: identity(root)?,
				position,
			},
		))
	}

	impl Cursor {
		/// Capture before starting a live scan, so changes during the walk are included next time.
		///
		/// # Errors
		/// Returns an error for unavailable journals and redirected or inaccessible roots.
		pub fn begin(root: &Path) -> io::Result<Self> {
			checkpoint(root).map(|(_, c)| c)
		}

		/// Supply every previously scanned real directory in the root, including the root itself.
		/// Returns the next watermark and disjoint directories needing fresh walks.
		///
		/// # Errors
		/// On any ambiguity the caller must scan the whole root or retain the old watermark.
		pub fn changed(
			self,
			root: &Path,
			folders: impl Iterator<Item = PathBuf>,
			cancelled: impl Fn() -> bool,
		) -> io::Result<(Self, Vec<PathBuf>)> {
			let (j, end) = checkpoint(root)?;
			if self.root != end.root || !end.position.covers(self.position) || end.position.next - self.position.next > 8 * 1024 * 1024 {
				return Err(InvalidData.into());
			}
			let mut parents = BTreeSet::new();
			let mut pos = self.position.next;
			let mut buf = vec![0; 128 * 1024];
			while pos < end.position.next {
				if cancelled() {
					return Err(io::ErrorKind::Interrupted.into());
				}
				let n = j.read(self.position.id, pos, &mut buf)?;
				pos = page(&buf[..n], pos, end.position.next, &mut parents)?;
			}
			let canonical = std::fs::canonicalize(root)?;
			let mut affected = BTreeSet::new();
			let mut folders = Some(folders);
			let mut index = std::collections::HashMap::new();
			for parent in parents {
				if cancelled() {
					return Err(io::ErrorKind::Interrupted.into());
				}
				// Unrelated system folders on the same volume can deny lookup by ID.
				// Only ignore an unknown ID after checking every directory in the old scope.
				let absolute = if let Ok(path) = j.parent_path(parent).and_then(std::fs::canonicalize) {
					path
				} else {
					if let Some(paths) = folders.take() {
						for (i, path) in paths.enumerate() {
							if i >= 8192 || cancelled() {
								return Err(InvalidData.into());
							}
							let (serial, reference) = identity(&path)?;
							if serial != self.root.0 || index.insert(reference, path).is_some() {
								return Err(InvalidData.into());
							}
						}
						if !index.contains_key(&self.root.1) {
							return Err(InvalidData.into());
						}
					}
					let Some(path) = index.get(&parent) else { continue };
					std::fs::canonicalize(path)?
				};
				if !absolute.starts_with(&canonical) {
					continue;
				}
				if identity(&absolute)? != (self.root.0, parent) {
					return Err(InvalidData.into());
				}
				let relative = absolute.strip_prefix(&canonical).map_err(|_| InvalidData)?;
				affected.insert(relative.to_owned());
			}
			let (_, after) = checkpoint(root)?;
			if self.root != after.root || !after.position.covers(self.position) {
				return Err(InvalidData.into());
			}
			let mut branches = Vec::<PathBuf>::new();
			// Path ordering places all descendants immediately after their ancestor.
			for path in affected {
				if branches.last().is_none_or(|last| !path.starts_with(last)) {
					branches.push(path);
				}
			}
			Ok((end, branches))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn discontinuities_force_a_new_baseline() {
		let a = Position { id: 1, first: 0, next: 10 };
		assert!(a.covers(a));
		assert!(!Position { id: 2, ..a }.covers(a));
		assert!(!Position { first: 11, next: 12, ..a }.covers(a));
		assert!(!Position { next: 9, ..a }.covers(a));
		assert!(Position::parse(&[0; 24]).is_err());
	}
	#[test]
	fn both_rename_parents_and_bounds() {
		let mut b = vec![0; 8];
		b[..].copy_from_slice(&500i64.to_le_bytes());
		for (usn, parent, reason) in [(100i64, 1u64, 0x1000u32), (200, 2, 0x2000), (400, 3, 1)] {
			let mut r = [0u8; 64];
			r[..4].copy_from_slice(&64u32.to_le_bytes());
			r[4] = 2;
			r[16..24].copy_from_slice(&parent.to_le_bytes());
			r[24..32].copy_from_slice(&usn.to_le_bytes());
			r[40..44].copy_from_slice(&reason.to_le_bytes());
			b.extend(r);
		}
		let mut ids = BTreeSet::new();
		assert_eq!(page(&b, 100, 400, &mut ids).unwrap(), 500);
		assert_eq!(ids, BTreeSet::from([1, 2]));
		for len in [0, 7, 10, 67, 100] {
			assert!(page(&b[..len], 100, 400, &mut ids).is_err());
		}
		b[8 + 42] = 1;
		assert!(page(&b, 100, 400, &mut ids).is_err());
		b[8] = 0;
		assert!(page(&b, 100, 400, &mut ids).is_err());
	}
	#[cfg(windows)]
	#[test]
	#[ignore = "requires NTFS with an active journal"]
	fn live_changes() {
		let root = std::env::current_dir().unwrap().join(format!("usn-{}", std::process::id()));
		std::fs::create_dir(&root).unwrap();
		let a = root.join("left");
		let b = root.join("right");
		std::fs::create_dir(&a).unwrap();
		std::fs::create_dir(&b).unwrap();
		let start = Cursor::begin(&root).unwrap();
		std::fs::write(a.join("item"), b"test").unwrap();
		let (next, dir) = start
			.changed(&root, [root.clone(), a.clone(), b.clone()].into_iter(), || false)
			.unwrap();
		assert_eq!(dir, [std::path::Path::new("left")]);
		std::fs::rename(a.join("item"), b.join("item")).unwrap();
		let (next, dir) = next
			.changed(&root, [root.clone(), a.clone(), b.clone()].into_iter(), || false)
			.unwrap();
		assert_eq!(dir, [std::path::Path::new("left"), std::path::Path::new("right")]);
		std::fs::remove_file(b.join("item")).unwrap();
		assert_eq!(
			next.changed(&root, [root.clone(), a.clone(), b.clone()].into_iter(), || false)
				.unwrap()
				.1,
			[std::path::Path::new("right")]
		);
		std::fs::remove_dir_all(root).unwrap();
	}
}

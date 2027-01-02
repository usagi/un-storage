//! Records kept after every scan so that the next scan can show what grew.
//!
//! `<app data>/records/<scan root>/<unix seconds>-<allocated bytes>.unsnap`. Files are thinned out with age, which
//! bounds the space one scan root can take to a handful of records.

use std::fs;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};

use unstorage_core::{ArenaTree, save_unsnap};

pub(super) const LIMIT: u64 = 512 << 20;
struct Limited<W> {
	out: W,
	left: u64,
}
impl<W: std::io::Write> std::io::Write for Limited<W> {
	fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
		if b.len() as u64 > self.left {
			return Err(std::io::Error::other(if super::i18n::is_ja() {
				"自動記録の合計上限 512 MiB"
			} else {
				"Automatic records limit: 512 MiB"
			}));
		}
		let n = self.out.write(b)?;
		self.left -= n as u64;
		Ok(n)
	}
	fn flush(&mut self) -> std::io::Result<()> {
		self.out.flush()
	}
}
const DAY: i64 = 86_400;
/// Besides the newest records, the oldest one of each age range stays, so it can age into the next range.
const AGE_RANGES: [(i64, i64); 6] = [
	(DAY, 3 * DAY),
	(3 * DAY, 7 * DAY),
	(7 * DAY, 14 * DAY),
	(14 * DAY, 30 * DAY),
	(30 * DAY, 90 * DAY),
	(90 * DAY, 180 * DAY),
];
const NEWEST_KEPT: usize = 2;
/// A record is skipped when it would take a noticeable part of what little space is left.
const MIN_FREE_BYTES: u64 = 2 << 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
	pub path: PathBuf,
	pub scanned_at: i64,
	/// Estimated from the file lengths, however the scan counted, so that any two records compare.
	pub allocated_bytes: u64,
}

#[derive(Clone, Debug)]
pub(super) struct RecordStore {
	dir: PathBuf,
}

impl RecordStore {
	pub(super) fn for_user() -> Option<Self> {
		super::persistence::app_data_dir().map(|d| Self::at(d.join("records")))
	}

	pub(super) const fn at(dir: PathBuf) -> Self {
		Self { dir }
	}

	/// Records of `root_path`, newest first.
	pub(super) fn list(&self, root_path: &str) -> Vec<Record> {
		let mut found: Vec<Record> = fs::read_dir(self.folder(root_path))
			.into_iter()
			.flatten()
			.flatten()
			.filter_map(|e| parse(e.path()))
			.collect();
		found.sort_unstable_by_key(|r| std::cmp::Reverse(r.scanned_at));
		found
	}

	pub(super) fn latest_per_root(&self) -> std::io::Result<Vec<Record>> {
		let mut records = Vec::new();
		if !self.dir.try_exists()? {
			return Ok(records);
		}
		for folder in fs::read_dir(&self.dir)? {
			let folder = folder?;
			if !folder.file_type()?.is_dir() {
				continue;
			}
			let mut items = Vec::new();
			for item in fs::read_dir(folder.path())? {
				let item = item?;
				if item.file_type()?.is_file()
					&& let Some(r) = parse(item.path())
				{
					items.push(r);
				}
			}
			if let Some(r) = items.into_iter().max_by_key(|r| r.scanned_at) {
				records.push(r);
			}
		}
		records.sort_unstable_by_key(|r| std::cmp::Reverse(r.scanned_at));
		Ok(records)
	}
	/// The newest record of any scan root.
	pub(super) fn latest(&self) -> Option<Record> {
		fs::read_dir(&self.dir)
			.ok()?
			.flatten()
			.filter_map(|d| fs::read_dir(d.path()).ok())
			.flat_map(Iterator::flatten)
			.filter_map(|f| parse(f.path()))
			.max_by_key(|r| r.scanned_at)
	}

	/// Total size of all records of every scan root.
	pub(super) fn total_bytes(&self) -> u64 {
		fs::read_dir(&self.dir)
			.into_iter()
			.flatten()
			.flatten()
			.filter_map(|d| fs::read_dir(d.path()).ok())
			.flat_map(Iterator::flatten)
			.filter_map(|f| f.metadata().ok())
			.map(|m| m.len())
			.sum()
	}

	/// Writes `tree` and thins out older records of the same root.
	pub(super) fn keep(&self, tree: &ArenaTree) -> Result<(), String> {
		if tree.scanned_at_unix_secs <= 0 || tree.root_path.is_empty() {
			return Ok(());
		}
		let lock = fs::File::options()
			.create(true)
			.truncate(false)
			.write(true)
			.open({
				fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
				self.dir.join("records.lock")
			})
			.map_err(|e| e.to_string())?;
		lock.lock().map_err(|e| e.to_string())?;
		let folder = self.folder(&tree.root_path);
		fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
		if unstorage_scan::query_volume_space(&folder).is_some_and(|(_, free)| free < MIN_FREE_BYTES) {
			return Ok(());
		}
		// Left behind when the app was closed while writing. Only one instance runs at a time.
		for left in fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path()) {
			if left.extension().is_some_and(|x| x == "partial") && parse(left.with_extension("unsnap")).is_some() {
				let _ = fs::remove_file(&left);
			}
		}
		let name = format!("{}-{}", tree.scanned_at_unix_secs, estimated_total(tree));
		let partial = folder.join(format!("{name}.partial"));
		let left = LIMIT.saturating_sub(self.total_bytes());
		let f = fs::File::create_new(&partial).map_err(|e| e.to_string())?;
		let written = (|| {
			let mut out = BufWriter::with_capacity(256 * 1024, Limited { out: f, left });
			save_unsnap(tree, &mut out).map_err(|e| e.to_string())?;
			out.flush().map_err(|e| e.to_string())
		})()
		.and_then(|()| fs::rename(&partial, folder.join(format!("{name}.unsnap"))).map_err(|e| e.to_string()));
		if written.is_err() {
			let _ = fs::remove_file(&partial);
		}
		written?;
		self.thin_out(&tree.root_path, tree.scanned_at_unix_secs);
		Ok(())
	}

	/// Deletes only files whose names this store produced itself.
	fn thin_out(&self, root_path: &str, now: i64) {
		let all = self.list(root_path);
		let keep = worth_keeping(&all.iter().map(|r| r.scanned_at).collect::<Vec<_>>(), now);
		for (record, keep) in all.iter().zip(keep) {
			if !keep {
				let _ = fs::remove_file(&record.path);
			}
		}
	}

	fn folder(&self, root_path: &str) -> PathBuf {
		let normal = normal_root(root_path);
		let readable: String = normal
			.chars()
			.map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
			.take(40)
			.collect();
		// FNV-1a keeps different roots apart after shortening and never changes between builds.
		let hash = normal
			.bytes()
			.fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
		self.dir.join(format!("{readable}-{hash:016x}"))
	}
}

fn normal_root(path: &str) -> String {
	path.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

pub(super) fn same_root(a: &str, b: &str) -> bool {
	normal_root(a) == normal_root(b)
}

fn parse(path: PathBuf) -> Option<Record> {
	if path.extension()? != "unsnap" {
		return None;
	}
	let (at, bytes) = Path::new(path.file_stem()?).to_str()?.split_once('-')?;
	Some(Record {
		scanned_at: at.parse().ok()?,
		allocated_bytes: bytes.parse().ok()?,
		path,
	})
}

/// For scan times sorted newest first, whether each one stays.
fn worth_keeping(newest_first: &[i64], now: i64) -> Vec<bool> {
	let mut keep = vec![false; newest_first.len()];
	keep.iter_mut().take(NEWEST_KEPT).for_each(|k| *k = true);
	for (from, to) in AGE_RANGES {
		if let Some(oldest) = newest_first.iter().rposition(|&at| (from..to).contains(&(now - at))) {
			keep[oldest] = true;
		}
	}
	keep
}

pub(super) fn estimated_total(tree: &ArenaTree) -> u64 {
	if tree.measured_sizes {
		tree.estimated_allocated_bytes().first().copied().unwrap_or(0)
	} else {
		tree.allocated_bytes.first().copied().unwrap_or(0)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use unstorage_core::{NodeFlags, NodeId};

	#[test]
	fn cap_refuses_the_entire_overflowing_write() {
		let mut l = Limited { out: Vec::new(), left: 3 };
		l.write_all(b"ab").unwrap();
		assert!(l.write_all(b"cd").is_err());
		assert_eq!(l.out, b"ab");
	}
	#[test]
	fn daily_records_thin_out_but_keep_reaching_back() {
		let mut kept: Vec<i64> = Vec::new();
		for day in 0..200 {
			let now = 1_800_000_000 + day * DAY;
			kept.insert(0, now);
			let keep = worth_keeping(&kept, now);
			let mut keep = keep.into_iter();
			kept.retain(|_| keep.next().unwrap());
			assert!(kept.len() <= NEWEST_KEPT + AGE_RANGES.len());
		}
		let ages: Vec<i64> = kept.iter().map(|at| (1_800_000_000 + 199 * DAY - at) / DAY).collect();
		assert_eq!(ages[..2], [0, 1]);
		assert!(
			ages.iter().any(|a| (5..14).contains(a)) && ages.iter().any(|a| *a >= 30),
			"{ages:?}"
		);
	}

	#[test]
	fn records_are_listed_per_root_and_foreign_files_stay() {
		let dir = std::env::temp_dir().join(format!("unstorage-records-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		let store = RecordStore::at(dir.clone());
		let tree = |root: &str, at: i64| {
			let mut t = ArenaTree::with_capacity(2);
			t.root_path = root.into();
			t.scanned_at_unix_secs = at;
			let r = t.add_node(NodeId::NONE, "r", 0, 0, at, NodeFlags::IS_DIR);
			t.add_node(r, "a", 4096, 4096, at, NodeFlags::default());
			t.rollup_subtree_sizes();
			t
		};
		let now = 1_800_000_000;
		for age in [40, 39, 2] {
			store.keep(&tree("C:/work", now - age)).unwrap();
		}
		store.keep(&tree("C:/other", now)).unwrap();
		fs::write(store.folder("C:/work").join("notes.unsnap"), "mine").unwrap();
		store.keep(&tree("C:/work", now)).unwrap();
		let latest = store.latest_per_root().unwrap();
		assert_eq!(latest.len(), 2);
		assert!(latest.iter().all(|r| r.scanned_at == now));
		assert_ne!(latest[0].path, latest[1].path);
		let listed = store.list(r"c:\WORK\");
		assert_eq!(listed.iter().map(|r| now - r.scanned_at).collect::<Vec<_>>(), [0, 2]);
		assert_eq!(listed[0].allocated_bytes, 4096);
		assert!(store.folder("C:/work").join("notes.unsnap").exists());
		assert!(store.total_bytes() > 0);
		let _ = fs::remove_dir_all(&dir);
	}
}

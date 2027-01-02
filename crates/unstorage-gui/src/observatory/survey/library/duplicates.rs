//! Narrow by length, then sample large files. Only a full digest establishes a match.
use super::*;
use sha2::{Digest as _, Sha256};
use std::io::{Read as _, Seek as _, SeekFrom};
const BLOCK: usize = 64 * 1024;
pub(super) fn compare_existing(d: &Data, id: Id, item: &Transfer, m: &Meter) -> Option<bool> {
	let destination = item.to.with_file_name(item.from.file_name()?);
	let other = d.t.resolve_subpath(destination.to_str()?)?;
	if !same_root(&d.path(other), destination.to_str()?) {
		return None;
	}
	FileMark::scanned(&d.t, other).ok()?;
	if d.t.logical_bytes[id.0 as usize] != d.t.logical_bytes[other.0 as usize] {
		return Some(false);
	}
	let mut buf = vec![0; BLOCK];
	Some(hash_file(d, id, m, false, &mut buf).ok()? == hash_file(d, other, m, false, &mut buf).ok()?)
}
fn hash_file(d: &Data, n: Id, m: &Meter, sample: bool, buf: &mut [u8]) -> Result<[u8; 32], String> {
	let path = PathBuf::from(d.path(n));
	let mark = FileMark::scanned(&d.t, n)?;
	digest_path(&path, &mark, d.t.logical_bytes[n.0 as usize], m, sample, buf)
}
fn digest_path(path: &Path, mark: &FileMark, len: u64, m: &Meter, sample: bool, buf: &mut [u8]) -> Result<[u8; 32], String> {
	mark.check(path)?;
	let mut file = File::open(path).map_err(|e| e.to_string())?;
	let mut hash = Sha256::new();

	if sample && len > 3 * BLOCK as u64 {
		for at in [0, len / 2 - BLOCK as u64 / 2, len - BLOCK as u64] {
			file.seek(SeekFrom::Start(at))
				.and_then(|_| file.read_exact(buf))
				.map_err(|e| e.to_string())?;
			hash.update(&*buf);
		}
	} else {
		loop {
			m.check()?;
			let read = file.read(buf).map_err(|e| e.to_string())?;
			if read == 0 {
				break;
			}
			hash.update(&buf[..read]);
		}
	}
	mark.check(path)?;
	Ok(hash.finalize().into())
}

type Matches = Vec<([u8; 32], Vec<Id>)>;
fn by_hash(d: &Data, ids: &[Id], m: &Meter, sample: bool, buf: &mut [u8], skipped: &mut usize) -> Result<Matches, String> {
	let mut hashes = HashMap::<[u8; 32], Vec<Id>>::new();
	for &n in ids {
		m.check()?;
		match hash_file(d, n, m, sample, buf) {
			Ok(hash) => hashes.entry(hash).or_default().push(n),
			Err(_) => *skipped += 1,
		}
	}
	m.check()?;
	Ok(hashes.into_iter().filter(|(_, v)| v.len() > 1).collect())
}

/// Bottom-up comparison uses exact child lists, including their names and kinds.
/// A missing signature (unreadable, empty, hidden or unique) invalidates every ancestor.
fn matching_folders(d: &Data, t: &mut Table, m: &Meter) -> Result<(), String> {
	if t.rows.is_empty() {
		return Ok(());
	}
	let mut seen = HashMap::new();
	let mut signatures = HashMap::new();
	let mut stack = vec![(t.view.root, false)];
	while let Some((p, visited)) = stack.pop() {
		m.check()?;
		let i = p.0 as usize;
		if d.hidden[i]
			|| d.t.flags[i].covers_managed_data()
			|| [Flags::IS_SYMLINK_OR_JUNCTION, Flags::IS_CLOUD_PLACEHOLDER, Flags::ACCESS_DENIED]
				.iter()
				.any(|&flag| d.t.flags[i].contains(flag))
		{
			continue;
		}
		if !visited {
			stack.push((p, true));
			stack.extend(d.t.children_of(p).filter(|&n| d.dir(n)).map(|n| (n, false)));
			continue;
		}
		let mut entries = Vec::new();
		for n in d.t.children_of(p) {
			let dir = d.dir(n);
			let group = if dir { signatures.get(&n) } else { t.copies.get(&n) };
			let Some(&group) = group else {
				entries.clear();
				break;
			};
			entries.push((d.t.name[n.0 as usize].0, dir, group));
		}
		if entries.is_empty() {
			continue;
		}
		entries.sort_unstable();
		let next = seen.len();
		let (signature, first) = *seen.entry(entries).or_insert((next, p));
		signatures.insert(p, signature);
		if first != p {
			t.same_folders.extend([first, p]);
		}
	}
	Ok(())
}
pub(super) fn find(d: &Data, t: &mut Table, m: &Meter) -> Result<(), String> {
	if let Some(path) = t.view.reference.clone() {
		return compare_folder(d, t, &path, m);
	}
	let mut ids = std::mem::take(&mut t.rows);
	t.linked = ids
		.iter()
		.filter(|n| d.t.flags[n.0 as usize].contains(Flags::IS_HARDLINK_DEDUPED))
		.count();
	let len = |id: Id| d.t.logical_bytes[id.0 as usize];
	m.phase(4, ids.len());
	m.check()?;
	ids.sort_unstable_by_key(|&id| len(id));
	m.check()?;
	let mut groups = Vec::new();
	let mut buf = vec![0; BLOCK];
	m.phase(3, ids.len());
	for group in ids.chunk_by(|&a, &b| len(a) == len(b)) {
		m.check()?;
		let size = len(group[0]);
		if group.len() > 1 && size != 0 {
			if size > 3 * BLOCK as u64 {
				for (_, sampled) in by_hash(d, group, m, true, &mut buf, &mut t.skipped)? {
					groups.extend(by_hash(d, &sampled, m, false, &mut buf, &mut t.skipped)?);
				}
			} else {
				groups.extend(by_hash(d, group, m, false, &mut buf, &mut t.skipped)?);
			}
		}
		m.done.fetch_add(group.len(), Relaxed);
	}
	drop(ids);
	// Break equal-space ties by scan ID, independent of hash map iteration order.
	for (_, group) in &mut groups {
		m.check()?;
		if let Some((at, _)) = group.iter().enumerate().min_by_key(|(_, id)| id.0) {
			group.swap(0, at);
		}
	}
	groups.sort_unstable_by_key(|(_, v)| (std::cmp::Reverse(len(v[0]).saturating_mul((v.len() - 1) as u64)), v[0].0));
	for (index, (digest, mut group)) in groups.into_iter().enumerate() {
		m.check()?;
		order(d, &t.view, &mut group, m)?;
		t.checked.push(Arc::new(Group {
			external: None,
			digest,
			paths: group.iter().map(|&id| (id, PathBuf::from(d.path(id)))).collect(),
		}));
		for n in group {
			t.rows.push(n);
			t.copies.insert(n, index + 1);
		}
	}
	matching_folders(d, t, m)?;
	t.gallery = photos::Gallery::build(d, &t.rows, &t.copies);
	m.check()
}

#[derive(Default)]
struct Coverage {
	total: usize,
	common: usize,
	bytes: u64,
	incomplete: bool,
}
impl Coverage {
	fn observe(&mut self, flags: Flags, size: u64) {
		if [
			Flags::IS_SYMLINK_OR_JUNCTION,
			Flags::IS_CLOUD_PLACEHOLDER,
			Flags::IS_HARDLINK_DEDUPED,
			Flags::IS_VIRTUAL_FS_MOUNT,
			Flags::ACCESS_DENIED,
		]
		.iter()
		.any(|&f| flags.contains(f))
		{
			self.incomplete = true;
		}
		if !flags.contains(Flags::IS_DIR) {
			self.total += 1;
			self.incomplete |= size == 0;
		}
	}
	fn count(&mut self, count: usize, size: u64) {
		self.common += count;
		self.bytes = self.bytes.saturating_add(size.saturating_mul(count as u64));
	}
	fn label(&self) -> String {
		format!("{}/{}  {}", self.common, self.total, size(self.bytes))
	}
}

fn compare_folder(d: &Data, t: &mut Table, path: &Path, m: &Meter) -> Result<(), String> {
	plain_folder(path)?;
	let canonical = |p: &Path| fs::canonicalize(p).map_err(|e| e.to_string());
	let a = canonical(Path::new(&d.path(t.view.root)))?;
	let b = canonical(path)?;
	if a.starts_with(&b) || b.starts_with(&a) {
		return Err(tr("重ならない2つのフォルダーを指定してください", "Use two non-overlapping folders").into());
	}
	let reference = data::open_any_target(path, m, FileTableUse::Never)?;
	let mut buf = vec![0; BLOCK];
	let mut sizes: HashSet<_> = t.rows.iter().map(|n| d.t.logical_bytes[n.0 as usize]).collect();
	sizes.remove(&0);
	let mut left = Coverage::default();
	let mut right = Coverage::default();
	for n in breakdown::descendants(&d.t, t.view.root) {
		m.check()?;
		let i = n.0 as usize;
		left.observe(d.t.flags[i], d.t.logical_bytes[i]);
		left.incomplete |= d.hidden[i];
	}
	let mut external = HashMap::new();
	let mut shared = HashSet::new();
	for (i, &size) in reference.logical_bytes.iter().enumerate() {
		m.check()?;
		right.observe(reference.flags[i], size);
		if !sizes.contains(&size) || reference.flags[i].contains(Flags::IS_DIR) {
			continue;
		}
		let n = Id(u32::try_from(i).unwrap());
		let Ok(mark) = FileMark::scanned(&reference, n) else {
			t.skipped += 1;
			continue;
		};
		let file = PathBuf::from(reference.node_path(n));
		if let Ok(hash) = digest_path(&file, &mark, size, m, false, &mut buf) {
			shared.insert(size);
			external.entry(hash).or_insert(((file, mark, size), 0usize)).1 += 1;
		} else {
			t.skipped += 1;
		}
	}
	let mut groups = HashMap::<_, Vec<Id>>::new();
	for n in std::mem::take(&mut t.rows) {
		m.check()?;
		if shared.contains(&d.t.logical_bytes[n.0 as usize]) {
			match hash_file(d, n, m, false, &mut buf) {
				Ok(hash) if external.contains_key(&hash) => groups.entry(hash).or_default().push(n),
				Err(_) => t.skipped += 1,
				_ => {}
			}
		}
	}
	let mut groups: Vec<_> = groups.into_iter().collect();
	groups.sort_unstable_by_key(|(_, v)| (std::cmp::Reverse(d.t.logical_bytes[v[0].0 as usize]), v[0].0));
	for (hash, ids) in groups {
		let (item, count) = external.remove(&hash).ok_or_else(warning)?;
		left.count(ids.len(), item.2);
		right.count(count, item.2);
		t.checked.push(Arc::new(Group {
			external: Some(item),
			digest: hash,
			paths: ids.iter().map(|&n| (n, PathBuf::from(d.path(n)))).collect(),
		}));
		for n in ids {
			t.rows.push(n);
			t.copies.insert(n, t.checked.len());
		}
	}
	let status = if t.skipped > 0 || left.incomplete || right.incomplete {
		tr("一部未確認", "Incomplete")
	} else if left.common == 0 {
		tr("共通なし", "No matches")
	} else if left.common == left.total && right.common == right.total {
		tr("内容は相互に存在", "All contents on both sides")
	} else if left.common == left.total {
		tr("比較先に全内容あり", "Covered by reference")
	} else if right.common == right.total {
		tr("こちらに全内容あり", "Covers reference")
	} else {
		tr("一部共通", "Partial overlap")
	};
	t.overlap = Some(format!(
		"{}  {} {}   ·   {} {}",
		status,
		tr("こちら", "Here"),
		left.label(),
		tr("比較先", "Reference"),
		right.label()
	));
	m.check()
}
pub(super) struct Group {
	pub(super) external: Option<(PathBuf, FileMark, u64)>,
	digest: [u8; 32],
	paths: Vec<(Id, PathBuf)>,
}

fn warning() -> String {
	tr(
		"同じ内容のファイルを少なくとも1つ残してください。変更された場合は再照合してください。",
		"Keep at least one matching copy. Compare again if files changed.",
	)
	.into()
}

#[derive(Clone, Default)]
pub(in crate::observatory::survey) struct Checks(Vec<Arc<Group>>);

impl Checks {
	pub(in crate::observatory::survey) fn verify(&self, d: &Data, basket: &CleanupBasket, m: &Meter) -> Result<(), String> {
		if self.0.is_empty() {
			return Ok(());
		}
		let paths: HashSet<_> = basket.items().iter().map(|it| PathBuf::from(d.path(it.node))).collect();
		let covered = |path: &Path| path.ancestors().any(|p| paths.contains(p));
		let mut buf = vec![0; BLOCK];
		for group in &self.0 {
			m.check()?;
			if !group.paths.iter().any(|(_, p)| covered(p)) {
				continue;
			}
			let mut kept = false;
			if let Some((file, mark, size)) = &group.external {
				if covered(file) || digest_path(file, mark, *size, m, false, &mut buf) != Ok(group.digest) {
					return Err(warning());
				}
				kept = true;
			}
			for &(original, ref path) in &group.paths {
				let selected = covered(path);
				if kept && !selected {
					continue;
				}
				let id = if (original.0 as usize) < d.t.len() && Path::new(&d.path(original)) == path {
					Some(original)
				} else {
					d.t.resolve_subpath(&path.to_string_lossy())
				};
				let matches = id.is_some_and(|n| Path::new(&d.path(n)) == path && hash_file(d, n, m, false, &mut buf) == Ok(group.digest));
				if selected && !matches {
					return Err(warning());
				}
				kept |= !selected && matches;
			}
			if !kept {
				return Err(warning());
			}
		}
		Ok(())
	}
}

impl State {
	pub(in crate::observatory::survey) fn keep_copies(&self, ids: &mut HashSet<Id>) -> bool {
		let table = &self.files.current;
		if table.view.reference.is_some() {
			return false;
		}
		let mut left = HashSet::new();
		let mut first = HashMap::new();
		for (&id, &group) in &table.copies {
			if self.is_node_staged(id) {
				continue;
			}
			if ids.contains(&id) {
				first
					.entry(group)
					.and_modify(|n: &mut Id| {
						if id.0 < n.0 {
							*n = id;
						}
					})
					.or_insert(id);
			} else {
				left.insert(group);
			}
		}
		let before = ids.len();
		for (group, id) in first {
			if !left.contains(&group) {
				ids.remove(&id);
			}
		}
		before != ids.len()
	}
	pub(in crate::observatory::survey) fn check_copy(&self, id: Id) -> Result<(), String> {
		if self.files.current.copies.contains_key(&id) && self.keep_copies(&mut HashSet::from([id])) {
			return Err(warning());
		}
		Ok(())
	}
	pub(in crate::observatory::survey) fn remember_copies(&mut self) {
		let table = &self.files.current;
		if table.checked.is_empty() {
			return;
		}
		let mut known: HashSet<_> = self.files.checks.0.iter().map(Arc::as_ptr).collect();
		for (&id, &group) in &table.copies {
			if self.is_node_staged(id) {
				let g = &table.checked[group - 1];
				if known.insert(Arc::as_ptr(g)) {
					self.files.checks.0.push(g.clone());
				}
			}
		}
	}
	pub(in crate::observatory::survey) fn submit_reference(&mut self, path: PathBuf, bus: &EventLoopProxy<Answer>) {
		self.visit(
			bus,
			View {
				root: self.files.root(),
				mode: Mode::Duplicates,
				reference: Some(path),
				..View::default()
			},
			0,
		);
	}
	pub(super) fn select_copies(&mut self, d: &Data, policy: u8) {
		let preferred = self.selected.map(|n| parent(d, n));
		let rank = |n: Id| {
			let stamp = d.t.mtime_unix_secs[n.0 as usize];
			let name = d.name(n);
			let copy = name.contains(" (") || name.to_lowercase().contains("copy") || name.contains("コピー");
			(
				policy == 3 && preferred != Some(parent(d, n)),
				policy == 2 && copy,
				if policy == 1 { stamp } else { stamp.saturating_neg() },
				n.0,
			)
		};
		let mut keep = HashMap::new();
		self.selection.bytes = None;
		self.selection.many.clear();
		for (&n, &group) in &self.files.current.copies {
			if self.is_node_staged(n) {
				continue;
			}
			keep.entry(group)
				.and_modify(|old| {
					if rank(n) < rank(*old) {
						*old = n;
					}
				})
				.or_insert(n);
			self.selection.many.insert(n);
		}
		for n in keep.values().filter(|_| self.files.current.view.reference.is_none()) {
			self.selection.many.remove(n);
		}
		self.selected = self.rows.iter().copied().find(|n| self.selection.many.contains(n));
		if self.selection.many.len() == 1 {
			self.selection.many.clear();
		}
		self.files.panel = None;
	}
}

//! Narrow by length, then sample large files. Only a full digest establishes a match.
use super::*;
use sha2::{Digest as _, Sha256};
use std::io::{Read as _, Seek as _, SeekFrom};
const BLOCK: usize = 64 * 1024;
fn hash_file(d: &Data, n: Id, m: &Meter, sample: bool, buf: &mut [u8]) -> Result<[u8; 32], String> {
	let path = PathBuf::from(d.path(n));
	let mark = FileMark::scanned(&d.t, n)?;
	let mut file = File::open(&path).map_err(|e| e.to_string())?;
	let mut hash = Sha256::new();

	let len = d.t.logical_bytes[n.0 as usize];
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
	mark.check(&path)?;
	Ok(hash.finalize().into())
}

fn by_hash(d: &Data, ids: &[Id], m: &Meter, sample: bool, buf: &mut [u8], skipped: &mut usize) -> Result<Vec<Vec<Id>>, String> {
	let mut hashes = HashMap::<[u8; 32], Vec<Id>>::new();
	for &n in ids {
		m.check()?;
		match hash_file(d, n, m, sample, buf) {
			Ok(hash) => hashes.entry(hash).or_default().push(n),
			Err(_) => *skipped += 1,
		}
	}
	m.check()?;
	Ok(hashes.into_values().filter(|v| v.len() > 1).collect())
}

pub(super) fn find(d: &Data, t: &mut Table, m: &Meter) -> Result<(), String> {
	let mut ids = std::mem::take(&mut t.rows);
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
				for sampled in by_hash(d, group, m, true, &mut buf, &mut t.skipped)? {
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
	for group in &mut groups {
		m.check()?;
		if let Some((at, _)) = group.iter().enumerate().min_by_key(|(_, id)| id.0) {
			group.swap(0, at);
		}
	}
	groups.sort_unstable_by_key(|v| (std::cmp::Reverse(len(v[0]).saturating_mul((v.len() - 1) as u64)), v[0].0));
	for (index, mut group) in groups.into_iter().enumerate() {
		m.check()?;
		order(d, &t.view, &mut group);
		for n in group {
			t.rows.push(n);
			t.copies.insert(n, index + 1);
		}
	}
	t.gallery = photos::Gallery::build(d, &t.rows, &t.copies);
	m.check()
}

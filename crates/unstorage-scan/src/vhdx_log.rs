//! Read-only replay of the VHDX log (`[MS-VHDX]` 2.3).
//!
//! Windows may leave metadata updates in the log after a virtual disk is detached. Until the log is applied, the block
//! table in the file is outdated and the guest file system looks as it did some time ago. The updates are applied to
//! what is read, never to the file.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};

use crate::vhdx::{VhdxError, crc32c, read_exact_at, read_u32_le, read_u64_le};

const SECTOR: usize = 4096;
const MAX_LOG_BYTES: u32 = 256 << 20;

/// Location of the log as named by the active VHDX header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LogInfo {
	pub guid: [u8; 16],
	pub offset: u64,
	pub length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Patch {
	Page(u64, Box<[u8; SECTOR]>),
	Zero(u64, u64),
}

/// A stream with pending log updates applied on top.
pub(crate) struct Replayed<R> {
	inner: R,
	pos: u64,
	/// In log order: later patches win.
	patches: Vec<Patch>,
}

impl<R: Read + Seek> Replayed<R> {
	pub(crate) fn new(mut inner: R, log: Option<LogInfo>) -> Result<Self, VhdxError> {
		let patches = match log {
			Some(log) => load_patches(&mut inner, log)?,
			None => Vec::new(),
		};
		Ok(Self { inner, pos: 0, patches })
	}
}

impl<R: Read + Seek> Read for Replayed<R> {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		self.inner.seek(SeekFrom::Start(self.pos))?;
		let n = self.inner.read(buf)?;
		let start = self.pos;
		let end = start + n as u64;
		for patch in &self.patches {
			let (at, len) = match patch {
				Patch::Page(at, _) => (*at, SECTOR as u64),
				Patch::Zero(at, len) => (*at, *len),
			};
			let (from, to) = (at.max(start), at.saturating_add(len).min(end));
			if from >= to {
				continue;
			}
			let within = |x: u64, base: u64| usize::try_from(x - base).map_err(std::io::Error::other);
			let target = &mut buf[within(from, start)?..within(to, start)?];
			match patch {
				Patch::Page(at, data) => target.copy_from_slice(&data[within(from, *at)?..within(to, *at)?]),
				Patch::Zero(..) => target.fill(0),
			}
		}
		self.pos = end;
		Ok(n)
	}
}

impl<R: Read + Seek> Seek for Replayed<R> {
	fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
		self.pos = self.inner.seek(to)?;
		Ok(self.pos)
	}
}

struct Entry {
	sequence: u64,
	tail: usize,
	length: usize,
	patches: Vec<Patch>,
}

fn load_patches<R: Read + Seek>(reader: &mut R, log: LogInfo) -> Result<Vec<Patch>, VhdxError> {
	let length = log.length as usize;
	if log.length == 0 || log.length > MAX_LOG_BYTES || !length.is_multiple_of(SECTOR) {
		return Err(VhdxError::InvalidFormat("VHDX log length out of range"));
	}
	let mut raw = vec![0_u8; length];
	read_exact_at(reader, log.offset, &mut raw)?;
	let entries: BTreeMap<usize, Entry> = (0..length)
		.step_by(SECTOR)
		.filter_map(|at| Some((at, parse_entry(&raw, at, &log.guid)?)))
		.collect();

	// The newest entry whose whole chain back to its tail is intact ends the active sequence.
	let mut heads: Vec<(u64, usize)> = entries.iter().map(|(&at, e)| (e.sequence, at)).collect();
	heads.sort_unstable_by(|a, b| b.cmp(a));
	for (_, head) in heads {
		if let Some(chain) = chain_to(&entries, head, length) {
			return Ok(chain.into_iter().flat_map(|e| e.patches.iter().cloned()).collect());
		}
	}
	Err(VhdxError::InvalidFormat(
		"VHDX log is damaged; start the virtual disk once to repair it",
	))
}

/// Entries from the tail named by `head` up to `head` itself.
fn chain_to(entries: &BTreeMap<usize, Entry>, head: usize, log_length: usize) -> Option<Vec<&Entry>> {
	let last = entries.get(&head)?;
	let mut at = last.tail;
	let mut chain: Vec<&Entry> = Vec::new();
	loop {
		let entry = entries.get(&at)?;
		if chain.last().is_some_and(|p| p.sequence.checked_add(1) != Some(entry.sequence)) || chain.len() > entries.len() {
			return None;
		}
		chain.push(entry);
		if at == head {
			return Some(chain);
		}
		at = (at + entry.length) % log_length;
	}
}

fn parse_entry(log: &[u8], at: usize, guid: &[u8; 16]) -> Option<Entry> {
	if &log[at..at + 4] != b"loge" || &log[at + 32..at + 48] != guid {
		return None;
	}
	let length = read_u32_le(log, at + 8) as usize;
	if length < SECTOR || !length.is_multiple_of(SECTOR) || length > log.len() {
		return None;
	}
	// Entries may wrap around the end of the log.
	let mut raw: Vec<u8> = log[at..].iter().chain(&log[..at]).take(length).copied().collect();
	let expected = read_u32_le(&raw, 4);
	raw[4..8].fill(0);
	if crc32c(&raw) != expected {
		return None;
	}
	let sequence = read_u64_le(&raw, 16);
	let descriptors = read_u32_le(&raw, 24) as usize;
	let mut data_at = descriptors.checked_mul(32)?.checked_add(64)?.next_multiple_of(SECTOR);
	if data_at > length {
		return None;
	}
	let mut patches = Vec::with_capacity(descriptors);
	for descriptor in raw[64..64 + descriptors * 32].as_chunks::<32>().0 {
		let file_offset = read_u64_le(descriptor, 16);
		if read_u64_le(descriptor, 24) != sequence || !file_offset.is_multiple_of(SECTOR as u64) {
			return None;
		}
		match &descriptor[..4] {
			b"zero" => patches.push(Patch::Zero(file_offset, read_u64_le(descriptor, 8))),
			b"desc" => {
				let sector = raw.get(data_at..data_at + SECTOR)?;
				data_at += SECTOR;
				let halves = (u64::from(read_u32_le(sector, 4)) << 32) | u64::from(read_u32_le(sector, SECTOR - 4));
				if &sector[..4] != b"data" || halves != sequence {
					return None;
				}
				let mut page = Box::new([0_u8; SECTOR]);
				page[..8].copy_from_slice(&descriptor[8..16]);
				page[8..SECTOR - 4].copy_from_slice(&sector[8..SECTOR - 4]);
				page[SECTOR - 4..].copy_from_slice(&descriptor[4..8]);
				patches.push(Patch::Page(file_offset, page));
			}
			_ => return None,
		}
	}
	Some(Entry {
		sequence,
		tail: read_u32_le(&raw, 12) as usize,
		length,
		patches,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Cursor;

	const GUID: [u8; 16] = [7; 16];
	const LOG_AT: usize = 8 * SECTOR;
	const LOG_LEN: usize = 8 * SECTOR;
	/// Log offset of sector 5, where the active chain starts in the wrap test.
	const TAIL: u32 = 5 * 4096;

	enum Change {
		Page(u64, u8),
		Zero(u64, u64),
	}

	fn entry(sequence: u64, tail: u32, changes: &[Change]) -> Vec<u8> {
		let pages = changes.iter().filter(|c| matches!(c, Change::Page(..))).count();
		let mut e = vec![0_u8; SECTOR * (1 + pages)];
		let length = u32::try_from(e.len()).unwrap();
		e[..4].copy_from_slice(b"loge");
		e[8..12].copy_from_slice(&length.to_le_bytes());
		e[12..16].copy_from_slice(&tail.to_le_bytes());
		e[16..24].copy_from_slice(&sequence.to_le_bytes());
		e[24..28].copy_from_slice(&u32::try_from(changes.len()).unwrap().to_le_bytes());
		e[32..48].copy_from_slice(&GUID);
		let mut sector = SECTOR;
		for (i, change) in changes.iter().enumerate() {
			let d = 64 + i * 32;
			let (kind, offset) = match change {
				Change::Page(offset, fill) => {
					e[d + 4..d + 16].fill(*fill);
					e[sector..sector + 4].copy_from_slice(b"data");
					e[sector + 4..sector + 8].copy_from_slice(&sequence.to_le_bytes()[4..]);
					e[sector + 8..sector + SECTOR - 4].fill(*fill);
					e[sector + SECTOR - 4..sector + SECTOR].copy_from_slice(&sequence.to_le_bytes()[..4]);
					sector += SECTOR;
					(b"desc", offset)
				}
				Change::Zero(offset, len) => {
					e[d + 8..d + 16].copy_from_slice(&len.to_le_bytes());
					(b"zero", offset)
				}
			};
			e[d..d + 4].copy_from_slice(kind);
			e[d + 16..d + 24].copy_from_slice(&offset.to_le_bytes());
			e[d + 24..d + 32].copy_from_slice(&sequence.to_le_bytes());
		}
		let crc = crc32c(&e);
		e[4..8].copy_from_slice(&crc.to_le_bytes());
		e
	}

	/// File of `0x11` bytes followed by a log holding `entries` at the given sectors, wrapping at its end.
	fn file(entries: &[(usize, Vec<u8>)]) -> Vec<u8> {
		let mut f = vec![0x11_u8; LOG_AT + LOG_LEN];
		f[LOG_AT..].fill(0);
		for (sector, e) in entries {
			for (i, b) in e.iter().enumerate() {
				f[LOG_AT + (sector * SECTOR + i) % LOG_LEN] = *b;
			}
		}
		f
	}

	fn first_pages(f: Vec<u8>) -> Result<Vec<u8>, VhdxError> {
		let log = LogInfo {
			guid: GUID,
			offset: LOG_AT as u64,
			length: u32::try_from(LOG_LEN).unwrap(),
		};
		let mut r = Replayed::new(Cursor::new(f), Some(log))?;
		let mut all = vec![0; 4 * SECTOR];
		// An unaligned read must see the same bytes.
		read_exact_at(&mut r, 0, &mut all[..100])?;
		read_exact_at(&mut r, 100, &mut all[100..])?;
		Ok((0..4)
			.map(|p| {
				let page = &all[p * SECTOR..(p + 1) * SECTOR];
				assert!(page.iter().all(|b| *b == page[0]));
				page[0]
			})
			.collect())
	}

	#[test]
	fn applies_the_active_chain_in_order_across_the_wrap() {
		let s = SECTOR as u64;
		let f = file(&[
			// Left over from before the tail moved on: must not be applied.
			(3, entry(4, 0, &[Change::Page(3 * s, 0xEE)])),
			(5, entry(5, TAIL, &[Change::Page(0, 0x22), Change::Page(s, 0x33)])),
			(0, entry(6, TAIL, &[Change::Zero(s, s), Change::Page(2 * s, 0x44)])),
		]);
		assert_eq!(first_pages(f).unwrap(), [0x22, 0x00, 0x44, 0x11]);
	}

	#[test]
	fn torn_last_entry_falls_back_to_the_intact_chain() {
		let mut torn = entry(8, 0, &[Change::Page(0, 0x55)]);
		*torn.last_mut().unwrap() ^= 1;
		let f = file(&[(0, entry(7, 0, &[Change::Page(0, 0x22)])), (2, torn)]);
		assert_eq!(first_pages(f).unwrap(), [0x22, 0x11, 0x11, 0x11]);
	}

	#[test]
	fn unusable_log_is_an_error_instead_of_outdated_contents() {
		assert!(first_pages(file(&[])).is_err());
	}
}

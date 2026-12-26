//! Read-only NTFS scan from the master file table.
//!
//! Opening a million directories one by one is what makes a directory walk slow. NTFS keeps one record per file in a
//! single table, so reading that table in large pieces yields every name and size at once. Only the boot sector and the
//! table are read, never file contents, and nothing is ever written. Opening a volume needs administrator rights.
//!
//! Names, sizes and flags follow the directory walk exactly, so records made either way can be compared.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use unstorage_core::{ArenaTree, ColdDataPolicy, NameKind, NodeFlags, NodeId, SegmentPool, SymbolId};

use crate::{ScanProgress, windows_file_metrics};

const ROOT: u32 = 5;
/// Records below this describe the file system itself and are not visible as files.
const FIRST_USER_RECORD: u32 = 16;
const MAX_CLUSTER: u64 = 2 << 20;
const PIECE: u64 = 4 << 20;
/// Reads that bypass the Windows cache need buffers and lengths aligned to the largest sector size.
const ALIGNMENT: usize = 4096;
/// Few large reads were measured to be faster on a volume than many small ones.
const MAX_WORKERS: usize = 4;

const ATTR_STANDARD: u32 = 0x10;
const ATTR_LIST: u32 = 0x20;
const ATTR_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE: u32 = 0xC0;
const ATTR_END: u32 = 0xFFFF_FFFF;

const STREAM_COMPRESSED: u16 = 0x0001;
const STREAM_SPARSE: u16 = 0x8000;

const FILE_REPARSE: u32 = 0x0400;
/// On disk this bit means extended attributes. Listings use the same value for files that are fetched when opened.
const FILE_HAS_EXTENDED_ATTRIBUTES: u32 = 0x0004_0000;
const TAG_NAME_SURROGATE: u32 = 0x2000_0000;
/// Transparent system compression. Windows shows such a file as an ordinary one and hides its special attributes.
const TAG_WOF: u32 = 0x8000_0017;

/// Random access to a volume. Offsets, lengths and buffers are always aligned to whole sectors.
pub(crate) trait Volume: Sync + Sized {
	/// Another way in to the same volume. Windows lets only one read at a time through each open handle.
	fn reopen(&self) -> io::Result<Self>;
	fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

/// A mounted drive, opened for reading only.
#[cfg(windows)]
pub(crate) struct Drive {
	letter: char,
	handle: std::fs::File,
}

#[cfg(windows)]
impl Drive {
	pub(crate) fn open(letter: char) -> io::Result<Self> {
		use std::os::windows::fs::OpenOptionsExt as _;
		// Reading a volume through the cache is slower.
		const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
		let handle = std::fs::OpenOptions::new()
			.read(true)
			.custom_flags(FILE_FLAG_NO_BUFFERING)
			.open(format!(r"\\.\{letter}:"))?;
		Ok(Self { letter, handle })
	}
}

struct AlignedBuffer {
	bytes: Vec<u8>,
	start: usize,
	len: usize,
}

impl AlignedBuffer {
	fn new(len: usize) -> Self {
		let len = len.next_multiple_of(ALIGNMENT);
		let bytes = vec![0; len + ALIGNMENT];
		let start = bytes.as_ptr().align_offset(ALIGNMENT);
		Self { bytes, start, len }
	}

	fn get(&mut self) -> &mut [u8] {
		&mut self.bytes[self.start..self.start + self.len]
	}
}

#[cfg(windows)]
impl Volume for Drive {
	fn reopen(&self) -> io::Result<Self> {
		Self::open(self.letter)
	}

	fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
		use std::os::windows::fs::FileExt as _;
		while !buf.is_empty() {
			let n = self.handle.seek_read(buf, offset)?;
			if n == 0 {
				return Err(io::ErrorKind::UnexpectedEof.into());
			}
			offset += n as u64;
			buf = &mut buf[n..];
		}
		Ok(())
	}
}

fn bad(what: &str) -> io::Error {
	io::Error::new(io::ErrorKind::InvalidData, what)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
	Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
	Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
	Some(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// Splits a file reference into record number and sequence number.
fn reference(raw: u64) -> Option<(u32, u16)> {
	let sequence = u16::try_from(raw >> 48).ok()?;
	Some((u32::try_from(raw & 0xFFFF_FFFF_FFFF).ok()?, sequence))
}

#[derive(Debug, Clone, Copy)]
struct Geometry {
	cluster: u64,
	record: usize,
	table_at: u64,
	volume: u64,
}

impl Geometry {
	fn read(volume: &impl Volume) -> io::Result<Self> {
		let mut boot = AlignedBuffer::new(ALIGNMENT);
		volume.read_at(0, boot.get())?;
		Self::parse(boot.get()).ok_or_else(|| bad("not an NTFS volume"))
	}

	fn parse(boot: &[u8]) -> Option<Self> {
		if boot.get(3..11)? != b"NTFS    " {
			return None;
		}
		let sector = u64::from(u16_at(boot, 11)?);
		// Above 0x80 the byte is a negated power of two.
		let sectors = match boot[13] {
			n @ 0..=0x80 => u64::from(n),
			n => 1_u64.checked_shl(256 - u32::from(n))?,
		};
		let cluster = sector.checked_mul(sectors)?;
		let record = match boot[64].cast_signed() {
			n if n > 0 => cluster.checked_mul(u64::from(n.unsigned_abs()))?,
			n => 1_u64.checked_shl(u32::from(n.unsigned_abs()))?,
		};
		let volume = u64_at(boot, 40)?.checked_mul(sector)?;
		let table_at = u64_at(boot, 48)?.checked_mul(cluster)?;
		let sane = sector.is_power_of_two()
			&& (512..=4096).contains(&sector)
			&& cluster.is_power_of_two()
			&& cluster <= MAX_CLUSTER
			&& record.is_power_of_two()
			&& (1024..=65536).contains(&record)
			&& table_at < volume;
		sane.then_some(Self {
			cluster,
			record: usize::try_from(record).ok()?,
			table_at,
			volume,
		})
	}
}

/// Part of the table that lies in one piece on the volume, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Extent {
	table: u64,
	volume: u64,
	len: u64,
}

#[derive(Debug, Default, Clone)]
struct Extents(Vec<Extent>);

impl Extents {
	/// Appends the runs of one attribute, which starts at virtual cluster `vcn`.
	fn append(&mut self, runs: &[u8], vcn: u64, geometry: Geometry) -> Option<()> {
		let mut at = 0;
		let mut table = vcn.checked_mul(geometry.cluster)?;
		let mut cluster = 0_i64;
		while let Some(&head) = runs.get(at) {
			if head == 0 {
				break;
			}
			let (len_size, offset_size) = (usize::from(head & 15), usize::from(head >> 4));
			if len_size == 0 || len_size > 8 || offset_size == 0 || offset_size > 8 {
				// The table itself is never sparse, so a run without a place is damage.
				return None;
			}
			let len_bytes = runs.get(at + 1..at + 1 + len_size)?;
			let offset_bytes = runs.get(at + 1 + len_size..at + 1 + len_size + offset_size)?;
			at += 1 + len_size + offset_size;
			let len = len_bytes.iter().rev().fold(0_u64, |v, &b| (v << 8) | u64::from(b));
			let fill = if offset_bytes[offset_size - 1] & 0x80 == 0 {
				0_u64
			} else {
				u64::MAX
			};
			let step = offset_bytes.iter().rev().fold(fill, |v, &b| (v << 8) | u64::from(b));
			cluster = cluster.checked_add(step.cast_signed())?;
			let volume = u64::try_from(cluster).ok()?.checked_mul(geometry.cluster)?;
			let len = len.checked_mul(geometry.cluster)?;
			if len == 0 || volume.checked_add(len)? > geometry.volume {
				return None;
			}
			self.0.push(Extent { table, volume, len });
			table = table.checked_add(len)?;
		}
		Some(())
	}

	fn read(&self, volume: &impl Volume, mut table: u64, mut buf: &mut [u8]) -> io::Result<()> {
		while !buf.is_empty() {
			let part = self
				.0
				.iter()
				.find(|e| (e.table..e.table + e.len).contains(&table))
				.ok_or_else(|| bad("the file table has a gap"))?;
			let inside = table - part.table;
			let n = usize::try_from(part.len - inside).unwrap_or(usize::MAX).min(buf.len());
			let (now, rest) = buf.split_at_mut(n);
			volume.read_at(part.volume + inside, now)?;
			table += n as u64;
			buf = rest;
		}
		Ok(())
	}
}

/// Undoes the per-sector protection of a record. Returns `false` for free, torn or damaged records.
fn unprotect(record: &mut [u8]) -> bool {
	let fix = || -> Option<(usize, usize)> { Some((usize::from(u16_at(record, 4)?), usize::from(u16_at(record, 6)?))) };
	if !record.starts_with(b"FILE") {
		return false;
	}
	let Some((at, count)) = fix() else {
		return false;
	};
	if count != record.len() / 512 + 1 || at < 42 || at + count * 2 > 510 {
		return false;
	}
	let mark = [record[at], record[at + 1]];
	for sector in 1..count {
		let end = sector * 512 - 2;
		if record[end..end + 2] != mark {
			return false;
		}
		let saved = [record[at + sector * 2], record[at + sector * 2 + 1]];
		record[end..end + 2].copy_from_slice(&saved);
	}
	true
}

struct Attribute<'a> {
	kind: u32,
	raw: &'a [u8],
}

impl<'a> Attribute<'a> {
	fn is_resident(&self) -> bool {
		self.raw[8] == 0
	}

	fn is_named(&self) -> bool {
		self.raw[9] != 0
	}

	fn value(&self) -> Option<&'a [u8]> {
		if !self.is_resident() {
			return None;
		}
		let len = usize::try_from(u32_at(self.raw, 16)?).ok()?;
		let at = usize::from(u16_at(self.raw, 20)?);
		self.raw.get(at..at.checked_add(len)?)
	}

	fn first_cluster(&self) -> Option<u64> {
		u64_at(self.raw, 16)
	}

	fn runs(&self) -> Option<&'a [u8]> {
		self.raw.get(usize::from(u16_at(self.raw, 32)?)..)
	}
}

/// Walks the attributes of an unprotected record and stops at the first one that does not fit.
fn attributes(record: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
	let mut at = usize::from(u16_at(record, 20).unwrap_or(u16::MAX));
	let used = u32_at(record, 24)
		.map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX))
		.min(record.len());
	std::iter::from_fn(move || {
		let kind = u32_at(record, at)?;
		let len = usize::try_from(u32_at(record, at.checked_add(4)?)?).ok()?;
		if kind == ATTR_END || len < 24 {
			return None;
		}
		let end = at.checked_add(len).filter(|&e| e <= used)?;
		let raw = &record[at..end];
		at = end;
		Some(Attribute { kind, raw })
	})
}

/// Finds every part of the table, including the ones its own first record has no room for.
fn locate_table(volume: &impl Volume, geometry: Geometry) -> io::Result<(Extents, u64)> {
	let damaged = || bad("the file table could not be located");
	let mut buffer = AlignedBuffer::new(geometry.record);
	volume.read_at(geometry.table_at, buffer.get())?;
	let record = &mut buffer.get()[..geometry.record];
	if !unprotect(record) {
		return Err(damaged());
	}
	let mut extents = Extents::default();
	let mut size = None;
	let mut list = Vec::new();
	for attribute in attributes(record) {
		match attribute.kind {
			ATTR_DATA if !attribute.is_named() && !attribute.is_resident() => {
				if attribute.first_cluster() == Some(0) {
					size = u64_at(attribute.raw, 48);
				}
				attribute
					.runs()
					.and_then(|r| extents.append(r, attribute.first_cluster()?, geometry))
					.ok_or_else(damaged)?;
			}
			ATTR_LIST => {
				if let Some(value) = attribute.value() {
					list = value.to_vec();
				} else {
					let len = u64_at(attribute.raw, 48)
						.filter(|&n| n <= 1 << 20)
						.and_then(|n| usize::try_from(n).ok())
						.ok_or_else(damaged)?;
					let mut place = Extents::default();
					attribute.runs().and_then(|r| place.append(r, 0, geometry)).ok_or_else(damaged)?;
					let mut whole = AlignedBuffer::new(len);
					place.read(volume, 0, whole.get())?;
					list = whole.get()[..len].to_vec();
				}
			}
			_ => {}
		}
	}

	let mut more = Vec::new();
	let mut at = 0;
	while let (Some(kind), Some(len)) = (u32_at(&list, at), u16_at(&list, at + 4)) {
		if len < 26 {
			break;
		}
		if kind == ATTR_DATA
			&& list.get(at + 6) == Some(&0)
			&& let (Some(first), Some((holder, _))) = (u64_at(&list, at + 8), u64_at(&list, at + 16).and_then(reference))
			&& holder != 0
		{
			more.push((first, holder));
		}
		at += usize::from(len);
	}
	more.sort_unstable();
	for (first, holder) in more {
		// Each part is described by records lying in the parts before it.
		let offset = u64::from(holder) * geometry.record as u64;
		let start = offset - offset % ALIGNMENT as u64;
		let mut buffer = AlignedBuffer::new(geometry.record);
		let buf = buffer.get();
		extents.read(volume, start, buf)?;
		let skip = usize::try_from(offset - start).unwrap_or(0);
		let part = &mut buf[skip..skip + geometry.record];
		if !unprotect(part) {
			return Err(damaged());
		}
		let attribute = attributes(part)
			.find(|a| a.kind == ATTR_DATA && !a.is_named() && !a.is_resident() && a.first_cluster() == Some(first))
			.ok_or_else(damaged)?;
		attribute
			.runs()
			.and_then(|r| extents.append(r, first, geometry))
			.ok_or_else(damaged)?;
	}

	extents.0.sort_unstable_by_key(|e| e.table);
	let size = size.ok_or_else(damaged)?;
	let covered = extents
		.0
		.iter()
		.try_fold(0, |end, e| (e.table == end).then_some(e.table + e.len))
		.ok_or_else(damaged)?;
	if size == 0 || size > covered {
		return Err(damaged());
	}
	Ok((extents, size))
}

const SEEN_BASE: u8 = 1;
const IS_DIR: u8 = 2;

#[derive(Debug, Clone, Copy, Default)]
struct Entry {
	size: u64,
	/// Clusters occupied by all streams together. Small files live inside their record and occupy none.
	allocated: u64,
	mtime: i64,
	stamp: u32,
	attributes: u32,
	tag: u32,
	sequence: u16,
	state: u8,
}

/// What one record adds to a file. Large files spread over several records.
#[derive(Debug, Clone, Copy)]
struct Fact {
	file: u32,
	entry: Entry,
}

#[derive(Debug, Clone, Copy)]
struct Link {
	parent: u32,
	parent_sequence: u16,
	name_len: u16,
	file: u32,
	name_at: u32,
}

#[derive(Debug, Default)]
struct Piece {
	facts: Vec<Fact>,
	links: Vec<Link>,
	names: String,
	damaged: usize,
}

fn unix_secs(filetime: u64) -> i64 {
	i64::try_from(filetime / 10_000_000).map_or(0, |s| (s - 11_644_473_600).max(0))
}

impl Piece {
	fn add(&mut self, number: u32, record: &mut [u8]) {
		if !record.starts_with(b"FILE") {
			// Never used, or marked unusable by the file system itself.
			return;
		}
		if u16_at(record, 22).is_none_or(|flags| flags & 1 == 0) {
			return;
		}
		if !unprotect(record) || self.read_record(number, record).is_none() {
			self.damaged += 1;
		}
	}

	fn read_record(&mut self, number: u32, record: &[u8]) -> Option<()> {
		let base = u64_at(record, 32)?;
		let file = if base == 0 { number } else { reference(base)?.0 };
		let mut entry = Entry::default();
		if base == 0 {
			entry.sequence = u16_at(record, 16)?;
			entry.state = SEEN_BASE | if u16_at(record, 22)? & 2 == 0 { 0 } else { IS_DIR };
		}
		for attribute in attributes(record) {
			match attribute.kind {
				ATTR_STANDARD => {
					let value = attribute.value()?;
					entry.mtime = unix_secs(u64_at(value, 8)?);
					entry.stamp = crate::scanned::stamp(u64_at(value, 8)?, u64_at(value, 0)?);
					entry.attributes = u32_at(value, 32)? & !FILE_HAS_EXTENDED_ATTRIBUTES;
				}
				ATTR_NAME => {
					let value = attribute.value()?;
					let (len, namespace) = (usize::from(*value.get(64)?), *value.get(65)?);
					// The short name is a second name of the same entry.
					if namespace != 2 {
						let (parent, parent_sequence) = reference(u64_at(value, 0)?)?;
						self.add_name(file, parent, parent_sequence, value.get(66..66 + len * 2)?)?;
					}
				}
				ATTR_DATA => {
					let mut size = 0;
					if let Some(value) = attribute.value() {
						size = value.len() as u64;
					} else if attribute.first_cluster()? == 0 {
						size = u64_at(attribute.raw, 48)?;
						// Compressed and sparse streams keep what they really occupy in a field of their own.
						let packed = u16_at(attribute.raw, 12)? & (STREAM_COMPRESSED | STREAM_SPARSE) != 0;
						let occupied = u64_at(attribute.raw, if packed { 64 } else { 40 })?;
						entry.allocated = entry.allocated.saturating_add(occupied);
					}
					// Files compressed by Windows itself keep their contents in a named stream.
					if !attribute.is_named() {
						entry.size = size;
					}
				}
				ATTR_REPARSE => {
					// Only a link with a long target needs room outside the record.
					let outside = if entry.state & IS_DIR != 0 { TAG_NAME_SURROGATE } else { 0 };
					entry.tag = attribute.value().and_then(|v| u32_at(v, 0)).unwrap_or(outside);
				}
				_ => {}
			}
		}
		self.facts.push(Fact { file, entry });
		Some(())
	}

	fn add_name(&mut self, file: u32, parent: u32, parent_sequence: u16, raw: &[u8]) -> Option<()> {
		let start = self.names.len();
		if raw.iter().skip(1).step_by(2).all(|&b| b == 0) && raw.iter().step_by(2).all(u8::is_ascii) {
			self.names.extend(raw.iter().step_by(2).map(|&b| char::from(b)));
		} else {
			let units = raw.as_chunks::<2>().0.iter().map(|&unit| u16::from_le_bytes(unit));
			self.names
				.extend(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
		}
		self.links.push(Link {
			parent,
			parent_sequence,
			name_len: u16::try_from(self.names.len() - start).ok()?,
			file,
			name_at: u32::try_from(start).ok()?,
		});
		Some(())
	}
}

/// A name in the tree's name table, together with where it belongs.
#[derive(Debug, Clone, Copy)]
struct Place {
	parent: u32,
	file: u32,
	symbol: SymbolId,
	parent_sequence: u16,
}

/// Everything known about the volume, collected while the table is still being read.
struct Collected {
	entries: Vec<Entry>,
	places: Vec<Place>,
	names: SegmentPool,
	kinds: Vec<NameKind>,
	damaged: usize,
}

impl Collected {
	fn new(total: usize) -> Self {
		Self {
			entries: vec![Entry::default(); total],
			places: Vec::with_capacity(total),
			names: SegmentPool::new(),
			kinds: Vec::new(),
			damaged: 0,
		}
	}

	fn symbol(&mut self, name: &str) -> SymbolId {
		let symbol = self.names.intern(name);
		if symbol.0 as usize == self.kinds.len() {
			self.kinds.push(NameKind::of(name));
		}
		symbol
	}

	fn add(&mut self, piece: &Piece) {
		self.damaged += piece.damaged;
		for fact in &piece.facts {
			let Some(entry) = self.entries.get_mut(fact.file as usize) else {
				continue;
			};
			let new = fact.entry;
			entry.size = entry.size.max(new.size);
			entry.allocated = entry.allocated.saturating_add(new.allocated);
			entry.mtime = entry.mtime.max(new.mtime);
			entry.stamp = entry.stamp.max(new.stamp);
			entry.attributes |= new.attributes;
			entry.tag |= new.tag;
			entry.sequence |= new.sequence;
			entry.state |= new.state;
		}
		for link in piece.links.iter().filter(|l| l.file >= FIRST_USER_RECORD) {
			let start = link.name_at as usize;
			let name = piece.names.get(start..start + usize::from(link.name_len)).unwrap_or_default();
			let symbol = self.symbol(name);
			self.places.push(Place {
				parent: link.parent,
				file: link.file,
				symbol,
				parent_sequence: link.parent_sequence,
			});
		}
	}
}

/// Pieces on their way from the readers to the collector, which takes them in table order.
#[derive(Default)]
struct Queue {
	ready: BTreeMap<usize, Piece>,
	failed: Option<io::Error>,
}

fn collect(volume: &impl Volume, geometry: Geometry, progress: &ScanProgress) -> io::Result<Collected> {
	let (extents, size) = locate_table(volume, geometry)?;
	let record = geometry.record as u64;
	let total = usize::try_from(size / record).map_err(|_| bad("the file table is too large"))?;
	if u32::try_from(total).is_err() {
		return Err(bad("the file table is too large"));
	}
	let count = usize::try_from(size.div_ceil(PIECE)).map_err(|_| bad("the file table is too large"))?;
	let next = AtomicUsize::new(0);
	let queue = Mutex::new(Queue::default());
	let arrived = Condvar::new();
	let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, MAX_WORKERS));
	let give = |index: usize, result: io::Result<Piece>| {
		let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
		match result {
			Ok(piece) => {
				queue.ready.insert(index, piece);
			}
			Err(e) => {
				queue.failed = Some(e);
				next.store(count, Ordering::Relaxed);
			}
		}
		arrived.notify_one();
	};
	let read = || {
		let volume = match volume.reopen() {
			Ok(volume) => volume,
			Err(e) => return give(0, Err(e)),
		};
		let mut buffer = AlignedBuffer::new(usize::try_from(PIECE).unwrap_or(0));
		loop {
			let index = next.fetch_add(1, Ordering::Relaxed);
			if index >= count || progress.cancelled.load(Ordering::Relaxed) {
				break;
			}
			let start = index as u64 * PIECE;
			let want = usize::try_from(PIECE.min(size - start)).unwrap_or(0);
			// The last piece may end inside a sector, but the clusters behind it reach further.
			let whole = &mut buffer.get()[..want.next_multiple_of(ALIGNMENT)];
			let result = extents.read(&volume, start, whole).map(|()| {
				let mut piece = Piece::default();
				for (i, raw) in whole[..want].chunks_exact_mut(geometry.record).enumerate() {
					if let Ok(number) = u32::try_from(start / record + i as u64) {
						piece.add(number, raw);
					}
				}
				progress.entries.fetch_add(piece.links.len(), Ordering::Relaxed);
				piece
			});
			give(index, result);
		}
	};
	let collected = std::thread::scope(|scope| {
		for _ in 0..workers {
			scope.spawn(read);
		}
		let mut all = Collected::new(total);
		for index in 0..count {
			let mut waiting = queue.lock().unwrap_or_else(PoisonError::into_inner);
			let piece = loop {
				if let Some(e) = waiting.failed.take() {
					return Err(e);
				}
				if let Some(piece) = waiting.ready.remove(&index) {
					break piece;
				}
				// Cancelled readers leave without a word, so look up now and then.
				waiting = arrived
					.wait_timeout(waiting, Duration::from_millis(50))
					.unwrap_or_else(PoisonError::into_inner)
					.0;
				progress.check()?;
			};
			drop(waiting);
			all.add(&piece);
		}
		Ok(all)
	})?;
	progress.check()?;
	// Records being rewritten at this moment may look torn. More than a few means something is wrong.
	if collected.damaged > 64 + total / 1000 {
		return Err(bad("too many unreadable records in the file table"));
	}
	Ok(collected)
}

/// Names grouped by folder, so that each folder's children lie next to each other.
struct Folders {
	/// Where the children of each record start; one longer than the table.
	starts: Vec<u32>,
	children: Vec<(SymbolId, u32)>,
}

impl Folders {
	fn group(entries: &[Entry], places: &[Place]) -> Self {
		let fits = |p: &Place| {
			let known = |n: u32| entries.get(n as usize).filter(|e| e.state & SEEN_BASE != 0);
			known(p.file).is_some() && known(p.parent).is_some_and(|e| e.state & IS_DIR != 0 && e.sequence == p.parent_sequence)
		};
		let mut starts = vec![0_u32; entries.len() + 1];
		for place in places.iter().filter(|p| fits(p)) {
			starts[place.parent as usize + 1] += 1;
		}
		for i in 1..starts.len() {
			starts[i] += starts[i - 1];
		}
		let mut slots = starts.clone();
		let mut children = vec![(SymbolId(0), 0); starts.last().map_or(0, |&n| n as usize)];
		for place in places.iter().filter(|p| fits(p)) {
			let slot = &mut slots[place.parent as usize];
			children[*slot as usize] = (place.symbol, place.file);
			*slot += 1;
		}
		Self { starts, children }
	}

	fn of(&self, folder: u32) -> &[(SymbolId, u32)] {
		let at = folder as usize;
		&self.children[self.starts[at] as usize..self.starts[at + 1] as usize]
	}
}

/// Builds the tree of the whole volume.
pub(crate) fn scan(
	volume: &impl Volume,
	root_path: &str,
	scanned_at_unix_secs: i64,
	cold_policy: ColdDataPolicy,
	progress: &ScanProgress,
) -> io::Result<ArenaTree> {
	let geometry = Geometry::read(volume)?;
	let mut all = collect(volume, geometry, progress)?;
	progress.assembling.store(true, Ordering::Relaxed);
	if all.entries.get(ROOT as usize).is_none_or(|e| e.state & IS_DIR == 0) {
		return Err(bad("the volume has no root folder"));
	}
	let root_name = all.symbol(root_path);
	let Collected {
		entries,
		places,
		names,
		kinds,
		..
	} = all;
	let folders = Folders::group(&entries, &places);
	drop(places);

	let mut tree = ArenaTree::with_capacity(folders.children.len() + 1);
	tree.segments = names;
	root_path.clone_into(&mut tree.root_path);
	tree.scanned_at_unix_secs = scanned_at_unix_secs;
	tree.measured_sizes = true;
	let mut add = |parent, symbol: SymbolId, logical, allocated, (mtime, stamp), flags| {
		let id = tree.add_symbol(parent, symbol, kinds[symbol.0 as usize], logical, allocated, mtime, flags);
		tree.stamp[id.0 as usize] = stamp;
		id
	};
	let root = add(NodeId::NONE, root_name, 0, 0, (entries[ROOT as usize].mtime, 0), NodeFlags::IS_DIR);
	let mut opened = vec![false; entries.len()];
	opened[ROOT as usize] = true;
	let mut found = vec![(ROOT, root)];
	let mut at = 0;
	while let Some(&(folder, node)) = found.get(at) {
		at += 1;
		if at % 4096 == 0 {
			progress.check()?;
		}
		for &(name, file) in folders.of(folder) {
			let entry = &entries[file as usize];
			let is_dir = entry.state & IS_DIR != 0;
			let is_link = entry.attributes & FILE_REPARSE != 0;
			if is_link && entry.tag & TAG_NAME_SURROGATE != 0 {
				add(node, name, 0, 0, (0, 0), NodeFlags::IS_SYMLINK_OR_JUNCTION);
			} else if is_dir && is_link {
				let flags = NodeFlags::IS_DIR.union(NodeFlags::IS_SYMLINK_OR_JUNCTION);
				add(node, name, 0, 0, (entry.mtime, 0), flags);
			} else if is_dir {
				let child = add(node, name, 0, 0, (entry.mtime, 0), NodeFlags::IS_DIR);
				if !std::mem::replace(&mut opened[file as usize], true) {
					found.push((file, child));
				}
			} else {
				let attributes = if entry.tag == TAG_WOF { 0 } else { entry.attributes };
				let (logical, _, flags) = windows_file_metrics(entry.size, attributes);
				// Folders are visited level by level, so the name closest to the root stands for the file. Copies deeper
				// down, such as build output linked into its cache, free nothing by themselves.
				let (allocated, flags) = if std::mem::replace(&mut opened[file as usize], true) {
					(0, flags.union(NodeFlags::IS_HARDLINK_DEDUPED))
				} else {
					(entry.allocated, flags)
				};
				add(node, name, logical, allocated, (entry.mtime, entry.stamp), flags);
			}
		}
	}
	progress.folders.store(found.len(), Ordering::Relaxed);
	progress.assembled.store(tree.len(), Ordering::Relaxed);
	tree.rollup_subtree_sizes();
	progress.check()?;
	tree.refine_semantic_categories(scanned_at_unix_secs, cold_policy);
	Ok(tree)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::Arc;

	const RECORD: usize = 1024;
	const CLUSTER: usize = 4096;
	const TABLE: [usize; 3] = [16, 40, 30];

	#[derive(Clone)]
	struct Image(Arc<Vec<u8>>);

	impl Image {
		fn edit(&mut self) -> &mut Vec<u8> {
			Arc::make_mut(&mut self.0)
		}
	}

	impl Volume for Image {
		fn reopen(&self) -> io::Result<Self> {
			Ok(self.clone())
		}

		fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
			let misaligned = offset % 4096 + (buf.len() % 4096) as u64 + buf.as_ptr().align_offset(4096) as u64;
			assert_eq!(misaligned, 0, "uncached reads need whole sectors and an aligned buffer");
			let at = usize::try_from(offset).unwrap();
			let from = self.0.get(at..at + buf.len()).ok_or(io::ErrorKind::UnexpectedEof)?;
			buf.copy_from_slice(from);
			Ok(())
		}
	}

	fn attribute(kind: u32, value: &[u8]) -> Vec<u8> {
		let len = (24 + value.len()).next_multiple_of(8);
		let mut a = vec![0; len];
		a[..4].copy_from_slice(&kind.to_le_bytes());
		a[4..8].copy_from_slice(&u32::try_from(len).unwrap().to_le_bytes());
		a[16..20].copy_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
		a[20] = 24;
		a[24..24 + value.len()].copy_from_slice(value);
		a
	}

	fn data(first: u64, size: u64, runs: &[u8]) -> Vec<u8> {
		let len = (64 + runs.len() + 1).next_multiple_of(8);
		let mut a = vec![0; len];
		a[..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
		a[4..8].copy_from_slice(&u32::try_from(len).unwrap().to_le_bytes());
		a[8] = 1;
		a[16..24].copy_from_slice(&first.to_le_bytes());
		a[32] = 64;
		a[40..48].copy_from_slice(&size.next_multiple_of(CLUSTER as u64).to_le_bytes());
		a[48..56].copy_from_slice(&size.to_le_bytes());
		a[64..64 + runs.len()].copy_from_slice(runs);
		a
	}

	/// A compressed or sparse stream, which occupies less than its length.
	fn packed(name: &str, flag: u16, size: u64, occupied: u64) -> Vec<u8> {
		let mut a = vec![0; 120];
		a[..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
		a[4..8].copy_from_slice(&120_u32.to_le_bytes());
		a[8] = 1;
		a[9] = u8::try_from(name.len()).unwrap();
		a[10] = 80;
		a[12..14].copy_from_slice(&flag.to_le_bytes());
		a[32] = 72;
		a[40..48].copy_from_slice(&size.next_multiple_of(16 * CLUSTER as u64).to_le_bytes());
		a[48..56].copy_from_slice(&size.to_le_bytes());
		a[64..72].copy_from_slice(&occupied.to_le_bytes());
		for (i, unit) in name.encode_utf16().enumerate() {
			a[80 + i * 2..82 + i * 2].copy_from_slice(&unit.to_le_bytes());
		}
		a
	}

	fn standard(unix: u64, attributes: u32) -> Vec<u8> {
		let mut v = vec![0; 48];
		v[8..16].copy_from_slice(&((unix + 11_644_473_600) * 10_000_000).to_le_bytes());
		v[32..36].copy_from_slice(&attributes.to_le_bytes());
		attribute(ATTR_STANDARD, &v)
	}

	fn name(parent: u64, namespace: u8, text: &str) -> Vec<u8> {
		let units: Vec<u16> = text.encode_utf16().collect();
		let mut v = vec![0; 66];
		v[..8].copy_from_slice(&(parent + (1 << 48)).to_le_bytes());
		v[64] = u8::try_from(units.len()).unwrap();
		v[65] = namespace;
		v.extend(units.iter().flat_map(|u| u.to_le_bytes()));
		attribute(ATTR_NAME, &v)
	}

	fn record(flags: u16, base: u64, attributes: &[Vec<u8>]) -> Vec<u8> {
		let mut r = vec![0; RECORD];
		r[..4].copy_from_slice(b"FILE");
		r[4] = 48;
		r[6] = 3;
		r[16] = 1;
		r[20] = 56;
		r[22..24].copy_from_slice(&flags.to_le_bytes());
		r[32..40].copy_from_slice(&base.to_le_bytes());
		let mut at = 56;
		for a in attributes {
			r[at..at + a.len()].copy_from_slice(a);
			at += a.len();
		}
		r[at..at + 4].copy_from_slice(&ATTR_END.to_le_bytes());
		r[24..28].copy_from_slice(&u32::try_from(at + 8).unwrap().to_le_bytes());
		r[48..50].copy_from_slice(&[7, 0]);
		for sector in 1..3 {
			let end = sector * 512 - 2;
			let saved = [r[end], r[end + 1]];
			r[48 + sector * 2..50 + sector * 2].copy_from_slice(&saved);
			r[end..end + 2].copy_from_slice(&[7, 0]);
		}
		r
	}

	/// A volume whose table lies in three places; the third is described by an extension record in the second.
	fn sample() -> Image {
		const FILE: u16 = 1;
		const DIR: u16 = 3;
		let mut records = vec![vec![0; RECORD]; 48];
		let size = (48 * RECORD) as u64;
		let mut list = vec![0; 32];
		list[..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
		list[4] = 32;
		list[8] = 8;
		list[16..24].copy_from_slice(&(17_u64 + (1 << 48)).to_le_bytes());
		records[0] = record(
			FILE,
			0,
			&[
				attribute(ATTR_LIST, &list),
				data(0, size, &[0x11, 4, 16, 0x11, 4, 24]),
				name(5, 3, "$MFT"),
			],
		);
		records[5] = record(DIR, 0, &[standard(1_000, 0), name(5, 3, ".")]);
		records[11] = record(DIR, 0, &[standard(1, 0), name(5, 3, "$Extend")]);
		records[17] = record(FILE, 1 << 48, &[data(8, 0, &[0x11, 4, 30])]);
		records[18] = record(DIR, 0, &[standard(1_000, 0), name(5, 1, "projects")]);
		records[19] = record(
			FILE,
			0,
			&[
				standard(2_000, FILE_HAS_EXTENDED_ATTRIBUTES | 0x20),
				name(18, 2, "LONGNA~1.TXT"),
				name(18, 1, "long name 日本語.txt"),
				attribute(ATTR_DATA, b"hello"),
			],
		);
		// Two names of one file, whose size is kept in an extension record.
		records[20] = record(FILE, 0, &[standard(3_000, 0x20), name(18, 0, "a.bin"), name(5, 0, "b.bin")]);
		records[21] = record(FILE, 20 + (1 << 48), &[data(0, 9_000, &[0x11, 3, 60])]);
		records[22] = record(
			DIR,
			0,
			&[
				standard(1, FILE_REPARSE),
				name(5, 1, "junction"),
				attribute(ATTR_REPARSE, &0xA000_0003_u32.to_le_bytes()),
			],
		);
		records[23] = record(
			FILE,
			0,
			&[
				standard(4_000, FILE_REPARSE | FILE_HAS_EXTENDED_ATTRIBUTES | 0x0040_0200),
				name(18, 0, "packed.dll"),
				packed("", STREAM_SPARSE, 5_000, 0),
				packed("WofCompressedData", 0, 1_800, 0),
				attribute(ATTR_REPARSE, &TAG_WOF.to_le_bytes()),
			],
		);
		records[24] = record(
			FILE,
			0,
			&[
				standard(1, 0x0040_0000),
				name(18, 0, "cloud.mov"),
				packed("", STREAM_SPARSE, 1 << 30, 0),
			],
		);
		records[25] = record(0, 0, &[standard(1, 0), name(18, 0, "deleted.txt")]);
		records[26] = record(FILE, 0, &[standard(1, 0), name(11, 0, "$UsnJrnl")]);
		// In the third part of the table; its folder was replaced since, so the sequence number no longer fits.
		let mut stale = name(18, 0, "stale.txt");
		stale[24 + 6] = 9;
		records[27] = record(
			FILE,
			0,
			&[
				standard(1, 0x0800),
				name(18, 0, "squeezed.log"),
				packed("", STREAM_COMPRESSED, 100_000, 24_576),
			],
		);
		records[40] = record(FILE, 0, &[standard(1, 0), stale]);
		records[41] = record(FILE, 0, &[standard(5_000, 0), name(18, 0, "last.txt"), data(0, 1, &[])]);

		let mut image = vec![0_u8; 80 * CLUSTER];
		image[3..11].copy_from_slice(b"NTFS    ");
		image[11..13].copy_from_slice(&512_u16.to_le_bytes());
		image[13] = 8;
		image[40..48].copy_from_slice(&640_u64.to_le_bytes());
		image[48..56].copy_from_slice(&16_u64.to_le_bytes());
		image[64] = (-10_i8).cast_unsigned();
		for (i, r) in records.iter().enumerate() {
			let at = TABLE[i / 16] * CLUSTER + i % 16 * RECORD;
			image[at..at + RECORD].copy_from_slice(r);
		}
		Image(Arc::new(image))
	}

	fn listing(tree: &ArenaTree) -> Vec<(String, u64, u64, i64, NodeFlags)> {
		let mut all: Vec<_> = (0..tree.len())
			.map(|i| {
				let id = NodeId(u32::try_from(i).unwrap());
				(
					tree.node_path(id),
					tree.logical_bytes[i],
					tree.allocated_bytes[i],
					tree.mtime_unix_secs[i],
					tree.flags[i],
				)
			})
			.collect();
		all.sort_by(|a, b| a.0.cmp(&b.0));
		all
	}

	fn run(image: &Image) -> io::Result<ArenaTree> {
		scan(image, "X:\\", 10_000, ColdDataPolicy::default(), &ScanProgress::default())
	}

	#[test]
	fn reads_names_sizes_and_links_like_a_directory_walk() {
		let tree = run(&sample()).unwrap();
		let dir = NodeFlags::IS_DIR;
		let none = NodeFlags::default();
		let expected = [
			("X:", 1_073_864_830, 106_496, 5_000, dir),
			("X:\\b.bin", 9_000, 12_288, 3_000, none),
			("X:\\junction", 0, 0, 0, NodeFlags::IS_SYMLINK_OR_JUNCTION),
			("X:\\projects", 1_073_855_830, 94_208, 5_000, dir),
			("X:\\projects\\a.bin", 9_000, 0, 3_000, NodeFlags::IS_HARDLINK_DEDUPED),
			("X:\\projects\\cloud.mov", 1 << 30, 0, 1, NodeFlags::IS_CLOUD_PLACEHOLDER),
			("X:\\projects\\last.txt", 1, 4_096, 5_000, none),
			("X:\\projects\\long name 日本語.txt", 5, 0, 2_000, none),
			("X:\\projects\\packed.dll", 5_000, 65_536, 4_000, none),
			("X:\\projects\\squeezed.log", 100_000, 24_576, 1, none),
		];
		let got = listing(&tree);
		let got: Vec<_> = got.iter().map(|e| (e.0.as_str(), e.1, e.2, e.3, e.4)).collect();
		assert_eq!(got, expected);

		// The estimate is what a walk through the folders would have counted: both names, whole lengths, no cloud file.
		assert!(tree.measured_sizes);
		assert_eq!(tree.estimated_allocated_bytes()[0], 12_288 * 2 + 4_096 * 2 + 8_192 + 102_400);
	}

	#[test]
	fn refuses_other_file_systems_and_a_table_with_gaps() {
		let mut other = sample();
		other.edit()[3..11].copy_from_slice(b"EXFAT   ");
		assert!(run(&other).is_err());

		// Without its extension record the third part of the table is unknown: no partial result.
		let mut gap = sample();
		let at = TABLE[1] * CLUSTER + RECORD;
		gap.edit()[at..at + 4].copy_from_slice(b"BAAD");
		assert!(run(&gap).is_err());
	}

	#[test]
	fn torn_records_are_left_out() {
		let mut torn = sample();
		let at = TABLE[1] * CLUSTER + 3 * RECORD;
		torn.edit()[at + 510] ^= 1;
		let names: Vec<_> = listing(&run(&torn).unwrap()).into_iter().map(|e| e.0).collect();
		assert_eq!(names.len(), 9);
		assert!(!names.iter().any(|n| n.contains("long name")));
	}

	#[test]
	fn damaged_volumes_never_panic() {
		let good = sample().0;
		let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
		let mut random = || {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			usize::try_from(seed >> 33).unwrap()
		};
		let mut read = 0;
		for _ in 0..6_000 {
			let mut image = Vec::clone(&good);
			for _ in 0..=(random() % 4) {
				let base = match random() % 5 {
					0 => 0,
					n => (TABLE[n % 3] * CLUSTER) + random() % 12 * RECORD,
				};
				image[base + random() % 300] = u8::try_from(random() % 256).unwrap();
			}
			read += usize::from(run(&Image(Arc::new(image))).is_ok());
		}
		assert!(read > 1_000, "most damage stays inside single records: {read}");
	}
}

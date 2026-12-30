//! Compact columnar binary snapshot codec (`.unsnap`) for **U.N. Storage**.
//!
//! Layout (`UNSTSNAP` v1):
//! - **40-byte Header**:
//!   - `[0..8]`: Magic `b"UNSTSNAP"`
//!   - `[8..10]`: Format version `u16` (`1`)
//!   - `[10..12]`: Header flags `u16` (`bit 0 = LZ4 block compressed`)
//!   - `[12..20]`: `scanned_at_unix_secs: i64`
//!   - `[20..24]`: `node_count: u32`
//!   - `[24..28]`: `symbol_count: u32`
//!   - `[28..32]`: `uncompressed_len: u32`
//!   - `[32..40]`: `xxh64_checksum: u64` over the uncompressed columnar payload
//! - **Columnar Payload** (LZ4-compressed):
//!   - Scan metadata (`root_path`, `volume_total_bytes`, `volume_free_bytes`)
//!   - Section 1: Interned Segment Dictionary (`symbol_count` varint byte lengths + contiguous UTF-8 blob)
//!   - Section 2: Topology & Symbol columns (`parent_delta` varint `u32`, `name_symbol_id` varint `u32`)
//!   - Section 3: Metrics & Semantic columns (`flags` `u16` LE, `category` `u8`, `evidence` `u8`,
//!     leaf-only `logical_bytes` + `allocated_bytes` varint `u64`, leaf/empty-dir `mtime_delta` `ZigZag` varint `i64`).
//!   - Directory subtree totals (`logical_bytes`, `allocated_bytes`, `descendant_count`, max `mtime`) are
//!     reconstructed via [`ArenaTree::rollup_subtree_sizes`] in milliseconds on load.

use std::fmt;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use crate::{ArenaTree, ClassificationEvidence, NodeFlags, NodeId, ReclaimCategory, SegmentPool, SymbolId};

pub const UNSNAP_MAGIC: &[u8; 8] = b"UNSTSNAP";
pub const UNSNAP_VERSION: u16 = 1;
const FLAG_LZ4_COMPRESSED: u16 = 1 << 0;
/// See [`ArenaTree::measured_sizes`]. Readers that do not know it treat the sizes as estimates.
const FLAG_MEASURED_SIZES: u16 = 1 << 1;
const HEADER_LEN: usize = 40;
/// Hard safety ceiling on single-snapshot uncompressed payload (1.5 GiB) and node count (100M) against untrusted inputs.
const MAX_UNCOMPRESSED_LEN: usize = 1_536 * 1024 * 1024;
const MAX_SNAPSHOT_NODES: usize = 100_000_000;

#[derive(Debug)]
pub enum SnapshotError {
	Io(std::io::Error),
	InvalidMagic,
	UnsupportedVersion(u16),
	CorruptPayload(&'static str),
	ChecksumMismatch { expected: u64, actual: u64 },
	LimitExceeded(&'static str),
}

impl fmt::Display for SnapshotError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Io(err) => write!(f, "snapshot I/O error: {err}"),
			Self::InvalidMagic => write!(f, "invalid .unsnap magic header (expected UNSTSNAP)"),
			Self::UnsupportedVersion(ver) => write!(f, "unsupported .unsnap format version: {ver}"),
			Self::CorruptPayload(msg) => write!(f, "corrupt .unsnap payload: {msg}"),
			Self::ChecksumMismatch { expected, actual } => {
				write!(f, ".unsnap XXH64 checksum mismatch (expected {expected:#018x}, got {actual:#018x})")
			}
			Self::LimitExceeded(msg) => write!(f, ".unsnap safety limit exceeded: {msg}"),
		}
	}
}

impl std::error::Error for SnapshotError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Io(err) => Some(err),
			_ => None,
		}
	}
}

impl From<std::io::Error> for SnapshotError {
	fn from(value: std::io::Error) -> Self {
		Self::Io(value)
	}
}

/// Serializes an [`ArenaTree`] into `.unsnap` format and writes it to `writer`.
///
/// # Errors
/// Returns [`SnapshotError`] if writing fails or payload exceeds format limits.
pub fn save_unsnap<W: Write>(tree: &ArenaTree, mut writer: W) -> Result<usize, SnapshotError> {
	let node_count = u32::try_from(tree.len()).map_err(|_| SnapshotError::LimitExceeded("node count exceeds u32::MAX"))?;
	let symbol_count = u32::try_from(tree.segments.len()).map_err(|_| SnapshotError::LimitExceeded("symbol count exceeds u32::MAX"))?;

	let mut raw = Vec::with_capacity(tree.len().saturating_mul(14).saturating_add(tree.segments.blob_bytes_len() + 128));

	// Metadata
	write_varint_u64(&mut raw, tree.root_path.len() as u64);
	raw.extend_from_slice(tree.root_path.as_bytes());
	write_varint_u64(&mut raw, tree.volume_total_bytes);
	write_varint_u64(&mut raw, tree.volume_free_bytes);

	// Section 1: Interned Segment Dictionary
	for (_, seg) in tree.segments.iter() {
		write_varint_u64(&mut raw, seg.len() as u64);
	}
	for (_, seg) in tree.segments.iter() {
		raw.extend_from_slice(seg.as_bytes());
	}

	// Section 2a: Topology parent_delta (0 = NONE, else idx - parent_idx)
	for (idx, &p) in tree.parent.iter().enumerate() {
		if p.is_some() {
			let p_idx = p.0 as usize;
			if p_idx >= idx {
				return Err(SnapshotError::CorruptPayload("parent NodeId must precede child NodeId"));
			}
			write_varint_u64(&mut raw, (idx - p_idx) as u64);
		} else {
			write_varint_u64(&mut raw, 0);
		}
	}

	// Section 2b: SymbolId column
	for &sym in &tree.name {
		write_varint_u64(&mut raw, u64::from(sym.0));
	}

	// Section 3a: NodeFlags (u16 LE) & has_children bitmap bit folded into decode via topology!
	for &fl in &tree.flags {
		raw.extend_from_slice(&fl.0.to_le_bytes());
	}

	// Section 3b & 3c: Contiguous byte columns for category and evidence (compresses dramatically under LZ4)
	raw.extend(tree.category.iter().map(|&c| c as u8));
	raw.extend(tree.evidence.iter().map(|&e| e as u8));

	// Section 3d & 3e: Leaf-only sizes and mtime_delta relative to scanned_at_unix_secs
	// (Internal nodes with children have sizes & max mtime reconstructed by rollup_subtree_sizes on load;
	//  empty directories with no children retain their own mtime!)
	for idx in 0..tree.len() {
		if tree.first_child[idx].is_none() {
			write_varint_u64(&mut raw, tree.logical_bytes[idx]);
			write_varint_u64(&mut raw, tree.allocated_bytes[idx]);
			let delta = tree.mtime_unix_secs[idx].wrapping_sub(tree.scanned_at_unix_secs);
			write_varint_u64(&mut raw, zigzag_encode(delta));
		}
	}

	let uncompressed_len = u32::try_from(raw.len()).map_err(|_| SnapshotError::LimitExceeded("uncompressed snapshot exceeds 4 GiB"))?;
	let checksum = xxh64(&raw, 0x554E_5354_534E_4150);
	let compressed = lz4_flex::compress(&raw);

	let mut header = [0_u8; HEADER_LEN];
	header[0..8].copy_from_slice(UNSNAP_MAGIC);
	header[8..10].copy_from_slice(&UNSNAP_VERSION.to_le_bytes());
	let flags = FLAG_LZ4_COMPRESSED | if tree.measured_sizes { FLAG_MEASURED_SIZES } else { 0 };
	header[10..12].copy_from_slice(&flags.to_le_bytes());
	header[12..20].copy_from_slice(&tree.scanned_at_unix_secs.to_le_bytes());
	header[20..24].copy_from_slice(&node_count.to_le_bytes());
	header[24..28].copy_from_slice(&symbol_count.to_le_bytes());
	header[28..32].copy_from_slice(&uncompressed_len.to_le_bytes());
	header[32..40].copy_from_slice(&checksum.to_le_bytes());

	writer.write_all(&header)?;
	writer.write_all(&compressed)?;
	writer.flush()?;
	Ok(HEADER_LEN + compressed.len())
}

/// Saves an [`ArenaTree`] to a `.unsnap` file path using buffered I/O.
///
/// # Errors
/// Returns [`SnapshotError`] if creating or writing the file fails.
pub fn save_unsnap_to_file(tree: &ArenaTree, path: &Path) -> Result<usize, SnapshotError> {
	let file = File::create(path)?;
	save_unsnap(tree, BufWriter::with_capacity(256 * 1024, file))
}

/// Deserializes an [`ArenaTree`] from a `.unsnap` stream, verifying magic, bounds, and XXH64 checksum.
///
/// # Errors
/// Returns [`SnapshotError`] if the stream is not a valid v1 `.unsnap` snapshot or fails checksum verification.
pub fn load_unsnap<R: Read>(mut reader: R) -> Result<ArenaTree, SnapshotError> {
	let mut header = [0_u8; HEADER_LEN];
	reader.read_exact(&mut header).map_err(|err| {
		if err.kind() == std::io::ErrorKind::UnexpectedEof {
			SnapshotError::InvalidMagic
		} else {
			SnapshotError::Io(err)
		}
	})?;

	if &header[0..8] != UNSNAP_MAGIC {
		return Err(SnapshotError::InvalidMagic);
	}
	let version = u16::from_le_bytes([header[8], header[9]]);
	if version != UNSNAP_VERSION {
		return Err(SnapshotError::UnsupportedVersion(version));
	}
	let flags = u16::from_le_bytes([header[10], header[11]]);
	let scanned_at_unix_secs = i64::from_le_bytes([
		header[12], header[13], header[14], header[15], header[16], header[17], header[18], header[19],
	]);
	let node_count = u32::from_le_bytes([header[20], header[21], header[22], header[23]]) as usize;
	let symbol_count = u32::from_le_bytes([header[24], header[25], header[26], header[27]]) as usize;
	let uncompressed_len = u32::from_le_bytes([header[28], header[29], header[30], header[31]]) as usize;
	let expected_checksum = u64::from_le_bytes([
		header[32], header[33], header[34], header[35], header[36], header[37], header[38], header[39],
	]);

	if node_count > MAX_SNAPSHOT_NODES || symbol_count > MAX_SNAPSHOT_NODES {
		return Err(SnapshotError::LimitExceeded("node or symbol count exceeds safety cap"));
	}
	if uncompressed_len > MAX_UNCOMPRESSED_LEN {
		return Err(SnapshotError::LimitExceeded("uncompressed payload exceeds 1.5 GiB cap"));
	}

	let mut payload_in = Vec::new();
	reader.read_to_end(&mut payload_in)?;

	let raw = if (flags & FLAG_LZ4_COMPRESSED) != 0 {
		lz4_flex::decompress(&payload_in, uncompressed_len).map_err(|_| SnapshotError::CorruptPayload("LZ4 decompression failed"))?
	} else {
		payload_in
	};

	if raw.len() != uncompressed_len {
		return Err(SnapshotError::CorruptPayload("uncompressed payload size mismatch"));
	}
	let actual_checksum = xxh64(&raw, 0x554E_5354_534E_4150);
	if actual_checksum != expected_checksum {
		return Err(SnapshotError::ChecksumMismatch {
			expected: expected_checksum,
			actual: actual_checksum,
		});
	}

	let mut tree = decode_unsnap_payload(&raw, scanned_at_unix_secs, node_count, symbol_count)?;
	tree.guard_player_data();
	tree.measured_sizes = flags & FLAG_MEASURED_SIZES != 0;
	Ok(tree)
}

fn decode_unsnap_payload(
	raw: &[u8],
	scanned_at_unix_secs: i64,
	node_count: usize,
	symbol_count: usize,
) -> Result<ArenaTree, SnapshotError> {
	let mut cursor = raw;
	let root_path_len = usize::try_from(read_varint_u64(&mut cursor)?).map_err(|_| SnapshotError::CorruptPayload("root_path len"))?;
	let root_path_bytes = take_bytes(&mut cursor, root_path_len)?;
	let root_path = std::str::from_utf8(root_path_bytes)
		.map_err(|_| SnapshotError::CorruptPayload("invalid UTF-8 in root_path"))?
		.to_owned();
	let volume_total_bytes = read_varint_u64(&mut cursor)?;
	let volume_free_bytes = read_varint_u64(&mut cursor)?;

	let segments = decode_segment_pool(&mut cursor, symbol_count)?;

	// Section 2a: Topology
	let cap = node_count.min(131_072);
	let mut parent = Vec::with_capacity(cap);
	let mut has_child = vec![false; node_count];
	for idx in 0..node_count {
		let delta = usize::try_from(read_varint_u64(&mut cursor)?).map_err(|_| SnapshotError::CorruptPayload("parent delta"))?;
		if delta == 0 {
			parent.push(NodeId::NONE);
		} else {
			if delta > idx {
				return Err(SnapshotError::CorruptPayload("parent_delta points before index 0"));
			}
			let p_idx = idx - delta;
			has_child[p_idx] = true;
			let raw_pid = u32::try_from(p_idx).map_err(|_| SnapshotError::CorruptPayload("parent id overflow"))?;
			parent.push(NodeId(raw_pid));
		}
	}

	let mut first_child = vec![NodeId::NONE; node_count];
	let mut next_sibling = vec![NodeId::NONE; node_count];
	for idx in (0..node_count).rev() {
		let p = parent[idx];
		if p.is_some() {
			let p_idx = p.0 as usize;
			let raw_id = u32::try_from(idx).map_err(|_| SnapshotError::CorruptPayload("node id overflow"))?;
			next_sibling[idx] = first_child[p_idx];
			first_child[p_idx] = NodeId(raw_id);
		}
	}

	// Section 2b: SymbolId column
	let mut name = Vec::with_capacity(cap);
	for _ in 0..node_count {
		let sym_raw = u32::try_from(read_varint_u64(&mut cursor)?).map_err(|_| SnapshotError::CorruptPayload("symbol id"))?;
		if (sym_raw as usize) >= symbol_count {
			return Err(SnapshotError::CorruptPayload("SymbolId out of dictionary bounds"));
		}
		name.push(SymbolId(sym_raw));
	}

	// Section 3a: NodeFlags
	let flags_bytes = take_bytes(
		&mut cursor,
		node_count.checked_mul(2).ok_or(SnapshotError::CorruptPayload("flags overflow"))?,
	)?;
	let mut flags = Vec::with_capacity(cap);
	for &pair in flags_bytes.as_chunks::<2>().0 {
		flags.push(NodeFlags(u16::from_le_bytes(pair)));
	}

	// Section 3b & 3c: Category & Evidence
	let cat_bytes = take_bytes(&mut cursor, node_count)?;
	let mut category = Vec::with_capacity(cap);
	for &b in cat_bytes {
		category.push(ReclaimCategory::from_u8(b).ok_or(SnapshotError::CorruptPayload("invalid ReclaimCategory discriminant"))?);
	}

	let ev_bytes = take_bytes(&mut cursor, node_count)?;
	let mut evidence = Vec::with_capacity(cap);
	for &b in ev_bytes {
		evidence
			.push(ClassificationEvidence::from_u8(b).ok_or(SnapshotError::CorruptPayload("invalid ClassificationEvidence discriminant"))?);
	}

	// Section 3d & 3e: Leaf sizes & mtimes
	let mut logical_bytes = vec![0_u64; node_count];
	let mut allocated_bytes = vec![0_u64; node_count];
	let mut mtime_unix_secs = vec![0_i64; node_count];
	for idx in 0..node_count {
		if !has_child[idx] {
			logical_bytes[idx] = read_varint_u64(&mut cursor)?;
			allocated_bytes[idx] = read_varint_u64(&mut cursor)?;
			let delta = zigzag_decode(read_varint_u64(&mut cursor)?);
			mtime_unix_secs[idx] = scanned_at_unix_secs.wrapping_add(delta);
		}
	}

	if !cursor.is_empty() {
		return Err(SnapshotError::CorruptPayload("trailing bytes in .unsnap payload"));
	}

	let mut tree = ArenaTree {
		root_path,
		scanned_at_unix_secs,
		volume_total_bytes,
		volume_free_bytes,
		measured_sizes: false,
		segments,
		parent,
		first_child,
		next_sibling,
		name,
		logical_bytes,
		allocated_bytes,
		mtime_unix_secs,
		stamp: vec![0; node_count],
		descendant_count: vec![0; node_count],
		flags,
		category,
		evidence,
	};
	tree.rollup_subtree_sizes();
	Ok(tree)
}

fn decode_segment_pool(cursor: &mut &[u8], symbol_count: usize) -> Result<SegmentPool, SnapshotError> {
	let mut seg_lengths = Vec::with_capacity(symbol_count.min(65_536));
	let mut total_blob = 0_usize;
	for _ in 0..symbol_count {
		let l = usize::try_from(read_varint_u64(cursor)?).map_err(|_| SnapshotError::CorruptPayload("segment length"))?;
		total_blob = total_blob
			.checked_add(l)
			.ok_or(SnapshotError::CorruptPayload("segment blob overflow"))?;
		seg_lengths.push(l);
	}
	let blob_bytes = take_bytes(cursor, total_blob)?;
	let blob_str = std::str::from_utf8(blob_bytes).map_err(|_| SnapshotError::CorruptPayload("invalid UTF-8 in segment pool"))?;

	let mut segments = SegmentPool::with_capacity(symbol_count.min(65_536), total_blob);
	let mut offset = 0_usize;
	for len in seg_lengths {
		let slice = blob_str
			.get(offset..offset + len)
			.ok_or(SnapshotError::CorruptPayload("segment UTF-8 boundary invalid"))?;
		segments.intern(slice);
		offset += len;
	}
	Ok(segments)
}

/// Loads an [`ArenaTree`] from a `.unsnap` file path using buffered I/O.
///
/// # Errors
/// Returns [`SnapshotError`] if opening, reading, or validating the snapshot fails.
pub fn load_unsnap_from_file(path: &Path) -> Result<ArenaTree, SnapshotError> {
	let file = File::open(path)?;
	load_unsnap(BufReader::with_capacity(256 * 1024, file))
}

fn write_varint_u64(buf: &mut Vec<u8>, mut val: u64) {
	while val >= 0x80 {
		buf.push(u8::try_from((val & 0x7F) | 0x80).expect("7-bit masked"));
		val >>= 7;
	}
	buf.push(u8::try_from(val).expect("7-bit value"));
}

fn read_varint_u64(cursor: &mut &[u8]) -> Result<u64, SnapshotError> {
	let mut result = 0_u64;
	let mut shift = 0_u32;
	loop {
		let Some((&byte, rest)) = cursor.split_first() else {
			return Err(SnapshotError::CorruptPayload("unexpected EOF reading varint"));
		};
		*cursor = rest;
		if shift == 63 && byte > 1 {
			return Err(SnapshotError::CorruptPayload("varint u64 overflow"));
		}
		result |= u64::from(byte & 0x7F) << shift;
		if (byte & 0x80) == 0 {
			return Ok(result);
		}
		shift += 7;
		if shift > 63 {
			return Err(SnapshotError::CorruptPayload("varint too long"));
		}
	}
}

fn take_bytes<'a>(cursor: &mut &'a [u8], len: usize) -> Result<&'a [u8], SnapshotError> {
	if cursor.len() < len {
		return Err(SnapshotError::CorruptPayload("unexpected EOF reading slice"));
	}
	let (head, tail) = cursor.split_at(len);
	*cursor = tail;
	Ok(head)
}

#[must_use]
const fn zigzag_encode(val: i64) -> u64 {
	((val << 1) ^ (val >> 63)).cast_unsigned()
}

#[must_use]
const fn zigzag_decode(val: u64) -> i64 {
	((val >> 1).cast_signed()) ^ (-((val & 1).cast_signed()))
}

/// Pure Safe Rust implementation of `XXH64` for fast, deterministic snapshot integrity verification.
#[must_use]
pub fn xxh64(input: &[u8], seed: u64) -> u64 {
	const P1: u64 = 0x9E37_79B1_85EB_CA87;
	const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
	const P3: u64 = 0x1656_67B1_9E37_79F9;
	const P4: u64 = 0x85EB_CA77_C2B2_AE63;
	const P5: u64 = 0x27D4_EB2F_1656_67C5;

	#[inline]
	const fn round(acc: u64, lane: u64) -> u64 {
		acc.wrapping_add(lane.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1)
	}

	#[inline]
	const fn merge_round(mut acc: u64, val: u64) -> u64 {
		acc ^= round(0, val);
		acc.wrapping_mul(P1).wrapping_add(P4)
	}

	let (blocks, mut rem) = input.as_chunks::<32>();
	let mut h = if blocks.is_empty() {
		seed.wrapping_add(P5)
	} else {
		let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
		let mut v2 = seed.wrapping_add(P2);
		let mut v3 = seed;
		let mut v4 = seed.wrapping_sub(P1);
		for block in blocks {
			let [
				a0,
				a1,
				a2,
				a3,
				a4,
				a5,
				a6,
				a7,
				b0,
				b1,
				b2,
				b3,
				b4,
				b5,
				b6,
				b7,
				c0,
				c1,
				c2,
				c3,
				c4,
				c5,
				c6,
				c7,
				d0,
				d1,
				d2,
				d3,
				d4,
				d5,
				d6,
				d7,
			] = *block;
			v1 = round(v1, u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]));
			v2 = round(v2, u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]));
			v3 = round(v3, u64::from_le_bytes([c0, c1, c2, c3, c4, c5, c6, c7]));
			v4 = round(v4, u64::from_le_bytes([d0, d1, d2, d3, d4, d5, d6, d7]));
		}
		let mut acc = v1
			.rotate_left(1)
			.wrapping_add(v2.rotate_left(7))
			.wrapping_add(v3.rotate_left(12))
			.wrapping_add(v4.rotate_left(18));
		acc = merge_round(acc, v1);
		acc = merge_round(acc, v2);
		acc = merge_round(acc, v3);
		merge_round(acc, v4)
	};

	h = h.wrapping_add(input.len() as u64);

	let (lanes8, tail8) = rem.as_chunks::<8>();
	for lane in lanes8 {
		let k1 = round(0, u64::from_le_bytes(*lane));
		h ^= k1;
		h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
	}
	rem = tail8;
	if let [b0, b1, b2, b3, rest @ ..] = rem {
		let k1 = u64::from(u32::from_le_bytes([*b0, *b1, *b2, *b3]));
		h ^= k1.wrapping_mul(P1);
		h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
		rem = rest;
	}
	for &byte in rem {
		h ^= u64::from(byte).wrapping_mul(P5);
		h = h.rotate_left(11).wrapping_mul(P1);
	}

	h ^= h >> 33;
	h = h.wrapping_mul(P2);
	h ^= h >> 29;
	h = h.wrapping_mul(P3);
	h ^= h >> 32;
	h
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ColdDataPolicy;

	#[test]
	fn xxh64_matches_reference_test_vectors() {
		// Official xxHash specification test vectors (seed 0 and seed 0x9E3779B1, plus sanity buffer with PRIME32_1 = 2654435761)
		assert_eq!(xxh64(b"", 0), 0xEF46_DB37_51D8_E999);
		assert_eq!(xxh64(b"", 0x9E37_79B1), 0xAC75_FDA2_929B_17EF);
		assert_eq!(xxh64(b"a", 0), 0xD24E_C4F1_A98C_6E5B);
		assert_eq!(xxh64(b"abc", 0), 0x44BC_2CF5_AD77_0999);
		assert_eq!(xxh64(b"Nobody inspects the spammish repetition", 0), 0xFBCE_A83C_8A37_8BF1);
	}

	#[test]
	fn unsnap_roundtrips_arena_tree_and_rejects_tampering() {
		let mut tree = ArenaTree::with_capacity(16);
		tree.root_path = "C:/workspace/projects".to_owned();
		tree.scanned_at_unix_secs = 1_797_820_000;
		tree.volume_total_bytes = 2_000_000_000_000;
		tree.volume_free_bytes = 350_000_000_000;

		let root = tree.add_node(NodeId::NONE, "projects", 0, 0, 1_797_800_000, NodeFlags::IS_DIR);
		let app = tree.add_node(root, "un-demo", 0, 0, 1_797_800_000, NodeFlags::IS_DIR);
		let _manifest = tree.add_node(app, "Cargo.toml", 820, 4096, 1_797_810_000, NodeFlags::default());
		let target = tree.add_node(app, "target", 0, 0, 1_797_810_000, NodeFlags::IS_DIR);
		let _artifact = tree.add_node(target, "un-demo.exe", 24_000_000, 24_002_560, 1_797_819_500, NodeFlags::default());
		let empty_dir = tree.add_node(app, "empty", 0, 0, 1_797_700_000, NodeFlags::IS_DIR);

		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(tree.scanned_at_unix_secs, ColdDataPolicy::default());

		let mut encoded = Vec::new();
		let written = save_unsnap(&tree, &mut encoded).expect("encode .unsnap");
		assert_eq!(written, encoded.len());

		let restored = load_unsnap(&encoded[..]).expect("decode .unsnap");
		assert_eq!(restored.len(), tree.len());
		assert_eq!(restored.root_path, tree.root_path);
		assert_eq!(restored.scanned_at_unix_secs, tree.scanned_at_unix_secs);
		assert_eq!(restored.volume_total_bytes, tree.volume_total_bytes);
		assert_eq!(restored.allocated_bytes, tree.allocated_bytes);
		assert_eq!(restored.logical_bytes, tree.logical_bytes);
		assert_eq!(restored.descendant_count, tree.descendant_count);
		assert_eq!(restored.category, tree.category);
		assert_eq!(restored.evidence, tree.evidence);
		assert_eq!(restored.mtime_unix_secs[empty_dir.0 as usize], 1_797_700_000);
		assert_eq!(restored.node_path(target), "C:/workspace/projects/un-demo/target");

		// Flip 1 bit in checksum -> must fail cleanly with ChecksumMismatch!
		let mut corrupted = encoded;
		corrupted[35] ^= 0x40;
		assert!(matches!(load_unsnap(&corrupted[..]), Err(SnapshotError::ChecksumMismatch { .. })));
	}
}

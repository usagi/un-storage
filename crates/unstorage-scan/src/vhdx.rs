//! Pure Safe Rust (`#![forbid(unsafe_code)]`) read-only Microsoft VHDX (`[MS-VHDX]`) virtual block reader
//! and GPT / MBR / raw `ext4` partition locator.
//!
//! Bypasses slow 9P (`\\wsl.localhost\`) completely by translating virtual disk offsets through the
//! VHDX Block Allocation Table (`BAT`) directly into host file offsets in $O(1)$, while computing exact
//! host physical payload allocation vs guest filesystem usage.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::VHDX_FILE_SIGNATURE;
use crate::vhdx_log::{LogInfo, Replayed};

const HEADER_1_OFFSET: u64 = 64 * 1024;
const HEADER_2_OFFSET: u64 = 128 * 1024;
const HEADER_SIZE: usize = 4 * 1024;
const REGION_TABLE_1_OFFSET: u64 = 192 * 1024;
const REGION_TABLE_2_OFFSET: u64 = 256 * 1024;
const REGION_TABLE_SIZE: usize = 64 * 1024;
const METADATA_READ_CAP: usize = 1024 * 1024;
const MAX_BAT_BYTES: usize = 64 * 1024 * 1024;

/// `{2DC27766-F623-4200-9D64-115E9BFD4A08}` in mixed-endian MS-VHDX GUID layout.
const GUID_BAT_REGION: [u8; 16] = [
	0x66, 0x77, 0xC2, 0x2D, 0x23, 0xF6, 0x00, 0x42, 0x9D, 0x64, 0x11, 0x5E, 0x9B, 0xFD, 0x4A, 0x08,
];

/// `{8B7CA206-4790-4B9A-B8FE-575F050F886E}` in mixed-endian MS-VHDX GUID layout.
const GUID_METADATA_REGION: [u8; 16] = [
	0x06, 0xA2, 0x7C, 0x8B, 0x90, 0x47, 0x9A, 0x4B, 0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88, 0x6E,
];

/// `{CAA16737-FA36-4D43-B3B6-33F0AA44E76B}` — File Parameters metadata item.
const GUID_FILE_PARAMETERS: [u8; 16] = [
	0x37, 0x67, 0xA1, 0xCA, 0x36, 0xFA, 0x43, 0x4D, 0xB3, 0xB6, 0x33, 0xF0, 0xAA, 0x44, 0xE7, 0x6B,
];

/// `{2FA54224-CD1B-4876-B211-5DBED83BF4B8}` — Virtual Disk Size metadata item.
const GUID_VIRTUAL_DISK_SIZE: [u8; 16] = [
	0x24, 0x42, 0xA5, 0x2F, 0x1B, 0xCD, 0x76, 0x48, 0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4, 0xB8,
];

/// `{8141BF1D-A96F-4709-BA47-F233A8FAAB5F}` — Logical Sector Size metadata item.
const GUID_LOGICAL_SECTOR_SIZE: [u8; 16] = [
	0x1D, 0xBF, 0x41, 0x81, 0x6F, 0xA9, 0x09, 0x47, 0xBA, 0x47, 0xF2, 0x33, 0xA8, 0xFA, 0xAB, 0x5F,
];

const PAYLOAD_BLOCK_FULLY_PRESENT: u64 = 6;
const PAYLOAD_BLOCK_PARTIALLY_PRESENT: u64 = 7;
const FILE_OFFSET_MASK: u64 = 0xFFFF_FFFF_FFF0_0000;

/// Errors raised while opening or reading a `.vhdx` image.
#[derive(Debug)]
pub enum VhdxError {
	Io(std::io::Error),
	LockedByRunningVm(std::io::Error),
	InvalidFormat(&'static str),
	UnsupportedDifferencingDisk,
}

impl fmt::Display for VhdxError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Io(err) => write!(f, "VHDX I/O error: {err}"),
			Self::LockedByRunningVm(err) => write!(f, "VHDX file is exclusively locked by a running VM/WSL2 instance: {err}"),
			Self::InvalidFormat(msg) => write!(f, "invalid VHDX structure: {msg}"),
			Self::UnsupportedDifferencingDisk => write!(f, "differencing VHDX disks with parent chains are not supported"),
		}
	}
}

impl std::error::Error for VhdxError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Io(err) | Self::LockedByRunningVm(err) => Some(err),
			_ => None,
		}
	}
}

impl From<std::io::Error> for VhdxError {
	fn from(err: std::io::Error) -> Self {
		// Windows ERROR_SHARING_VIOLATION (32) or ERROR_LOCK_VIOLATION (33)
		if matches!(err.raw_os_error(), Some(32 | 33)) {
			Self::LockedByRunningVm(err)
		} else {
			Self::Io(err)
		}
	}
}

/// Geometry and host-vs-BAT allocation metrics parsed from a `.vhdx` header and BAT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VhdxGeometry {
	pub host_file_bytes: u64,
	pub virtual_disk_bytes: u64,
	pub block_size: u32,
	pub logical_sector_size: u32,
	pub chunk_ratio: u64,
	pub present_payload_blocks: u64,
	pub bat_allocated_payload_bytes: u64,
	pub active_header_sequence: u64,
	pub has_active_log_journal: bool,
}

/// Virtual block device backed by a read-only VHDX stream and in-memory BAT table.
pub struct VhdxImage<R> {
	reader: Replayed<R>,
	pub geometry: VhdxGeometry,
	bat: Vec<u64>,
}

impl VhdxImage<File> {
	/// Opens a `.vhdx` file from disk in read-only mode.
	///
	/// # Errors
	/// Returns [`VhdxError::LockedByRunningVm`] if WSL2/Hyper-V holds an exclusive lock,
	/// or [`VhdxError::InvalidFormat`] if headers/regions/BAT are malformed.
	pub fn open_path(path: &Path) -> Result<Self, VhdxError> {
		let file = File::open(path)?;
		let host_file_bytes = file.metadata()?.len();
		Self::open_stream(file, host_file_bytes)
	}
}

impl<R: Read + Seek> VhdxImage<R> {
	/// Parses VHDX headers, region table, metadata parameters, and BAT from any `Read + Seek` source.
	///
	/// # Errors
	/// Returns [`VhdxError`] if signatures, CRC-32C checksums, or geometry invariants fail.
	pub fn open_stream(mut reader: R, host_file_bytes: u64) -> Result<Self, VhdxError> {
		let mut sig = [0_u8; 8];
		read_exact_at(&mut reader, 0, &mut sig)?;
		if &sig != VHDX_FILE_SIGNATURE {
			return Err(VhdxError::InvalidFormat("missing `vhdxfile` file type signature"));
		}

		let (active_header_sequence, log) = select_active_header(&mut reader)?;
		let has_active_log_journal = log.is_some();
		let mut reader = Replayed::new(reader, log)?;
		let (bat_offset, bat_len, meta_offset, meta_len) = parse_region_table(&mut reader)?;
		let (block_size, has_parent, virtual_disk_bytes, logical_sector_size) = parse_metadata_region(&mut reader, meta_offset, meta_len)?;

		if has_parent {
			return Err(VhdxError::UnsupportedDifferencingDisk);
		}
		if !block_size.is_power_of_two() || !(1024 * 1024..=256 * 1024 * 1024).contains(&block_size) {
			return Err(VhdxError::InvalidFormat(
				"VHDX BlockSize out of valid [1 MiB, 256 MiB] power-of-two range",
			));
		}
		if !matches!(logical_sector_size, 512 | 4096) {
			return Err(VhdxError::InvalidFormat(
				"unsupported VHDX LogicalSectorSize (expected 512 or 4096)",
			));
		}
		if virtual_disk_bytes == 0 {
			return Err(VhdxError::InvalidFormat("VirtualDiskSize is zero"));
		}

		let block_size_u64 = u64::from(block_size);
		let chunk_bytes = (1_u64 << 23).saturating_mul(u64::from(logical_sector_size));
		let chunk_ratio = chunk_bytes / block_size_u64;
		if chunk_ratio == 0 {
			return Err(VhdxError::InvalidFormat("invalid VHDX ChunkRatio"));
		}

		let payload_blocks = virtual_disk_bytes.div_ceil(block_size_u64);
		let sector_bitmap_blocks = payload_blocks.saturating_sub(1) / chunk_ratio;
		let needed_bat_entries = usize::try_from(payload_blocks.saturating_add(sector_bitmap_blocks))
			.map_err(|_| VhdxError::InvalidFormat("BAT entry count overflow"))?;
		let needed_bat_bytes = needed_bat_entries
			.checked_mul(8)
			.ok_or(VhdxError::InvalidFormat("BAT byte size overflow"))?;

		let read_bat_bytes = (bat_len as usize).min(needed_bat_bytes.max(8));
		if read_bat_bytes > MAX_BAT_BYTES || (bat_len as usize) < needed_bat_bytes {
			return Err(VhdxError::InvalidFormat("BAT region size invalid or exceeds safety cap"));
		}

		let mut bat_raw = vec![0_u8; needed_bat_bytes];
		read_exact_at(&mut reader, bat_offset, &mut bat_raw)?;
		let mut bat = Vec::with_capacity(needed_bat_entries);
		for &entry_bytes in bat_raw.as_chunks::<8>().0 {
			bat.push(u64::from_le_bytes(entry_bytes));
		}

		let mut present_payload_blocks = 0_u64;
		for b in 0..payload_blocks {
			let bat_idx = usize::try_from(b + (b / chunk_ratio)).map_err(|_| VhdxError::InvalidFormat("BAT index overflow"))?;
			if let Some(&entry) = bat.get(bat_idx) {
				let state = entry & 0x7;
				if state == PAYLOAD_BLOCK_PARTIALLY_PRESENT {
					return Err(VhdxError::UnsupportedDifferencingDisk);
				}
				if state == PAYLOAD_BLOCK_FULLY_PRESENT {
					present_payload_blocks += 1;
				}
			}
		}

		let geometry = VhdxGeometry {
			host_file_bytes,
			virtual_disk_bytes,
			block_size,
			logical_sector_size,
			chunk_ratio,
			present_payload_blocks,
			bat_allocated_payload_bytes: present_payload_blocks.saturating_mul(block_size_u64),
			active_header_sequence,
			has_active_log_journal,
		};

		Ok(Self { reader, geometry, bat })
	}

	/// Reads exact virtual disk bytes at `virtual_offset` into `buf`, transparently zero-filling
	/// unallocated/zero BAT blocks and splitting reads across `BlockSize` boundaries.
	///
	/// # Errors
	/// Returns [`VhdxError`] if `virtual_offset + buf.len()` exceeds `virtual_disk_bytes` or host I/O fails.
	pub fn read_virtual_exact(&mut self, mut virtual_offset: u64, mut buf: &mut [u8]) -> Result<(), VhdxError> {
		let end = virtual_offset
			.checked_add(buf.len() as u64)
			.ok_or(VhdxError::InvalidFormat("virtual read offset overflow"))?;
		if end > self.geometry.virtual_disk_bytes {
			return Err(VhdxError::InvalidFormat("virtual read past end of VirtualDiskSize"));
		}

		let block_size = u64::from(self.geometry.block_size);
		let chunk_ratio = self.geometry.chunk_ratio;

		while !buf.is_empty() {
			let payload_block = virtual_offset / block_size;
			let in_block_offset = virtual_offset % block_size;
			let avail_in_block = usize::try_from((block_size - in_block_offset).min(buf.len() as u64))
				.map_err(|_| VhdxError::InvalidFormat("chunk length overflow"))?;

			let bat_idx = usize::try_from(payload_block + (payload_block / chunk_ratio))
				.map_err(|_| VhdxError::InvalidFormat("BAT index overflow"))?;
			let entry = self
				.bat
				.get(bat_idx)
				.copied()
				.ok_or(VhdxError::InvalidFormat("BAT lookup out of range"))?;

			let (target, rest) = buf.split_at_mut(avail_in_block);
			if (entry & 0x7) == PAYLOAD_BLOCK_FULLY_PRESENT {
				let host_block_base = entry & FILE_OFFSET_MASK;
				if host_block_base == 0 {
					return Err(VhdxError::InvalidFormat("BAT FULLY_PRESENT entry points to offset 0"));
				}
				let host_pos = host_block_base
					.checked_add(in_block_offset)
					.ok_or(VhdxError::InvalidFormat("host offset overflow"))?;
				read_exact_at(&mut self.reader, host_pos, target)?;
			} else {
				target.fill(0);
			}

			virtual_offset += avail_in_block as u64;
			buf = rest;
		}
		Ok(())
	}

	/// Counts how many bytes within virtual address range `[virtual_start, virtual_end)` reside inside
	/// `PAYLOAD_BLOCK_FULLY_PRESENT` VHDX BAT blocks on the host filesystem.
	#[must_use]
	pub fn present_allocated_bytes_in_range(&self, virtual_start: u64, virtual_end: u64) -> u64 {
		let clamped_end = virtual_end.min(self.geometry.virtual_disk_bytes);
		if virtual_start >= clamped_end {
			return 0;
		}
		let block_size = u64::from(self.geometry.block_size);
		let chunk_ratio = self.geometry.chunk_ratio;
		let first_block = virtual_start / block_size;
		let last_block = (clamped_end - 1) / block_size;

		let mut present_bytes = 0_u64;
		for b in first_block..=last_block {
			let Ok(bat_idx) = usize::try_from(b + (b / chunk_ratio)) else {
				break;
			};
			if self
				.bat
				.get(bat_idx)
				.is_some_and(|&entry| (entry & 0x7) == PAYLOAD_BLOCK_FULLY_PRESENT)
			{
				let b_start = (b * block_size).max(virtual_start);
				let b_end = ((b + 1) * block_size).min(clamped_end);
				present_bytes = present_bytes.saturating_add(b_end.saturating_sub(b_start));
			}
		}
		present_bytes
	}

	/// Locates the byte offset (and byte length) of the primary `ext4` filesystem inside this virtual disk,
	/// supporting raw unpartitioned WSL2 disks, GPT partition tables, and MBR partition tables.
	///
	/// # Errors
	/// Returns [`VhdxError::InvalidFormat`] if no `ext4` superblock (`0xEF53`) is found.
	pub fn locate_ext4_partition(&mut self) -> Result<(u64, u64), VhdxError> {
		let disk_len = self.geometry.virtual_disk_bytes;
		// 1. Direct raw block device (standard WSL2 ext4.vhdx layout)
		if self.has_ext4_superblock_at(0) {
			return Ok((0, disk_len));
		}

		// 2. GPT partition table (LBA 1 at either logical_sector_size, 512, or 4096)
		let mut best_ext4: Option<(u64, u64)> = None;
		for &sector_size in &[u64::from(self.geometry.logical_sector_size), 512_u64, 4096_u64] {
			if let Some(found) = self.find_ext4_in_gpt(sector_size)
				&& best_ext4.is_none_or(|(_, prev_len)| found.1 > prev_len)
			{
				best_ext4 = Some(found);
			}
		}
		if let Some(part) = best_ext4 {
			return Ok(part);
		}

		// 3. Classic MBR partition table at offset 0
		if let Some(part) = self.find_ext4_in_mbr() {
			return Ok(part);
		}

		Err(VhdxError::InvalidFormat("no ext4 filesystem superblock (0xEF53) found in VHDX"))
	}

	fn has_ext4_superblock_at(&mut self, partition_offset: u64) -> bool {
		let Some(magic_offset) = partition_offset.checked_add(1024 + 0x38) else {
			return false;
		};
		if magic_offset + 2 > self.geometry.virtual_disk_bytes {
			return false;
		}
		let mut magic = [0_u8; 2];
		self.read_virtual_exact(magic_offset, &mut magic).is_ok() && u16::from_le_bytes(magic) == 0xEF53
	}

	fn find_ext4_in_gpt(&mut self, sector_size: u64) -> Option<(u64, u64)> {
		if sector_size.saturating_mul(2) > self.geometry.virtual_disk_bytes {
			return None;
		}
		let mut gpt_hdr = [0_u8; 92];
		self.read_virtual_exact(sector_size, &mut gpt_hdr).ok()?;
		if &gpt_hdr[0..8] != b"EFI PART" {
			return None;
		}
		let part_entry_lba = read_u64_le(&gpt_hdr, 72);
		let num_entries = read_u32_le(&gpt_hdr, 80).min(128) as usize;
		let entry_size = read_u32_le(&gpt_hdr, 84) as usize;
		if !(128..=4096).contains(&entry_size) || num_entries == 0 {
			return None;
		}

		let table_offset = part_entry_lba.checked_mul(sector_size)?;
		let table_bytes = num_entries.checked_mul(entry_size)?;
		if table_offset.checked_add(table_bytes as u64)? > self.geometry.virtual_disk_bytes {
			return None;
		}

		let mut buf = vec![0_u8; table_bytes];
		self.read_virtual_exact(table_offset, &mut buf).ok()?;

		let mut best: Option<(u64, u64)> = None;
		for i in 0..num_entries {
			let entry = &buf[i * entry_size..(i + 1) * entry_size];
			if entry[0..16].iter().all(|&b| b == 0) {
				continue;
			}
			let first_lba = read_u64_le(entry, 32);
			let last_lba = read_u64_le(entry, 40);
			if last_lba < first_lba {
				continue;
			}
			let start = first_lba.checked_mul(sector_size)?;
			let len = (last_lba - first_lba + 1).saturating_mul(sector_size);
			if self.has_ext4_superblock_at(start) && best.is_none_or(|(_, prev_len)| len > prev_len) {
				best = Some((start, len));
			}
		}
		best
	}

	fn find_ext4_in_mbr(&mut self) -> Option<(u64, u64)> {
		if self.geometry.virtual_disk_bytes < 512 {
			return None;
		}
		let mut mbr = [0_u8; 512];
		self.read_virtual_exact(0, &mut mbr).ok()?;
		if mbr[510] != 0x55 || mbr[511] != 0xAA {
			return None;
		}
		let mut best: Option<(u64, u64)> = None;
		for i in 0..4 {
			let base = 446 + i * 16;
			let part_type = mbr[base + 4];
			if part_type == 0 || part_type == 0xEE {
				continue;
			}
			let start_lba = u64::from(read_u32_le(&mbr, base + 8));
			let sectors = u64::from(read_u32_le(&mbr, base + 12));
			if sectors == 0 {
				continue;
			}
			let start = start_lba * 512;
			let len = sectors * 512;
			if self.has_ext4_superblock_at(start) && best.is_none_or(|(_, prev_len)| len > prev_len) {
				best = Some((start, len));
			}
		}
		best
	}
}

fn select_active_header<R: Read + Seek>(reader: &mut R) -> Result<(u64, Option<LogInfo>), VhdxError> {
	let h1 = try_parse_header(reader, HEADER_1_OFFSET);
	let h2 = try_parse_header(reader, HEADER_2_OFFSET);
	match (h1, h2) {
		(Some(a), Some(b)) => Ok(if b.0 > a.0 { b } else { a }),
		(Some(a), None) => Ok(a),
		(None, Some(b)) => Ok(b),
		(None, None) => Err(VhdxError::InvalidFormat("neither VHDX Header 1 nor Header 2 is valid")),
	}
}

/// Returns the header sequence number and, when metadata updates are still pending, where the log is.
fn try_parse_header<R: Read + Seek>(reader: &mut R, offset: u64) -> Option<(u64, Option<LogInfo>)> {
	let mut buf = [0_u8; HEADER_SIZE];
	read_exact_at(reader, offset, &mut buf).ok()?;
	if &buf[0..4] != b"head" {
		return None;
	}
	let expected_crc = read_u32_le(&buf, 4);
	buf[4..8].fill(0);
	if crc32c(&buf) != expected_crc {
		return None;
	}
	let seq = read_u64_le(&buf, 8);
	let mut guid = [0_u8; 16];
	guid.copy_from_slice(&buf[48..64]);
	let log = (guid != [0; 16]).then(|| LogInfo {
		guid,
		length: read_u32_le(&buf, 68),
		offset: read_u64_le(&buf, 72),
	});
	Some((seq, log))
}

fn parse_region_table<R: Read + Seek>(reader: &mut R) -> Result<(u64, u32, u64, u32), VhdxError> {
	try_parse_region_at(reader, REGION_TABLE_1_OFFSET).or_else(|_| try_parse_region_at(reader, REGION_TABLE_2_OFFSET))
}

fn try_parse_region_at<R: Read + Seek>(reader: &mut R, offset: u64) -> Result<(u64, u32, u64, u32), VhdxError> {
	let mut buf = vec![0_u8; REGION_TABLE_SIZE];
	read_exact_at(reader, offset, &mut buf)?;
	if &buf[0..4] != b"regi" {
		return Err(VhdxError::InvalidFormat("missing `regi` region table signature"));
	}
	let expected_crc = read_u32_le(&buf, 4);
	buf[4..8].fill(0);
	if crc32c(&buf) != expected_crc {
		return Err(VhdxError::InvalidFormat("VHDX region table CRC-32C mismatch"));
	}

	let count = read_u32_le(&buf, 8) as usize;
	if count > 2047 || 16 + count * 32 > buf.len() {
		return Err(VhdxError::InvalidFormat("VHDX region table entry count out of range"));
	}

	let mut bat: Option<(u64, u32)> = None;
	let mut meta: Option<(u64, u32)> = None;
	for i in 0..count {
		let base = 16 + i * 32;
		let guid = &buf[base..base + 16];
		let file_offset = read_u64_le(&buf, base + 16);
		let length = read_u32_le(&buf, base + 24);
		let required = read_u32_le(&buf, base + 28);

		if guid == GUID_BAT_REGION {
			bat = Some((file_offset, length));
		} else if guid == GUID_METADATA_REGION {
			meta = Some((file_offset, length));
		} else if (required & 1) != 0 {
			return Err(VhdxError::InvalidFormat("unknown required VHDX region present"));
		}
	}

	let (bat_off, bat_len) = bat.ok_or(VhdxError::InvalidFormat("missing BAT region in VHDX"))?;
	let (meta_off, meta_len) = meta.ok_or(VhdxError::InvalidFormat("missing Metadata region in VHDX"))?;
	Ok((bat_off, bat_len, meta_off, meta_len))
}

fn parse_metadata_region<R: Read + Seek>(reader: &mut R, meta_offset: u64, meta_len: u32) -> Result<(u32, bool, u64, u32), VhdxError> {
	let read_len = (meta_len as usize).min(METADATA_READ_CAP);
	if read_len < 32 {
		return Err(VhdxError::InvalidFormat("Metadata region shorter than 32 bytes"));
	}
	let mut buf = vec![0_u8; read_len];
	read_exact_at(reader, meta_offset, &mut buf)?;
	if &buf[0..8] != b"metadata" {
		return Err(VhdxError::InvalidFormat("missing `metadata` signature"));
	}
	let count = usize::from(read_u16_le(&buf, 10));
	if count > 2047 || 32 + count * 32 > buf.len() {
		return Err(VhdxError::InvalidFormat("Metadata table entry count exceeds buffer"));
	}

	let mut file_params: Option<(u32, bool)> = None;
	let mut virtual_size: Option<u64> = None;
	let mut logical_sector = 512_u32;

	for i in 0..count {
		let base = 32 + i * 32;
		let guid = &buf[base..base + 16];
		let item_off = read_u32_le(&buf, base + 16) as usize;
		let item_len = read_u32_le(&buf, base + 20) as usize;
		let Some(item_end) = item_off.checked_add(item_len) else {
			continue;
		};
		if item_end > buf.len() {
			continue;
		}
		let payload = &buf[item_off..item_end];

		if guid == GUID_FILE_PARAMETERS && payload.len() >= 8 {
			let block_size = read_u32_le(payload, 0);
			let flags = read_u32_le(payload, 4);
			let has_parent = (flags & 0x2) != 0;
			file_params = Some((block_size, has_parent));
		} else if guid == GUID_VIRTUAL_DISK_SIZE && payload.len() >= 8 {
			virtual_size = Some(read_u64_le(payload, 0));
		} else if guid == GUID_LOGICAL_SECTOR_SIZE && payload.len() >= 4 {
			logical_sector = read_u32_le(payload, 0);
		}
	}

	let (block_size, has_parent) = file_params.ok_or(VhdxError::InvalidFormat("missing File Parameters in VHDX Metadata"))?;
	let vdisk_bytes = virtual_size.ok_or(VhdxError::InvalidFormat("missing Virtual Disk Size in VHDX Metadata"))?;
	Ok((block_size, has_parent, vdisk_bytes, logical_sector))
}

pub(crate) fn read_exact_at<R: Read + Seek>(reader: &mut R, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
	reader.seek(SeekFrom::Start(offset))?;
	reader.read_exact(buf)
}

#[inline]
pub(crate) fn read_u16_le(buf: &[u8], off: usize) -> u16 {
	u16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline]
pub(crate) fn read_u32_le(buf: &[u8], off: usize) -> u32 {
	u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
pub(crate) fn read_u64_le(buf: &[u8], off: usize) -> u64 {
	u64::from_le_bytes([
		buf[off],
		buf[off + 1],
		buf[off + 2],
		buf[off + 3],
		buf[off + 4],
		buf[off + 5],
		buf[off + 6],
		buf[off + 7],
	])
}

/// Pure Safe Rust `CRC-32C` (Castagnoli, reflected polynomial `0x82F6_3B78`) mandated by `[MS-VHDX]`.
#[must_use]
pub fn crc32c(data: &[u8]) -> u32 {
	const TABLE: [u32; 256] = build_crc32c_table();
	let mut crc = 0xFFFF_FFFF_u32;
	for &b in data {
		let idx = usize::from(crc.to_le_bytes()[0] ^ b);
		crc = (crc >> 8) ^ TABLE[idx];
	}
	!crc
}

const fn build_crc32c_table() -> [u32; 256] {
	let mut table = [0_u32; 256];
	let mut i = 0_usize;
	while i < 256 {
		let mut c = u32::from_ne_bytes([i.to_ne_bytes()[0], 0, 0, 0]).to_le();
		let mut bit = 0;
		while bit < 8 {
			if (c & 1) != 0 {
				c = (c >> 1) ^ 0x82F6_3B78;
			} else {
				c >>= 1;
			}
			bit += 1;
		}
		table[i] = c;
		i += 1;
	}
	table
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn crc32c_matches_iscsi_castagnoli_check_value() {
		assert_eq!(crc32c(b"123456789"), 0xE306_9283);
	}
}

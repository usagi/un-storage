//! Pure Safe Rust (`#![forbid(unsafe_code)]`) read-only Linux `ext4` metadata and directory parser.
//!
//! Traverses an `ext4` filesystem inside a [`VhdxImage`] (or any raw partition stream) without mounting
//! or invoking 9P:
//! - Parses 32-bit and 64-bit Superblocks (`0xEF53`), Group Descriptor Tables, and 128/256+ byte Inodes.
//! - Reads only directory blocks (Extent Trees `0xF30A`, Inline Data `EXT4_INLINE_DATA_FL` + `system.data` xattr,
//!   and legacy direct/single-indirect blocks), never touching file payload blocks.
//! - Uses an 8 MiB direct-mapped 64 KiB virtual chunk cache so sequential Inode Table reads hit RAM.
//! - Deduplicates hardlinks (`i_links_count > 1`) and prevents directory cycles.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::io::{Read, Seek};

use unstorage_core::{ArenaTree, ColdDataPolicy, NodeFlags, NodeId};

use crate::vhdx::{VhdxError, VhdxImage, read_u16_le, read_u32_le};

const EXT4_SUPER_MAGIC: u16 = 0xEF53;
const EXT4_EXTENT_MAGIC: u16 = 0xF30A;
const EXT4_XATTR_MAGIC: u32 = 0xEA02_0000;

const EXT4_FEATURE_INCOMPAT_RECOVER: u32 = 0x0004;
const EXT4_FEATURE_INCOMPAT_64BIT: u32 = 0x0080;
const EXT4_FEATURE_RO_COMPAT_HUGE_FILE: u32 = 0x0008;

const EXT4_HUGE_FILE_FL: u32 = 0x0004_0000;
const EXT4_EXTENTS_FL: u32 = 0x0008_0000;
const EXT4_INLINE_DATA_FL: u32 = 0x1000_0000;

const S_IFMT: u16 = 0xF000;
const S_IFDIR: u16 = 0x4000;
const S_IFREG: u16 = 0x8000;
const S_IFLNK: u16 = 0xA000;

const ROOT_INODE: u32 = 2;
const CACHE_CHUNK_SIZE: usize = 64 * 1024;
const CACHE_SLOTS: usize = 512; // Up to 32 MiB lazily-allocated RAM cache
const MAX_DIR_BYTES: usize = 64 * 1024 * 1024;

/// Errors raised while parsing a read-only `ext4` filesystem.
#[derive(Debug)]
pub enum Ext4Error {
	Vhdx(VhdxError),
	InvalidSuperblock(&'static str),
	CorruptMetadata(&'static str),
}

impl fmt::Display for Ext4Error {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Vhdx(err) => write!(f, "{err}"),
			Self::InvalidSuperblock(msg) => write!(f, "invalid ext4 superblock: {msg}"),
			Self::CorruptMetadata(msg) => write!(f, "corrupt ext4 metadata: {msg}"),
		}
	}
}

impl std::error::Error for Ext4Error {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Vhdx(err) => Some(err),
			_ => None,
		}
	}
}

impl From<VhdxError> for Ext4Error {
	fn from(value: VhdxError) -> Self {
		Self::Vhdx(value)
	}
}

/// Summary metrics extracted directly from the `ext4` Superblock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ext4SuperblockInfo {
	pub volume_label: String,
	pub block_size: u64,
	pub total_blocks: u64,
	pub free_blocks: u64,
	pub total_bytes: u64,
	pub used_bytes: u64,
	pub free_bytes: u64,
	pub total_inodes: u32,
	pub free_inodes: u32,
	pub inode_size: usize,
	pub needs_journal_recovery: bool,
}

#[derive(Clone)]
struct CacheLine {
	tag: u64,
	data: Vec<u8>,
}

struct CachedPartitionReader<'a, R> {
	vhdx: &'a mut VhdxImage<R>,
	partition_offset: u64,
	partition_len: u64,
	lines: Vec<CacheLine>,
}

impl<'a, R: Read + Seek> CachedPartitionReader<'a, R> {
	fn new(vhdx: &'a mut VhdxImage<R>, partition_offset: u64, partition_len: u64) -> Self {
		Self {
			vhdx,
			partition_offset,
			partition_len,
			lines: vec![
				CacheLine {
					tag: u64::MAX,
					data: Vec::new(),
				};
				CACHE_SLOTS
			],
		}
	}

	fn read_at(&mut self, mut rel_offset: u64, mut out: &mut [u8]) -> Result<(), Ext4Error> {
		let end = rel_offset
			.checked_add(out.len() as u64)
			.ok_or(Ext4Error::CorruptMetadata("partition read offset overflow"))?;
		if end > self.partition_len {
			return Err(Ext4Error::CorruptMetadata("read past end of ext4 partition"));
		}

		let chunk_u64 = CACHE_CHUNK_SIZE as u64;
		while !out.is_empty() {
			let chunk_idx = rel_offset / chunk_u64;
			let in_chunk = usize::try_from(rel_offset % chunk_u64).unwrap_or(0);
			let slot = usize::try_from(chunk_idx % (CACHE_SLOTS as u64)).unwrap_or(0);

			if self.lines[slot].tag != chunk_idx {
				let chunk_rel_start = chunk_idx * chunk_u64;
				let valid_len = usize::try_from((self.partition_len - chunk_rel_start).min(chunk_u64)).unwrap_or(0);
				if self.lines[slot].data.len() != CACHE_CHUNK_SIZE {
					self.lines[slot].data.resize(CACHE_CHUNK_SIZE, 0);
				}
				let abs_start = self
					.partition_offset
					.checked_add(chunk_rel_start)
					.ok_or(Ext4Error::CorruptMetadata("virtual offset overflow"))?;
				self.vhdx.read_virtual_exact(abs_start, &mut self.lines[slot].data[..valid_len])?;
				if valid_len < CACHE_CHUNK_SIZE {
					self.lines[slot].data[valid_len..].fill(0);
				}
				self.lines[slot].tag = chunk_idx;
			}

			let take = (CACHE_CHUNK_SIZE - in_chunk).min(out.len());
			let (head, tail) = out.split_at_mut(take);
			head.copy_from_slice(&self.lines[slot].data[in_chunk..in_chunk + take]);
			rel_offset += take as u64;
			out = tail;
		}
		Ok(())
	}
}

struct Ext4MetadataLayout {
	info: Ext4SuperblockInfo,
	inodes_per_group: u32,
	rev_level: u32,
	ro_compat: u32,
	inode_table_blocks: Vec<u64>,
}

#[derive(Debug, Default)]
struct ParsedInode {
	mode: u16,
	logical_bytes: u64,
	allocated_bytes: u64,
	mtime_unix_secs: i64,
	links_count: u16,
	flags: u32,
}

/// Reads only the `ext4` Superblock at `partition_offset` for `<1ms` slack calculation.
///
/// # Errors
/// Returns [`Ext4Error`] if the Superblock magic or block geometry is invalid.
pub fn read_ext4_superblock<R: Read + Seek>(
	vhdx: &mut VhdxImage<R>,
	partition_offset: u64,
	partition_len: u64,
) -> Result<Ext4SuperblockInfo, Ext4Error> {
	let mut reader = CachedPartitionReader::new(vhdx, partition_offset, partition_len);
	Ok(parse_superblock_and_gdt(&mut reader)?.info)
}

/// Walks the entire `ext4` directory & inode hierarchy starting at `/` (`inode 2`) and mounts all
/// entries under `mount_parent` inside `tree` in strict `parent < child` order.
///
/// Returns `(Ext4SuperblockInfo, hardlink_deduped_count)`.
///
/// # Errors
/// Returns [`Ext4Error`] if Superblock, Group Descriptors, or root inode cannot be read.
pub fn mount_ext4_into_arena<R: Read + Seek>(
	vhdx: &mut VhdxImage<R>,
	partition_offset: u64,
	partition_len: u64,
	tree: &mut ArenaTree,
	mount_parent: NodeId,
	mount_name: &str,
) -> Result<(Ext4SuperblockInfo, usize), Ext4Error> {
	let mut reader = CachedPartitionReader::new(vhdx, partition_offset, partition_len);
	let layout = parse_superblock_and_gdt(&mut reader)?;
	let mut dir_inode_raw = vec![0_u8; layout.info.inode_size];
	let mut child_inode_raw = vec![0_u8; layout.info.inode_size];
	let root_inode = read_inode(&mut reader, &layout, ROOT_INODE, &mut dir_inode_raw)?;

	let mounted_root_id = tree.add_node(
		mount_parent,
		mount_name,
		0,
		0,
		root_inode.mtime_unix_secs,
		NodeFlags::IS_DIR.union(NodeFlags::IS_VIRTUAL_FS_MOUNT),
	);

	let mut queue: VecDeque<(u32, NodeId)> = VecDeque::with_capacity(256);
	let mut visited_dirs: HashSet<u32> = HashSet::with_capacity(4096);
	let mut seen_hardlinks: HashSet<u32> = HashSet::new();
	visited_dirs.insert(ROOT_INODE);
	queue.push_back((ROOT_INODE, mounted_root_id));

	let mut hardlink_deduped_count = 0_usize;
	let mut dir_entries_buf = Vec::new();

	while let Some((dir_ino_num, parent_node_id)) = queue.pop_front() {
		let Ok(dir_inode) = read_inode(&mut reader, &layout, dir_ino_num, &mut dir_inode_raw) else {
			continue;
		};
		if (dir_inode.mode & S_IFMT) != S_IFDIR {
			continue;
		}

		dir_entries_buf.clear();
		if read_directory_entries(&mut reader, &layout, &dir_inode, &dir_inode_raw, &mut dir_entries_buf).is_err() {
			continue;
		}

		// Sort child entries by inode number before reading their inodes so HTree hash-ordered directories
		// access the Inode Table sequentially instead of thrashing 64 KiB cache chunks!
		dir_entries_buf.sort_unstable_by_key(|entry| entry.0);

		for (child_ino_num, _hint_ft, child_name) in &dir_entries_buf {
			let Ok(child_inode) = read_inode(&mut reader, &layout, *child_ino_num, &mut child_inode_raw) else {
				tree.add_node(parent_node_id, child_name, 0, 0, 0, NodeFlags::ACCESS_DENIED);
				continue;
			};

			match child_inode.mode & S_IFMT {
				S_IFDIR => {
					if !visited_dirs.insert(*child_ino_num) {
						continue;
					}
					let sub_dir_id = tree.add_node(parent_node_id, child_name, 0, 0, child_inode.mtime_unix_secs, NodeFlags::IS_DIR);
					queue.push_back((*child_ino_num, sub_dir_id));
				}
				S_IFLNK => {
					tree.add_node(
						parent_node_id,
						child_name,
						0,
						0,
						child_inode.mtime_unix_secs,
						NodeFlags::IS_SYMLINK_OR_JUNCTION,
					);
				}
				S_IFREG => {
					let mut alloc = child_inode.allocated_bytes;
					let mut flags = NodeFlags::default();
					if alloc < child_inode.logical_bytes {
						flags = flags.union(NodeFlags::IS_SPARSE);
					}
					if child_inode.links_count > 1 && !seen_hardlinks.insert(*child_ino_num) {
						alloc = 0;
						flags = flags.union(NodeFlags::IS_HARDLINK_DEDUPED);
						hardlink_deduped_count += 1;
					}
					tree.add_node(
						parent_node_id,
						child_name,
						child_inode.logical_bytes,
						alloc,
						child_inode.mtime_unix_secs,
						flags,
					);
				}
				_ => {
					// Device nodes, FIFOs, sockets occupy 0 data blocks
					tree.add_node(parent_node_id, child_name, 0, 0, child_inode.mtime_unix_secs, NodeFlags::default());
				}
			}
		}
	}

	Ok((layout.info, hardlink_deduped_count))
}

/// Convenience helper building a standalone [`ArenaTree`] rooted at `/` from an `ext4` partition inside a VHDX.
///
/// # Errors
/// Returns [`Ext4Error`] if parsing fails.
pub fn scan_ext4_standalone<R: Read + Seek>(
	vhdx: &mut VhdxImage<R>,
	partition_offset: u64,
	partition_len: u64,
	display_root: String,
	now_unix_secs: i64,
) -> Result<(ArenaTree, Ext4SuperblockInfo, usize), Ext4Error> {
	let mut tree = ArenaTree::with_capacity(4096);
	tree.scanned_at_unix_secs = now_unix_secs;
	let (sb, deduped) = mount_ext4_into_arena(vhdx, partition_offset, partition_len, &mut tree, NodeId::NONE, "/")?;
	tree.root_path = display_root;
	tree.volume_total_bytes = sb.total_bytes;
	tree.volume_free_bytes = sb.free_bytes;
	tree.rollup_subtree_sizes();
	tree.refine_semantic_categories(now_unix_secs, ColdDataPolicy::default());
	Ok((tree, sb, deduped))
}

fn parse_superblock_and_gdt<R: Read + Seek>(reader: &mut CachedPartitionReader<'_, R>) -> Result<Ext4MetadataLayout, Ext4Error> {
	let mut sb = [0_u8; 1024];
	reader.read_at(1024, &mut sb)?;
	if read_u16_le(&sb, 0x38) != EXT4_SUPER_MAGIC {
		return Err(Ext4Error::InvalidSuperblock("magic != 0xEF53"));
	}

	let total_inodes = read_u32_le(&sb, 0x00);
	let free_inodes = read_u32_le(&sb, 0x10);
	let first_data_block = read_u32_le(&sb, 0x14);
	let log_block_size = read_u32_le(&sb, 0x18);
	if log_block_size > 6 {
		return Err(Ext4Error::InvalidSuperblock("s_log_block_size > 6 (> 64 KiB blocks)"));
	}
	let block_size = 1024_u64 << log_block_size;

	let blocks_per_group = read_u32_le(&sb, 0x20);
	let inodes_per_group = read_u32_le(&sb, 0x28);
	if blocks_per_group == 0 || inodes_per_group == 0 || total_inodes < ROOT_INODE {
		return Err(Ext4Error::InvalidSuperblock("zero blocks_per_group or inodes_per_group"));
	}

	let rev_level = read_u32_le(&sb, 0x4C);
	let inode_size = if rev_level == 0 {
		128_usize
	} else {
		usize::from(read_u16_le(&sb, 0x58))
	};
	if inode_size < 128 || (inode_size as u64) > block_size {
		return Err(Ext4Error::InvalidSuperblock("invalid s_inode_size"));
	}

	let incompat = read_u32_le(&sb, 0x60);
	let ro_compat = read_u32_le(&sb, 0x64);
	let is_64bit = (incompat & EXT4_FEATURE_INCOMPAT_64BIT) != 0;

	let blocks_lo = u64::from(read_u32_le(&sb, 0x04));
	let blocks_hi = if is_64bit { u64::from(read_u32_le(&sb, 0x150)) } else { 0 };
	let total_blocks = (blocks_hi << 32) | blocks_lo;

	let free_lo = u64::from(read_u32_le(&sb, 0x0C));
	let free_hi = if is_64bit { u64::from(read_u32_le(&sb, 0x158)) } else { 0 };
	let free_blocks = ((free_hi << 32) | free_lo).min(total_blocks);

	let raw_desc_size = usize::from(read_u16_le(&sb, 0xFE));
	let desc_size = if is_64bit { raw_desc_size.max(64) } else { 32 };
	if desc_size > 1024 {
		return Err(Ext4Error::InvalidSuperblock("s_desc_size > 1024"));
	}

	let label_raw = &sb[0x78..0x88];
	let label_end = label_raw.iter().position(|&b| b == 0).unwrap_or(label_raw.len());
	let volume_label = String::from_utf8_lossy(&label_raw[..label_end]).into_owned();

	let group_count_u64 = total_blocks
		.saturating_sub(u64::from(first_data_block))
		.div_ceil(u64::from(blocks_per_group))
		.max(1);
	let group_count = usize::try_from(group_count_u64).map_err(|_| Ext4Error::InvalidSuperblock("group count overflow"))?;
	if group_count > 1_048_576 {
		return Err(Ext4Error::InvalidSuperblock("group count exceeds safety limit"));
	}

	let gdt_block = if block_size == 1024 { 2_u64 } else { 1_u64 };
	let gdt_offset = gdt_block * block_size;
	let gdt_bytes_len = group_count
		.checked_mul(desc_size)
		.ok_or(Ext4Error::InvalidSuperblock("GDT byte size overflow"))?;
	let mut gdt = vec![0_u8; gdt_bytes_len];
	reader.read_at(gdt_offset, &mut gdt)?;

	let (inode_table_blocks, physical_active_used_bytes) = extract_gdt_and_physical_usage(
		reader,
		&gdt,
		group_count,
		desc_size,
		is_64bit,
		first_data_block,
		blocks_per_group,
		total_blocks,
		block_size,
	);

	let total_bytes = total_blocks.saturating_mul(block_size);
	let free_bytes = free_blocks.saturating_mul(block_size);
	let sb_used_bytes = total_bytes.saturating_sub(free_bytes);
	let used_bytes = if physical_active_used_bytes > 0 {
		physical_active_used_bytes.min(sb_used_bytes)
	} else {
		sb_used_bytes
	};

	Ok(Ext4MetadataLayout {
		info: Ext4SuperblockInfo {
			volume_label,
			block_size,
			total_blocks,
			free_blocks,
			total_bytes,
			used_bytes,
			free_bytes,
			total_inodes,
			free_inodes,
			inode_size,
			needs_journal_recovery: (incompat & EXT4_FEATURE_INCOMPAT_RECOVER) != 0,
		},
		inodes_per_group,
		rev_level,
		ro_compat,
		inode_table_blocks,
	})
}

#[allow(clippy::too_many_arguments)]
fn extract_gdt_and_physical_usage<R: Read + Seek>(
	reader: &CachedPartitionReader<'_, R>,
	gdt: &[u8],
	group_count: usize,
	desc_size: usize,
	is_64bit: bool,
	first_data_block: u32,
	blocks_per_group: u32,
	total_blocks: u64,
	block_size: u64,
) -> (Vec<u64>, u64) {
	let mut inode_table_blocks = Vec::with_capacity(group_count);
	let mut physical_active_used_bytes = 0_u64;
	let data_blocks_total = total_blocks.saturating_sub(u64::from(first_data_block));

	for g in 0..group_count {
		let base = g * desc_size;
		let it_lo = u64::from(read_u32_le(gdt, base + 0x08));
		let it_hi = if is_64bit && desc_size >= 64 {
			u64::from(read_u32_le(gdt, base + 0x28))
		} else {
			0
		};
		inode_table_blocks.push((it_hi << 32) | it_lo);

		let free_bg_lo = u64::from(read_u16_le(gdt, base + 0x0C));
		let free_bg_hi = if is_64bit && desc_size >= 64 {
			u64::from(read_u16_le(gdt, base + 0x2C))
		} else {
			0
		};
		let group_free = (free_bg_hi << 16) | free_bg_lo;
		let group_start_blk = (g as u64).saturating_mul(u64::from(blocks_per_group));
		let group_span_blks = data_blocks_total.saturating_sub(group_start_blk).min(u64::from(blocks_per_group));
		let group_used_bytes = group_span_blks.saturating_sub(group_free).saturating_mul(block_size);

		// Intersect with VHDX BAT FULLY_PRESENT coverage so lazy_itable_init pre-reserved inode tables
		// inside unallocated 1 TiB virtual groups never inflate physical guest usage!
		let v_start = reader
			.partition_offset
			.saturating_add((u64::from(first_data_block) + group_start_blk).saturating_mul(block_size));
		let v_end = v_start.saturating_add(group_span_blks.saturating_mul(block_size));
		let vhdx_present = reader.vhdx.present_allocated_bytes_in_range(v_start, v_end);
		physical_active_used_bytes = physical_active_used_bytes.saturating_add(group_used_bytes.min(vhdx_present));
	}
	(inode_table_blocks, physical_active_used_bytes)
}

fn read_inode<R: Read + Seek>(
	reader: &mut CachedPartitionReader<'_, R>,
	layout: &Ext4MetadataLayout,
	inode_num: u32,
	raw: &mut [u8],
) -> Result<ParsedInode, Ext4Error> {
	if inode_num == 0 || inode_num > layout.info.total_inodes {
		return Err(Ext4Error::CorruptMetadata("inode number out of range"));
	}
	let idx0 = u64::from(inode_num - 1);
	let group =
		usize::try_from(idx0 / u64::from(layout.inodes_per_group)).map_err(|_| Ext4Error::CorruptMetadata("inode group overflow"))?;
	let index_in_group = idx0 % u64::from(layout.inodes_per_group);
	let table_block = *layout
		.inode_table_blocks
		.get(group)
		.ok_or(Ext4Error::CorruptMetadata("inode group out of GDT bounds"))?;

	let byte_offset = table_block
		.saturating_mul(layout.info.block_size)
		.saturating_add(index_in_group.saturating_mul(layout.info.inode_size as u64));

	reader.read_at(byte_offset, &mut raw[..layout.info.inode_size])?;

	let mode = read_u16_le(raw, 0x00);
	let size_lo = u64::from(read_u32_le(raw, 0x04));
	let size_hi = if (mode & S_IFMT) == S_IFREG && layout.rev_level >= 1 {
		u64::from(read_u32_le(raw, 0x6C))
	} else {
		0
	};
	let logical_bytes = (size_hi << 32) | size_lo;

	let mut mtime_unix_secs = i64::from(read_u32_le(raw, 0x10));
	if raw.len() >= 0x90 {
		let extra_isize = usize::from(read_u16_le(raw, 0x80));
		if 128 + extra_isize >= 0x90 {
			let mtime_extra = read_u32_le(raw, 0x8C);
			mtime_unix_secs += i64::from(mtime_extra & 0x3) << 32;
		}
	}

	let links_count = read_u16_le(raw, 0x1A);
	let flags = read_u32_le(raw, 0x20);
	let blocks_lo = u64::from(read_u32_le(raw, 0x1C));
	let blocks_hi = if (layout.ro_compat & EXT4_FEATURE_RO_COMPAT_HUGE_FILE) != 0 {
		u64::from(read_u16_le(raw, 0x74))
	} else {
		0
	};
	let blocks_raw = (blocks_hi << 32) | blocks_lo;
	let allocated_bytes = if (flags & EXT4_HUGE_FILE_FL) != 0 {
		blocks_raw.saturating_mul(layout.info.block_size)
	} else {
		blocks_raw.saturating_mul(512)
	};

	Ok(ParsedInode {
		mode,
		logical_bytes,
		allocated_bytes,
		mtime_unix_secs,
		links_count,
		flags,
	})
}

fn read_directory_entries<R: Read + Seek>(
	reader: &mut CachedPartitionReader<'_, R>,
	layout: &Ext4MetadataLayout,
	inode: &ParsedInode,
	inode_raw: &[u8],
	out: &mut Vec<(u32, u8, String)>,
) -> Result<(), Ext4Error> {
	if (inode.flags & EXT4_INLINE_DATA_FL) != 0 {
		parse_inline_dir_entries(inode_raw, out);
		return Ok(());
	}

	let block_size = usize::try_from(layout.info.block_size).map_err(|_| Ext4Error::CorruptMetadata("block_size overflow"))?;
	let mut block_buf = vec![0_u8; block_size];
	let mut bytes_scanned = 0_usize;

	if (inode.flags & EXT4_EXTENTS_FL) != 0 {
		let mut spans = Vec::new();
		collect_extent_spans(reader, layout.info.block_size, &inode_raw[0x28..0x64], 0, &mut spans)?;
		for (phys_block, count) in spans {
			for b in 0..u64::from(count) {
				if bytes_scanned + block_size > MAX_DIR_BYTES {
					return Ok(());
				}
				reader.read_at((phys_block + b) * layout.info.block_size, &mut block_buf)?;
				parse_linear_dir_block(&block_buf, out);
				bytes_scanned += block_size;
			}
		}
	} else {
		// Classic direct blocks [0..12] + single-indirect block [12]
		for slot in 0..12 {
			let blk = u64::from(read_u32_le(inode_raw, 0x28 + slot * 4));
			if blk != 0 && bytes_scanned + block_size <= MAX_DIR_BYTES {
				reader.read_at(blk * layout.info.block_size, &mut block_buf)?;
				parse_linear_dir_block(&block_buf, out);
				bytes_scanned += block_size;
			}
		}
		let indirect_blk = u64::from(read_u32_le(inode_raw, 0x28 + 48));
		if indirect_blk != 0 {
			let mut ind_buf = vec![0_u8; block_size];
			reader.read_at(indirect_blk * layout.info.block_size, &mut ind_buf)?;
			for &ptr_bytes in ind_buf.as_chunks::<4>().0 {
				let blk = u64::from(u32::from_le_bytes(ptr_bytes));
				if blk != 0 && bytes_scanned + block_size <= MAX_DIR_BYTES {
					reader.read_at(blk * layout.info.block_size, &mut block_buf)?;
					parse_linear_dir_block(&block_buf, out);
					bytes_scanned += block_size;
				}
			}
		}
	}
	Ok(())
}

fn collect_extent_spans<R: Read + Seek>(
	reader: &mut CachedPartitionReader<'_, R>,
	block_size: u64,
	node_bytes: &[u8],
	recursion_guard: u8,
	spans: &mut Vec<(u64, u16)>,
) -> Result<(), Ext4Error> {
	if recursion_guard > 6 || node_bytes.len() < 12 {
		return Err(Ext4Error::CorruptMetadata("extent tree depth or header invalid"));
	}
	if read_u16_le(node_bytes, 0) != EXT4_EXTENT_MAGIC {
		return Err(Ext4Error::CorruptMetadata("extent header magic != 0xF30A"));
	}
	let entries = usize::from(read_u16_le(node_bytes, 2));
	let depth = read_u16_le(node_bytes, 6);
	let max_possible = (node_bytes.len() - 12) / 12;
	let count = entries.min(max_possible);

	if depth == 0 {
		for i in 0..count {
			let base = 12 + i * 12;
			let raw_len = read_u16_le(node_bytes, base + 4);
			// In ext4, ee_len > 32768 marks an unwritten/uninitialized extent containing zeros
			if raw_len == 0 || raw_len > 32_768 {
				continue;
			}
			let start_hi = u64::from(read_u16_le(node_bytes, base + 6));
			let start_lo = u64::from(read_u32_le(node_bytes, base + 8));
			let phys = (start_hi << 32) | start_lo;
			if phys != 0 {
				spans.push((phys, raw_len));
			}
		}
	} else {
		let bs_usize = usize::try_from(block_size).map_err(|_| Ext4Error::CorruptMetadata("block_size overflow"))?;
		let mut child_buf = vec![0_u8; bs_usize];
		for i in 0..count {
			let base = 12 + i * 12;
			let leaf_lo = u64::from(read_u32_le(node_bytes, base + 4));
			let leaf_hi = u64::from(read_u16_le(node_bytes, base + 8));
			let child_blk = (leaf_hi << 32) | leaf_lo;
			if child_blk != 0 {
				reader.read_at(child_blk * block_size, &mut child_buf)?;
				collect_extent_spans(reader, block_size, &child_buf, recursion_guard + 1, spans)?;
			}
		}
	}
	Ok(())
}

fn parse_inline_dir_entries(inode_raw: &[u8], out: &mut Vec<(u32, u8, String)>) {
	// Bytes [0x28..0x2C] hold parent inode u32; [0x2C..0x64] (56 bytes) hold linear ext4_dir_entry_2 records
	if inode_raw.len() >= 0x64 {
		parse_linear_dir_block(&inode_raw[0x2C..0x64], out);
	}
	// Check optional in-inode extended attribute `system.data` (`e_name_index == 7`, name == `b"data"`)
	if inode_raw.len() <= 132 {
		return;
	}
	let extra_isize = usize::from(read_u16_le(inode_raw, 0x80));
	let xattr_hdr = 128 + extra_isize;
	if xattr_hdr + 8 > inode_raw.len() || read_u32_le(inode_raw, xattr_hdr) != EXT4_XATTR_MAGIC {
		return;
	}
	let entries_base = xattr_hdr + 4;
	let mut cur = entries_base;
	while cur + 16 <= inode_raw.len() {
		let name_len = usize::from(inode_raw[cur]);
		let name_index = inode_raw[cur + 1];
		if name_len == 0 && name_index == 0 {
			break;
		}
		let val_offs = usize::from(read_u16_le(inode_raw, cur + 2));
		let val_size = read_u32_le(inode_raw, cur + 8) as usize;
		let name_start = cur + 16;
		let Some(name_end) = name_start.checked_add(name_len) else {
			break;
		};
		if name_end > inode_raw.len() {
			break;
		}
		if name_index == 7 && &inode_raw[name_start..name_end] == b"data" {
			let val_start = entries_base.saturating_add(val_offs);
			if let Some(val_end) = val_start.checked_add(val_size)
				&& val_end <= inode_raw.len()
			{
				parse_linear_dir_block(&inode_raw[val_start..val_end], out);
			}
			break;
		}
		// Advance to 4-byte aligned next xattr entry
		cur = (name_end + 3) & !3;
	}
}

fn parse_linear_dir_block(block: &[u8], out: &mut Vec<(u32, u8, String)>) {
	let mut off = 0_usize;
	while off + 8 <= block.len() {
		let ino = read_u32_le(block, off);
		let rec_len = usize::from(read_u16_le(block, off + 4));
		if rec_len < 8 || off + rec_len > block.len() {
			break;
		}
		let name_len = usize::from(block[off + 6]);
		let file_type = block[off + 7];
		if ino != 0 && file_type != 0xDE && name_len > 0 && 8 + name_len <= rec_len {
			let name_bytes = &block[off + 8..off + 8 + name_len];
			if name_bytes != b"." && name_bytes != b".." {
				out.push((ino, file_type, String::from_utf8_lossy(name_bytes).into_owned()));
			}
		}
		off += rec_len;
	}
}

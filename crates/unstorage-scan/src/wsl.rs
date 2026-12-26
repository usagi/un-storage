//! Unified WSL2 / Docker `.vhdx` (`ext4`) inspector combining:
//! - **Mode A (Primary, 9P-free)**: 100% Safe Rust [`VhdxImage`] + [`ext4`](crate::ext4) direct read-only parser.
//! - **Mode B (Running-VM Fallback)**: Fast single-pipe `wsl.exe` native Linux metadata stream when WSL2 holds
//!   an exclusive write lock or has an un-replayed journal on `.vhdx`.
//! - **Auto-discovery**: Finds WSL2 and Docker Desktop `.vhdx` images under `%LOCALAPPDATA%` on Windows.
//! - **Zero-double-count Arena mounting**: Mounts `[rootfs]` and `[vhdx-unreclaimed-slack]` under a `.vhdx` node
//!   so `allocated_bytes[vhdx] == guest_bytes + slack_bytes == host_file_bytes`.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use unstorage_core::{ArenaTree, ClassificationEvidence, ColdDataPolicy, NodeFlags, NodeId, ReclaimCategory};

use crate::VhdxSlackSummary;
use crate::executor::resolve_wsl_distro_for_vhdx;
use crate::ext4::{Ext4Error, mount_ext4_into_arena, read_ext4_superblock, scan_ext4_standalone};
use crate::vhdx::{VhdxError, VhdxGeometry, VhdxImage};

/// Which engine resolved the `.vhdx` contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VhdxInspectionMode {
	/// 100% Safe Rust direct MS-VHDX BAT + `ext4` parser (fastest, zero VM boot, zero 9P).
	DirectSafeRustExt4,
	/// Single-pipe `wsl.exe` native stream fallback (used when running WSL2 VM locks `.vhdx`).
	RunningWslPipeStream,
}

/// Discovered WSL2 or Docker virtual disk candidate on a Windows host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredVhdx {
	pub label: String,
	pub path: PathBuf,
	pub host_file_bytes: u64,
}

/// Full inspection report for a `.vhdx` image including slack diagnostics and guest [`ArenaTree`].
#[derive(Debug)]
pub struct VhdxInspectionReport {
	pub path: PathBuf,
	pub mode: VhdxInspectionMode,
	pub elapsed_ms: u128,
	pub summary: VhdxSlackSummary,
	pub geometry: Option<VhdxGeometry>,
	pub guest_total_capacity_bytes: u64,
	pub guest_free_bytes: u64,
	pub needs_journal_recovery: bool,
	pub hardlink_deduped_count: usize,
	pub guest_tree: ArenaTree,
}

/// Error returned by [`inspect_vhdx`] or [`inspect_vhdx_slack_fast`].
#[derive(Debug)]
pub enum VhdxInspectError {
	Ext4(Ext4Error),
	WslFallbackFailed(String),
}

impl fmt::Display for VhdxInspectError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Ext4(err) => write!(f, "{err}"),
			Self::WslFallbackFailed(msg) => write!(f, "WSL2 locked VHDX and wsl.exe fallback failed: {msg}"),
		}
	}
}

impl std::error::Error for VhdxInspectError {}

impl From<VhdxError> for VhdxInspectError {
	fn from(value: VhdxError) -> Self {
		Self::Ext4(Ext4Error::Vhdx(value))
	}
}

impl From<Ext4Error> for VhdxInspectError {
	fn from(value: Ext4Error) -> Self {
		Self::Ext4(value)
	}
}

/// Discovers installed WSL2 and Docker Desktop `.vhdx` files under `%LOCALAPPDATA%` and `%USERPROFILE%`.
#[must_use]
pub fn discover_wsl_vhdx_files() -> Vec<DiscoveredVhdx> {
	let mut found = Vec::new();
	let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
		return found;
	};

	// 1. Store-installed WSL2 distros: %LOCALAPPDATA%\Packages\<Package>\LocalState\ext4.vhdx
	let packages_dir = local_app_data.join("Packages");
	if let Ok(entries) = fs::read_dir(packages_dir) {
		for entry in entries.flatten() {
			let candidate = entry.path().join("LocalState").join("ext4.vhdx");
			if let Ok(meta) = fs::metadata(&candidate)
				&& meta.is_file()
			{
				let pkg_name = entry.file_name().to_string_lossy().into_owned();
				let short = pkg_name.split('_').next().unwrap_or(&pkg_name).to_owned();
				found.push(DiscoveredVhdx {
					label: short,
					path: candidate,
					host_file_bytes: meta.len(),
				});
			}
		}
	}

	// 2. Modern `wsl --install` & Docker Desktop locations under %LOCALAPPDATA%\wsl and %LOCALAPPDATA%\Docker\wsl
	for (prefix, dir) in [
		("wsl", local_app_data.join("wsl")),
		("Docker", local_app_data.join("Docker").join("wsl")),
	] {
		if let Ok(entries) = fs::read_dir(dir) {
			for entry in entries.flatten() {
				for file_name in ["ext4.vhdx", "docker_data.vhdx"] {
					let candidate = entry.path().join(file_name);
					if let Ok(meta) = fs::metadata(&candidate)
						&& meta.is_file()
					{
						let sub_os = entry.file_name();
						let sub = sub_os.to_string_lossy();
						found.push(DiscoveredVhdx {
							label: format!("{prefix}/{sub}"),
							path: candidate,
							host_file_bytes: meta.len(),
						});
					}
				}
			}
		}
	}

	found.sort_by_key(|a| std::cmp::Reverse(a.host_file_bytes));
	found
}

/// Instant (`< 5ms`) slack check reading only the VHDX Header/BAT and `ext4` Superblock (falls back to `wsl.exe df` if locked).
///
/// # Errors
/// Returns [`VhdxInspectError`] if neither direct Superblock parsing nor `wsl.exe` fallback succeeds.
pub fn inspect_vhdx_slack_fast(path: &Path, distro_hint: Option<&str>) -> Result<VhdxSlackSummary, VhdxInspectError> {
	let host_bytes = fs::metadata(path).map_or(0, |m| m.len());
	match VhdxImage::open_path(path) {
		Ok(mut img) => {
			let host_allocated = img.geometry.host_file_bytes.max(host_bytes);
			let (part_off, part_len) = img.locate_ext4_partition()?;
			let sb = read_ext4_superblock(&mut img, part_off, part_len)?;
			Ok(VhdxSlackSummary {
				host_allocated_bytes: host_allocated,
				guest_used_bytes: Some(sb.used_bytes),
				has_valid_vhdx_signature: true,
			})
		}
		Err(VhdxError::LockedByRunningVm(_)) => {
			let (used, _, _) = query_wsl_df_bytes(&owner_of(path, distro_hint)?)?;
			Ok(VhdxSlackSummary {
				host_allocated_bytes: host_bytes,
				guest_used_bytes: Some(used),
				has_valid_vhdx_signature: true,
			})
		}
		Err(other) => Err(VhdxInspectError::from(other)),
	}
}

/// Full transparent inspection of a `.vhdx` virtual disk, returning slack metrics and the guest [`ArenaTree`].
///
/// Automatically uses Mode A (100% Safe Rust direct VHDX + `ext4` parser) and falls back to Mode B
/// (`wsl.exe` fast single-pipe stream) if the `.vhdx` is locked by a running WSL2 VM.
///
/// # Errors
/// Returns [`VhdxInspectError`] if both Mode A and Mode B fail.
pub fn inspect_vhdx(path: &Path, distro_hint: Option<&str>) -> Result<VhdxInspectionReport, VhdxInspectError> {
	let started = Instant::now();
	let now_unix = current_unix_secs();
	let host_bytes = fs::metadata(path).map_or(0, |m| m.len());

	match VhdxImage::open_path(path) {
		Ok(mut img) => {
			let geom = img.geometry.clone();
			let host_allocated = geom.host_file_bytes.max(host_bytes);
			let (part_off, part_len) = img.locate_ext4_partition()?;
			let display_root = format!("{}::/", path.display());
			let (guest_tree, sb, deduped) = scan_ext4_standalone(&mut img, part_off, part_len, display_root, now_unix)?;
			Ok(VhdxInspectionReport {
				path: path.to_path_buf(),
				mode: VhdxInspectionMode::DirectSafeRustExt4,
				elapsed_ms: started.elapsed().as_millis(),
				summary: VhdxSlackSummary {
					host_allocated_bytes: host_allocated,
					guest_used_bytes: Some(sb.used_bytes),
					has_valid_vhdx_signature: true,
				},
				geometry: Some(geom),
				guest_total_capacity_bytes: sb.total_bytes,
				guest_free_bytes: sb.free_bytes,
				needs_journal_recovery: sb.needs_journal_recovery,
				hardlink_deduped_count: deduped,
				guest_tree,
			})
		}
		Err(VhdxError::LockedByRunningVm(_)) => inspect_via_wsl_pipe(path, host_bytes, &owner_of(path, distro_hint)?, now_unix, started),
		Err(other) => Err(VhdxInspectError::from(other)),
	}
}

/// Expands an existing `.vhdx` leaf node inside a host [`ArenaTree`] into a zero-double-counted container:
/// - `[rootfs]`: full guest `ext4` filesystem tree (+ `[ext4-reserved-metadata]` leaf if `superblock_used > file_sum`)
/// - `[vhdx-unreclaimed-slack]`: `VirtualDiskSlack` leaf holding `host_allocated_bytes - guest_accounted_bytes`
///
/// Calling [`ArenaTree::rollup_subtree_sizes`] afterwards preserves `allocated_bytes[vhdx_node] == host_allocated_bytes`!
///
/// # Errors
/// Returns [`VhdxInspectError`] if the `.vhdx` cannot be inspected.
pub fn expand_vhdx_node_in_tree(
	tree: &mut ArenaTree,
	vhdx_node: NodeId,
	vhdx_path: &Path,
	distro_hint: Option<&str>,
) -> Result<VhdxSlackSummary, VhdxInspectError> {
	let idx = vhdx_node.0 as usize;
	let host_allocated = tree
		.allocated_bytes
		.get(idx)
		.copied()
		.unwrap_or_else(|| fs::metadata(vhdx_path).map_or(0, |m| m.len()));

	let guest_used_bytes = match VhdxImage::open_path(vhdx_path) {
		Ok(mut img) => {
			let (part_off, part_len) = img.locate_ext4_partition()?;
			let (sb, _) = mount_ext4_into_arena(&mut img, part_off, part_len, tree, vhdx_node, "[rootfs]")?;
			sb.used_bytes
		}
		Err(VhdxError::LockedByRunningVm(_)) => {
			let report = inspect_vhdx(vhdx_path, distro_hint)?;
			graft_subtree(tree, vhdx_node, "[rootfs]", &report.guest_tree);
			report.summary.guest_used_bytes.unwrap_or(0)
		}
		Err(other) => return Err(VhdxInspectError::from(other)),
	};

	// Convert the `.vhdx` node into a virtual mount directory container so rollup sums its children without double-counting!
	tree.flags[idx] = tree.flags[idx].union(NodeFlags::IS_DIR).union(NodeFlags::IS_VIRTUAL_FS_MOUNT);
	tree.category[idx] = ReclaimCategory::RegularContent;
	tree.evidence[idx] = ClassificationEvidence::VhdxVirtualDisk;

	// Compute sum of guest file allocations currently mounted under `[rootfs]`
	let rootfs_node = tree.first_child[idx];
	tree.rollup_subtree_sizes();
	let guest_files_sum = if rootfs_node.is_some() {
		tree.allocated_bytes[rootfs_node.0 as usize]
	} else {
		0
	};

	let effective_guest_used = guest_used_bytes.max(guest_files_sum).min(host_allocated);
	if rootfs_node.is_some() && effective_guest_used > guest_files_sum {
		let fs_overhead = effective_guest_used - guest_files_sum;
		let meta_node = tree.add_node(
			rootfs_node,
			"[ext4-fs-metadata]",
			fs_overhead,
			fs_overhead,
			tree.scanned_at_unix_secs,
			NodeFlags::default(),
		);
		tree.category[meta_node.0 as usize] = ReclaimCategory::ProtectedSystemOrVcs;
		tree.evidence[meta_node.0 as usize] = ClassificationEvidence::ProtectedOperatingSystem;
	}

	let slack_bytes = host_allocated.saturating_sub(effective_guest_used);
	if slack_bytes > 0 {
		let slack_node = tree.add_node(
			vhdx_node,
			"[vhdx-unreclaimed-slack]",
			0,
			slack_bytes,
			tree.scanned_at_unix_secs,
			NodeFlags::IS_SPARSE,
		);
		tree.category[slack_node.0 as usize] = ReclaimCategory::VirtualDiskSlack;
		tree.evidence[slack_node.0 as usize] = ClassificationEvidence::VhdxVirtualDisk;
	}

	tree.rollup_subtree_sizes();
	tree.refine_semantic_categories(tree.scanned_at_unix_secs, ColdDataPolicy::default());

	Ok(VhdxSlackSummary {
		host_allocated_bytes: host_allocated,
		guest_used_bytes: Some(effective_guest_used),
		has_valid_vhdx_signature: true,
	})
}

fn graft_subtree(dest: &mut ArenaTree, dest_parent: NodeId, mount_name: &str, src: &ArenaTree) {
	let Some(src_root) = src.root_id() else {
		return;
	};
	let mut map = vec![NodeId::NONE; src.len()];
	let mounted_root = dest.add_node(
		dest_parent,
		mount_name,
		0,
		0,
		src.mtime_unix_secs[src_root.0 as usize],
		NodeFlags::IS_DIR.union(NodeFlags::IS_VIRTUAL_FS_MOUNT),
	);
	map[src_root.0 as usize] = mounted_root;

	for idx in 1..src.len() {
		let src_p = src.parent[idx];
		if !src_p.is_some() {
			continue;
		}
		let dst_p = map[src_p.0 as usize];
		if !dst_p.is_some() {
			continue;
		}
		let is_leaf = src.first_child[idx].is_none();
		let id = dest.add_node(
			dst_p,
			src.node_name(NodeId(u32::try_from(idx).unwrap_or(0))),
			if is_leaf { src.logical_bytes[idx] } else { 0 },
			if is_leaf { src.allocated_bytes[idx] } else { 0 },
			src.mtime_unix_secs[idx],
			src.flags[idx],
		);
		map[idx] = id;
	}
}

/// The distribution that runs from the locked disk `path`. Asking the default one instead would show the files of one
/// distribution and later clean up another.
fn owner_of(path: &Path, distro_hint: Option<&str>) -> Result<String, VhdxInspectError> {
	let owner = resolve_wsl_distro_for_vhdx(path).map_err(VhdxInspectError::WslFallbackFailed)?;
	match distro_hint {
		Some(asked) if asked != owner => Err(VhdxInspectError::WslFallbackFailed(format!(
			"`{}` belongs to `{owner}`, not `{asked}`",
			path.display()
		))),
		_ => Ok(owner),
	}
}

fn inspect_via_wsl_pipe(
	path: &Path,
	host_bytes: u64,
	distro: &str,
	now_unix: i64,
	started: Instant,
) -> Result<VhdxInspectionReport, VhdxInspectError> {
	let (guest_used, guest_total, guest_free) = query_wsl_df_bytes(distro)?;

	let mut cmd = Command::new("wsl.exe");
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		cmd.creation_flags(0x0800_0000);
	}
	cmd.args(["-d", distro]);
	cmd.args([
		"-u",
		"root",
		"--exec",
		"find",
		"/",
		"-xdev",
		"-printf",
		"%y\t%i\t%n\t%s\t%b\t%Ts\t%p\n",
	]);
	cmd.stdout(Stdio::piped()).stderr(Stdio::null());

	let mut child = cmd
		.spawn()
		.map_err(|e| VhdxInspectError::WslFallbackFailed(format!("failed to spawn wsl.exe: {e}")))?;
	let stdout = child
		.stdout
		.take()
		.ok_or_else(|| VhdxInspectError::WslFallbackFailed("missing wsl.exe stdout pipe".to_owned()))?;

	let mut tree = ArenaTree::with_capacity(16_384);
	tree.scanned_at_unix_secs = now_unix;
	tree.root_path = format!("{}::/", path.display());
	tree.volume_total_bytes = guest_total;
	tree.volume_free_bytes = guest_free;

	let root_id = tree.add_node(
		NodeId::NONE,
		"/",
		0,
		0,
		now_unix,
		NodeFlags::IS_DIR.union(NodeFlags::IS_VIRTUAL_FS_MOUNT),
	);

	let mut dir_lookup: HashMap<String, NodeId> = HashMap::with_capacity(4096);
	dir_lookup.insert("/".to_owned(), root_id);
	let mut seen_hardlinks = std::collections::HashSet::new();
	let mut deduped = 0_usize;

	let reader = BufReader::with_capacity(256 * 1024, stdout);
	for line in reader.lines().map_while(Result::ok) {
		parse_wsl_find_line(&line, &mut tree, &mut dir_lookup, &mut seen_hardlinks, &mut deduped);
	}
	let _ = child.wait();

	tree.rollup_subtree_sizes();
	tree.refine_semantic_categories(now_unix, ColdDataPolicy::default());

	Ok(VhdxInspectionReport {
		path: path.to_path_buf(),
		mode: VhdxInspectionMode::RunningWslPipeStream,
		elapsed_ms: started.elapsed().as_millis(),
		summary: VhdxSlackSummary {
			host_allocated_bytes: host_bytes,
			guest_used_bytes: Some(guest_used),
			has_valid_vhdx_signature: true,
		},
		geometry: None,
		guest_total_capacity_bytes: guest_total,
		guest_free_bytes: guest_free,
		needs_journal_recovery: false,
		hardlink_deduped_count: deduped,
		guest_tree: tree,
	})
}

fn parse_wsl_find_line(
	line: &str,
	tree: &mut ArenaTree,
	dir_lookup: &mut HashMap<String, NodeId>,
	seen_hardlinks: &mut std::collections::HashSet<u64>,
	deduped: &mut usize,
) {
	let mut parts = line.splitn(7, '\t');
	let (Some(ftype), Some(ino_s), Some(nlink_s), Some(size_s), Some(blocks_s), Some(mtime_s), Some(full_path)) = (
		parts.next(),
		parts.next(),
		parts.next(),
		parts.next(),
		parts.next(),
		parts.next(),
		parts.next(),
	) else {
		return;
	};
	if full_path == "/" || full_path.is_empty() {
		return;
	}
	let Some((parent_str, name)) = full_path.rsplit_once('/') else {
		return;
	};
	if name.is_empty() {
		return;
	}
	let parent_key = if parent_str.is_empty() { "/" } else { parent_str };
	let Some(&parent_id) = dir_lookup.get(parent_key) else {
		return;
	};

	let mtime: i64 = mtime_s.parse().unwrap_or(0);
	match ftype {
		"d" => {
			let id = tree.add_node(parent_id, name, 0, 0, mtime, NodeFlags::IS_DIR);
			dir_lookup.insert(full_path.to_owned(), id);
		}
		"l" => {
			tree.add_node(parent_id, name, 0, 0, mtime, NodeFlags::IS_SYMLINK_OR_JUNCTION);
		}
		"f" => {
			let logical: u64 = size_s.parse().unwrap_or(0);
			let blocks_512: u64 = blocks_s.parse().unwrap_or(0);
			let mut alloc = blocks_512.saturating_mul(512);
			let mut flags = if alloc < logical {
				NodeFlags::IS_SPARSE
			} else {
				NodeFlags::default()
			};
			let nlink: u64 = nlink_s.parse().unwrap_or(1);
			let ino: u64 = ino_s.parse().unwrap_or(0);
			if nlink > 1 && ino > 0 && !seen_hardlinks.insert(ino) {
				alloc = 0;
				flags = flags.union(NodeFlags::IS_HARDLINK_DEDUPED);
				*deduped += 1;
			}
			tree.add_node(parent_id, name, logical, alloc, mtime, flags);
		}
		_ => {}
	}
}

fn query_wsl_df_bytes(distro: &str) -> Result<(u64, u64, u64), VhdxInspectError> {
	let mut cmd = Command::new("wsl.exe");
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		cmd.creation_flags(0x0800_0000);
	}
	cmd.args(["-d", distro]);
	cmd.args(["--exec", "df", "-B1", "--output=size,used,avail", "/"]);
	let out = cmd
		.output()
		.map_err(|e| VhdxInspectError::WslFallbackFailed(format!("failed to invoke wsl.exe df: {e}")))?;
	if !out.status.success() {
		return Err(VhdxInspectError::WslFallbackFailed("wsl.exe df exited with error".to_owned()));
	}
	let text = String::from_utf8_lossy(&out.stdout);
	let data_line = text
		.lines()
		.nth(1)
		.ok_or_else(|| VhdxInspectError::WslFallbackFailed("unexpected wsl.exe df output".to_owned()))?;
	let mut cols = data_line.split_whitespace();
	let total: u64 = cols.next().and_then(|s| s.parse().ok()).unwrap_or(0);
	let used: u64 = cols.next().and_then(|s| s.parse().ok()).unwrap_or(0);
	let avail: u64 = cols.next().and_then(|s| s.parse().ok()).unwrap_or(0);
	Ok((used, total, avail))
}

fn current_unix_secs() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.ok()
		.and_then(|d| i64::try_from(d.as_secs()).ok())
		.unwrap_or(0)
}

#[cfg(test)]
mod tests {
	use std::io::Cursor;

	use super::*;
	use crate::vhdx::crc32c;

	/// Builds a genuine in-memory MS-VHDX v1 dynamic image containing a valid 64-bit `ext4` filesystem
	/// with `/app/Cargo.toml` + `/app/target/libapp.rlib` and unreclaimed VHDX BAT slack!
	fn build_synthetic_vhdx_with_ext4() -> Vec<u8> {
		const BLOCK_SIZE: usize = 1024 * 1024; // 1 MiB VHDX payload blocks
		const BLOCK_SIZE_U32: u32 = 1024 * 1024;
		const VIRTUAL_SIZE: u64 = 16 * 1024 * 1024; // 16 MiB virtual disk
		const EXT4_BS: usize = 4096;

		// File layout:
		// 0 MiB..1 MiB: VHDX File Type ID + Header 1 + Header 2 + Region Table 1 & 2
		// 1 MiB..2 MiB: BAT Region
		// 2 MiB..3 MiB: Metadata Region
		// 3 MiB..4 MiB: Present VHDX Payload Block 0 (carries ext4 superblock, GDT, inode table, dir blocks)
		// 4 MiB..5 MiB: Present VHDX Payload Block 1 (unreferenced slack block allocated on host NTFS!)
		let mut img = vec![0_u8; 5 * BLOCK_SIZE];

		// 1. File Type Identifier
		img[0..8].copy_from_slice(b"vhdxfile");

		// 2. Header 1 at 64 KiB
		let h1 = 64 * 1024;
		img[h1..h1 + 4].copy_from_slice(b"head");
		img[h1 + 8..h1 + 16].copy_from_slice(&1_u64.to_le_bytes()); // SequenceNumber = 1
		img[h1 + 64..h1 + 66].copy_from_slice(&1_u16.to_le_bytes()); // Version = 1
		let h1_crc = crc32c(&img[h1..h1 + 4096]);
		img[h1 + 4..h1 + 8].copy_from_slice(&h1_crc.to_le_bytes());

		// 3. Region Table 1 at 192 KiB (2 entries: BAT @ 1 MiB, Metadata @ 2 MiB)
		let rt = 192 * 1024;
		img[rt..rt + 4].copy_from_slice(b"regi");
		img[rt + 8..rt + 12].copy_from_slice(&2_u32.to_le_bytes());
		// Entry 0: BAT GUID
		let bat_guid: [u8; 16] = [
			0x66, 0x77, 0xC2, 0x2D, 0x23, 0xF6, 0x00, 0x42, 0x9D, 0x64, 0x11, 0x5E, 0x9B, 0xFD, 0x4A, 0x08,
		];
		img[rt + 16..rt + 32].copy_from_slice(&bat_guid);
		img[rt + 32..rt + 40].copy_from_slice(&(BLOCK_SIZE as u64).to_le_bytes());
		img[rt + 40..rt + 44].copy_from_slice(&BLOCK_SIZE_U32.to_le_bytes());
		// Entry 1: Metadata GUID
		let meta_guid: [u8; 16] = [
			0x06, 0xA2, 0x7C, 0x8B, 0x90, 0x47, 0x9A, 0x4B, 0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88, 0x6E,
		];
		img[rt + 48..rt + 64].copy_from_slice(&meta_guid);
		img[rt + 64..rt + 72].copy_from_slice(&((2 * BLOCK_SIZE) as u64).to_le_bytes());
		img[rt + 72..rt + 76].copy_from_slice(&BLOCK_SIZE_U32.to_le_bytes());
		let rt_crc = crc32c(&img[rt..rt + 64 * 1024]);
		img[rt + 4..rt + 8].copy_from_slice(&rt_crc.to_le_bytes());

		// 4. BAT Region at 1 MiB: Block 0 -> host 3 MiB (FULLY_PRESENT=6), Block 1 -> host 4 MiB (FULLY_PRESENT=6)
		let bat_base = BLOCK_SIZE;
		let bat_e0 = ((3 * BLOCK_SIZE) as u64) | 6;
		let bat_e1 = ((4 * BLOCK_SIZE) as u64) | 6;
		img[bat_base..bat_base + 8].copy_from_slice(&bat_e0.to_le_bytes());
		img[bat_base + 8..bat_base + 16].copy_from_slice(&bat_e1.to_le_bytes());

		// 5. Metadata Region at 2 MiB
		let mb = 2 * BLOCK_SIZE;
		img[mb..mb + 8].copy_from_slice(b"metadata");
		img[mb + 10..mb + 12].copy_from_slice(&3_u16.to_le_bytes());
		let fp_guid: [u8; 16] = [
			0x37, 0x67, 0xA1, 0xCA, 0x36, 0xFA, 0x43, 0x4D, 0xB3, 0xB6, 0x33, 0xF0, 0xAA, 0x44, 0xE7, 0x6B,
		];
		let vs_guid: [u8; 16] = [
			0x24, 0x42, 0xA5, 0x2F, 0x1B, 0xCD, 0x76, 0x48, 0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4, 0xB8,
		];
		let ls_guid: [u8; 16] = [
			0x1D, 0xBF, 0x41, 0x81, 0x6F, 0xA9, 0x09, 0x47, 0xBA, 0x47, 0xF2, 0x33, 0xA8, 0xFA, 0xAB, 0x5F,
		];
		// Item 0: File Parameters @ +65536
		img[mb + 32..mb + 48].copy_from_slice(&fp_guid);
		img[mb + 48..mb + 52].copy_from_slice(&65_536_u32.to_le_bytes());
		img[mb + 52..mb + 56].copy_from_slice(&8_u32.to_le_bytes());
		img[mb + 65_536..mb + 65_540].copy_from_slice(&BLOCK_SIZE_U32.to_le_bytes());
		// Item 1: Virtual Disk Size @ +65552
		img[mb + 64..mb + 80].copy_from_slice(&vs_guid);
		img[mb + 80..mb + 84].copy_from_slice(&65_552_u32.to_le_bytes());
		img[mb + 84..mb + 88].copy_from_slice(&8_u32.to_le_bytes());
		img[mb + 65_552..mb + 65_560].copy_from_slice(&VIRTUAL_SIZE.to_le_bytes());
		// Item 2: Logical Sector Size @ +65568
		img[mb + 96..mb + 112].copy_from_slice(&ls_guid);
		img[mb + 112..mb + 116].copy_from_slice(&65_568_u32.to_le_bytes());
		img[mb + 116..mb + 120].copy_from_slice(&4_u32.to_le_bytes());
		img[mb + 65_568..mb + 65_572].copy_from_slice(&512_u32.to_le_bytes());

		// 6. Guest ext4 filesystem inside Payload Block 0 (host offset 3 MiB)
		let p0 = 3 * BLOCK_SIZE;
		let sb = p0 + 1024;
		img[sb..sb + 4].copy_from_slice(&64_u32.to_le_bytes()); // s_inodes_count = 64
		img[sb + 0x04..sb + 0x08].copy_from_slice(&4096_u32.to_le_bytes()); // 4096 blocks = 16 MiB
		img[sb + 0x0C..sb + 0x10].copy_from_slice(&3996_u32.to_le_bytes()); // 3996 free -> 100 blocks (400 KiB) used!
		img[sb + 0x18..sb + 0x1C].copy_from_slice(&2_u32.to_le_bytes()); // log_block_size = 2 -> 4096 B
		img[sb + 0x20..sb + 0x24].copy_from_slice(&4096_u32.to_le_bytes()); // blocks_per_group
		img[sb + 0x28..sb + 0x2C].copy_from_slice(&64_u32.to_le_bytes()); // inodes_per_group
		img[sb + 0x38..sb + 0x3A].copy_from_slice(&0xEF53_u16.to_le_bytes());
		img[sb + 0x4C..sb + 0x50].copy_from_slice(&1_u32.to_le_bytes()); // rev 1
		img[sb + 0x58..sb + 0x5A].copy_from_slice(&256_u16.to_le_bytes()); // 256-byte inodes
		img[sb + 0x60..sb + 0x64].copy_from_slice(&0x00C2_u32.to_le_bytes()); // FILETYPE | EXTENTS | 64BIT
		img[sb + 0x78..sb + 0x7E].copy_from_slice(b"Ubuntu");
		img[sb + 0xFE..sb + 0x100].copy_from_slice(&64_u16.to_le_bytes()); // 64-byte group desc

		// GDT at block 1 (p0 + 4096): inode table at block 2 (p0 + 8192), bg_free_blocks_count_lo = 3996
		let gdt = p0 + EXT4_BS;
		img[gdt + 0x08..gdt + 0x0C].copy_from_slice(&2_u32.to_le_bytes());
		img[gdt + 0x0C..gdt + 0x0E].copy_from_slice(&3996_u16.to_le_bytes());

		// Inodes in block 2+:
		// Inode 2: `/` -> dir block 10
		// Inode 3: `/app` -> dir block 11
		// Inode 4: `/app/Cargo.toml` -> reg file (512 B, 8 sectors = 4096 B)
		// Inode 5: `/app/target` -> dir block 12
		// Inode 6: `/app/target/libapp.rlib` -> reg file (200,000 B, 400 sectors = 204,800 B)
		write_synth_dir_inode(&mut img, p0 + 2 * EXT4_BS, 2, 10);
		write_synth_dir_inode(&mut img, p0 + 2 * EXT4_BS, 3, 11);
		write_synth_file_inode(&mut img, p0 + 2 * EXT4_BS, 4, 512, 8);
		write_synth_dir_inode(&mut img, p0 + 2 * EXT4_BS, 5, 12);
		write_synth_file_inode(&mut img, p0 + 2 * EXT4_BS, 6, 200_000, 400);

		write_synth_dir_block(&mut img[p0 + 10 * EXT4_BS..p0 + 11 * EXT4_BS], &[(3, 2, b"app")]);
		write_synth_dir_block(
			&mut img[p0 + 11 * EXT4_BS..p0 + 12 * EXT4_BS],
			&[(4, 1, b"Cargo.toml"), (5, 2, b"target")],
		);
		write_synth_dir_block(&mut img[p0 + 12 * EXT4_BS..p0 + 13 * EXT4_BS], &[(6, 1, b"libapp.rlib")]);

		img
	}

	fn write_synth_dir_inode(img: &mut [u8], it_base: usize, ino: u32, data_block: u32) {
		let off = it_base + ((ino as usize) - 1) * 256;
		img[off..off + 2].copy_from_slice(&0x41ED_u16.to_le_bytes()); // S_IFDIR | 0755
		img[off + 0x04..off + 0x08].copy_from_slice(&4096_u32.to_le_bytes());
		img[off + 0x1A..off + 0x1C].copy_from_slice(&2_u16.to_le_bytes());
		img[off + 0x1C..off + 0x20].copy_from_slice(&8_u32.to_le_bytes());
		img[off + 0x20..off + 0x24].copy_from_slice(&0x0008_0000_u32.to_le_bytes()); // EXT4_EXTENTS_FL
		// Extent header @ +0x28 + 1 leaf extent @ +0x34
		img[off + 0x28..off + 0x2A].copy_from_slice(&0xF30A_u16.to_le_bytes());
		img[off + 0x2A..off + 0x2C].copy_from_slice(&1_u16.to_le_bytes()); // eh_entries = 1
		img[off + 0x2C..off + 0x2E].copy_from_slice(&4_u16.to_le_bytes()); // eh_max = 4
		img[off + 0x34 + 4..off + 0x34 + 6].copy_from_slice(&1_u16.to_le_bytes()); // ee_len = 1 block
		img[off + 0x34 + 8..off + 0x34 + 12].copy_from_slice(&data_block.to_le_bytes());
	}

	fn write_synth_file_inode(img: &mut [u8], it_base: usize, ino: u32, size: u32, blocks_512: u32) {
		let off = it_base + ((ino as usize) - 1) * 256;
		img[off..off + 2].copy_from_slice(&0x81A4_u16.to_le_bytes()); // S_IFREG | 0644
		img[off + 0x04..off + 0x08].copy_from_slice(&size.to_le_bytes());
		img[off + 0x10..off + 0x14].copy_from_slice(&1_797_800_000_u32.to_le_bytes());
		img[off + 0x1A..off + 0x1C].copy_from_slice(&1_u16.to_le_bytes());
		img[off + 0x1C..off + 0x20].copy_from_slice(&blocks_512.to_le_bytes());
	}

	fn write_synth_dir_block(block: &mut [u8], items: &[(u32, u8, &[u8])]) {
		let mut pos = 0_usize;
		for (idx, &(ino, ft, name)) in items.iter().enumerate() {
			let rec_len = if idx + 1 == items.len() {
				block.len() - pos
			} else {
				(8 + name.len() + 3) & !3
			};
			block[pos..pos + 4].copy_from_slice(&ino.to_le_bytes());
			block[pos + 4..pos + 6].copy_from_slice(&u16::try_from(rec_len).unwrap().to_le_bytes());
			block[pos + 6] = u8::try_from(name.len()).unwrap();
			block[pos + 7] = ft;
			block[pos + 8..pos + 8 + name.len()].copy_from_slice(name);
			pos += rec_len;
		}
	}

	#[test]
	fn parses_synthetic_vhdx_ext4_tree_and_computes_exact_slack() {
		let raw = build_synthetic_vhdx_with_ext4();
		let host_len = raw.len() as u64; // 5 MiB
		let mut vhdx = VhdxImage::open_stream(Cursor::new(raw), host_len).expect("valid synthetic VHDX");
		assert_eq!(vhdx.geometry.present_payload_blocks, 2);
		assert_eq!(vhdx.geometry.bat_allocated_payload_bytes, 2 * 1024 * 1024);

		let (part_off, part_len) = vhdx.locate_ext4_partition().expect("locate raw ext4");
		assert_eq!(part_off, 0);

		let (tree, sb, _) =
			scan_ext4_standalone(&mut vhdx, part_off, part_len, "synth.vhdx::/".to_owned(), 1_797_820_000).expect("parse ext4 tree");
		assert_eq!(sb.volume_label, "Ubuntu");
		assert_eq!(sb.used_bytes, 100 * 4096); // 400 KiB used vs 5 MiB host file!

		let summary = VhdxSlackSummary {
			host_allocated_bytes: host_len,
			guest_used_bytes: Some(sb.used_bytes),
			has_valid_vhdx_signature: true,
		};
		assert_eq!(summary.reclaimable_slack_bytes(), Some(host_len - 409_600));

		// Check that `/app/target` inside ext4 was automatically tagged RustCargoTarget!
		let target_id = (0..tree.len())
			.map(|i| NodeId(u32::try_from(i).unwrap()))
			.find(|&id| tree.node_name(id) == "target")
			.expect("found /app/target inside guest ext4");
		assert_eq!(tree.category[target_id.0 as usize], ReclaimCategory::RegenerableCache);
		assert_eq!(tree.evidence[target_id.0 as usize], ClassificationEvidence::RustCargoTarget);
		assert_eq!(tree.allocated_bytes[target_id.0 as usize], 204_800);
	}
}

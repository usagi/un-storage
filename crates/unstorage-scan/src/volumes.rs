//! Cross-platform 100% Safe Rust (`#![forbid(unsafe_code)]`) system storage volume & WSL2 virtual-disk discovery,
//! with physical-drive deduplication and cloud/virtual mirror detection.
//!
//! Solves a critical real-world desktop storage accuracy problem:
//! - Virtual/cloud filesystem mounts (such as Windows `Google DriveFS` mounts `G:\`, `H:\` or Linux bind mounts)
//!   often report the host cache drive's full capacity (`1.82 TiB`) multiple times.
//! - [`discover_system_storage_report`] queries non-elevated volume serials, labels, and remote-storage flags
//!   to separate **unique physical local drives** from **cloud/virtual mirrors** and **WSL2 `.vhdx` images**
//!   so machine-wide total/used/free storage is never inflated.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use unstorage_core::{pick, say};

use crate::wsl::{DiscoveredVhdx, discover_wsl_vhdx_files};

/// Kind of storage target surfaced in the System Storage Overview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemTargetKind {
	/// Mounted physical or logical OS filesystem volume (`C:\`, `R:\`, `/`, etc.).
	MountedVolume,
	/// Windows WSL2 / Hyper-V / Docker `.vhdx` virtual disk image residing on a host volume.
	VirtualDiskImage { label: String },
}

/// Capacity and usage snapshot of a single system volume or virtual disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemStorageEntry {
	pub path: PathBuf,
	pub kind: SystemTargetKind,
	/// Total capacity in bytes (for `.vhdx`, host physical allocated bytes).
	pub total_bytes: u64,
	/// Currently used bytes on the volume (for uninspected `.vhdx`, equals host physical size until inspected).
	pub used_bytes: u64,
	/// Available free bytes on the volume (`0` for `.vhdx` until guest `ext4` slack is inspected).
	pub free_bytes: u64,
}

impl SystemStorageEntry {
	/// Usage ratio in `0.0..=1.0`.
	#[must_use]
	#[allow(clippy::cast_precision_loss)]
	pub fn used_fraction(&self) -> f32 {
		if self.total_bytes == 0 {
			0.0
		} else {
			(self.used_bytes as f32 / self.total_bytes as f32).clamp(0.0, 1.0)
		}
	}
}

/// Physical backing classification used to prevent double-counting virtual/cloud mounts or `.vhdx` files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VolumeBackingKind {
	/// Unique physical/local partition counted toward machine physical capacity.
	PhysicalLocal,
	/// Another mount of a partition that is already counted, such as a btrfs subvolume for `/home`.
	SameDisk,
	/// Cloud sync virtual drive (`DriveFS` / `Supports Remote Storage`) or duplicate serial mirror.
	CloudOrVirtualMount,
	/// Virtual disk image file (`.vhdx`) stored inside an already-counted host partition.
	VirtualDiskFile,
}

/// Enriched volume descriptor pairing [`SystemStorageEntry`] with deduplication identity & metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailedStorageEntry {
	pub entry: SystemStorageEntry,
	pub backing: VolumeBackingKind,
	/// Stable volume identity key (Windows serial `82EF-D5A7` or Unix block device `/dev/nvme0n1p2`) used for same-volume checks.
	pub volume_identity: Option<String>,
	pub volume_label: Option<String>,
	pub filesystem: Option<String>,
	pub counted_in_physical_total: bool,
}

impl DetailedStorageEntry {
	/// What this storage is called on screen, in the language chosen now.
	#[must_use]
	pub fn display_name(&self) -> String {
		let label = match &self.entry.kind {
			SystemTargetKind::VirtualDiskImage { label } => return say!("WSL2 / 仮想ディスク: {label}", "WSL2 / virtual disk: {label}"),
			SystemTargetKind::MountedVolume => self.volume_label.as_deref().filter(|l| !l.is_empty()),
		};
		let kind = match self.backing {
			VolumeBackingKind::SameDisk => pick("場所", "Folder"),
			VolumeBackingKind::CloudOrVirtualMount => pick("仮想/クラウド", "Virtual/cloud"),
			_ => pick("ドライブ", "Drive"),
		};
		let root = self.entry.path.display();
		label.map_or_else(|| format!("{kind} {root}"), |label| format!("{kind} {root} ({label})"))
	}
}

/// Deduplicated machine-wide storage inventory separating true physical capacity from virtual mounts and `.vhdx` files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemStorageReport {
	pub entries: Vec<DetailedStorageEntry>,
	pub physical_drive_count: usize,
	pub virtual_mount_count: usize,
	pub vhdx_count: usize,
	pub physical_total_bytes: u64,
	pub physical_used_bytes: u64,
	pub physical_free_bytes: u64,
	pub vhdx_host_allocated_bytes: u64,
}

/// Enumerates all mounted drives on the machine plus discovered WSL2 `.vhdx` virtual disks (backwards-compatible list).
#[must_use]
pub fn discover_system_storage() -> Vec<SystemStorageEntry> {
	discover_system_storage_report().entries.into_iter().map(|d| d.entry).collect()
}

/// Enumerates all system storage targets with physical-drive deduplication and cloud/virtual mount detection.
#[must_use]
pub fn discover_system_storage_report() -> SystemStorageReport {
	let mut entries = discover_detailed_volumes();
	let mut vhdx_count = 0_usize;
	let mut vhdx_host_bytes = 0_u64;

	for DiscoveredVhdx {
		label,
		path,
		host_file_bytes,
	} in discover_wsl_vhdx_files()
	{
		if host_file_bytes > 0 {
			vhdx_count += 1;
			vhdx_host_bytes = vhdx_host_bytes.saturating_add(host_file_bytes);
			entries.push(DetailedStorageEntry {
				entry: SystemStorageEntry {
					path,
					kind: SystemTargetKind::VirtualDiskImage { label },
					total_bytes: host_file_bytes,
					used_bytes: host_file_bytes,
					free_bytes: 0,
				},
				backing: VolumeBackingKind::VirtualDiskFile,
				volume_identity: None,
				volume_label: None,
				filesystem: Some("ext4 (VHDX)".to_owned()),
				counted_in_physical_total: false,
			});
		}
	}

	let mut physical_drive_count = 0_usize;
	let mut virtual_mount_count = 0_usize;
	let mut physical_total_bytes = 0_u64;
	let mut physical_used_bytes = 0_u64;
	let mut physical_free_bytes = 0_u64;

	for item in &entries {
		match item.backing {
			VolumeBackingKind::PhysicalLocal if item.counted_in_physical_total => {
				physical_drive_count += 1;
				physical_total_bytes = physical_total_bytes.saturating_add(item.entry.total_bytes);
				physical_used_bytes = physical_used_bytes.saturating_add(item.entry.used_bytes);
				physical_free_bytes = physical_free_bytes.saturating_add(item.entry.free_bytes);
			}
			VolumeBackingKind::PhysicalLocal | VolumeBackingKind::CloudOrVirtualMount => {
				virtual_mount_count += 1;
			}
			VolumeBackingKind::SameDisk | VolumeBackingKind::VirtualDiskFile => {}
		}
	}

	SystemStorageReport {
		entries,
		physical_drive_count,
		virtual_mount_count,
		vhdx_count,
		physical_total_bytes,
		physical_used_bytes,
		physical_free_bytes,
		vhdx_host_allocated_bytes: vhdx_host_bytes,
	}
}

/// Returns a comparable volume identity string for `path` (e.g., Windows uppercase drive letter or volume serial,
/// or Unix block device / mount point) so callers can detect same-volume moves reliably.
#[must_use]
pub fn query_volume_identity(path: &Path) -> Option<String> {
	#[cfg(windows)]
	{
		let probe = existing_ancestor(path);
		let canon = std::fs::canonicalize(probe).unwrap_or_else(|_| path.to_path_buf());
		let s = canon.to_string_lossy();
		let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
		let bytes = stripped.as_bytes();
		if bytes.len() >= 2 && bytes[1] == b':' {
			let letter = char::from(bytes[0].to_ascii_uppercase());
			if let Some((_, Some(serial))) = query_windows_vol_label_and_serial(letter) {
				return Some(serial);
			}
			return Some(format!("{letter}:"));
		}
		None
	}
	#[cfg(not(windows))]
	{
		let probe = existing_ancestor(path);
		let out = Command::new("df").args(["-B1", "-P"]).arg(probe).output().ok()?;
		if !out.status.success() {
			return None;
		}
		let line = String::from_utf8_lossy(&out.stdout).lines().nth(1)?.to_owned();
		let cols: Vec<&str> = line.split_whitespace().collect();
		cols.first().map(|fs| (*fs).to_owned())
	}
}

/// Queries `(total_bytes, free_bytes)` for the volume containing `path` (resolving to the nearest existing ancestor if `path` does not exist yet).
#[must_use]
pub fn query_volume_space(path: &Path) -> Option<(u64, u64)> {
	let probe = existing_ancestor(path);
	#[cfg(windows)]
	{
		let canon = std::fs::canonicalize(probe).unwrap_or_else(|_| probe.to_path_buf());
		let s = canon.to_string_lossy();
		let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
		let bytes = stripped.as_bytes();
		if bytes.len() >= 2 && bytes[1] == b':' {
			let drive_root = format!("{}:\\", char::from(bytes[0].to_ascii_uppercase()));
			return query_windows_diskfree(Path::new(&drive_root));
		}
		query_windows_diskfree(probe)
	}
	#[cfg(not(windows))]
	{
		query_unix_df_single(probe)
	}
}

fn existing_ancestor(mut path: &Path) -> &Path {
	while !path.exists() {
		let Some(parent) = path.parent() else {
			break;
		};
		if parent.as_os_str().is_empty() {
			break;
		}
		path = parent;
	}
	path
}

#[cfg(windows)]
#[derive(Debug)]
struct WinProbe {
	letter: char,
	root: String,
	total: u64,
	free: u64,
	label: Option<String>,
	serial: Option<String>,
	filesystem: Option<String>,
	supports_remote_storage: bool,
}

#[cfg(windows)]
fn discover_detailed_volumes() -> Vec<DetailedStorageEntry> {
	let letters: Vec<char> = (b'A'..=b'Z')
		.map(char::from)
		.filter(|&c| Path::new(&format!("{c}:\\")).exists())
		.collect();

	let probes: Vec<WinProbe> = std::thread::scope(|scope| {
		let handles: Vec<_> = letters
			.into_iter()
			.map(|letter| {
				scope.spawn(move || {
					let root = format!("{letter}:\\");
					let (total, free) = query_windows_diskfree(Path::new(&root))?;
					if total == 0 {
						return None;
					}
					let (label, serial) = query_windows_vol_label_and_serial(letter).unwrap_or((None, None));
					let (filesystem, remote) = query_windows_fsinfo_flags(letter);
					Some(WinProbe {
						letter,
						root,
						total,
						free,
						label,
						serial,
						filesystem,
						supports_remote_storage: remote,
					})
				})
			})
			.collect();
		handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
	});

	finalize_windows_probes(&probes)
}

#[cfg(windows)]
fn finalize_windows_probes(probes: &[WinProbe]) -> Vec<DetailedStorageEntry> {
	// Count how many drives share each serial number (e.g. multiple Google Drive accounts share `1983-1116`)
	let mut serial_counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
	for p in probes {
		if let Some(s) = p.serial.as_deref() {
			*serial_counts.entry(s).or_insert(0) += 1;
		}
	}

	let mut seen_physical_serials: HashSet<String> = HashSet::new();
	let mut physical_capacities: Vec<u64> = Vec::new();
	let mut out = Vec::with_capacity(probes.len());

	for p in probes {
		let shared_serial = p.serial.as_deref().is_some_and(|s| serial_counts.get(s).copied().unwrap_or(0) > 1);
		let mirrors_existing_capacity =
			p.letter != 'C' && (p.supports_remote_storage || shared_serial) && physical_capacities.contains(&p.total);
		let is_virtual = p.supports_remote_storage || shared_serial || mirrors_existing_capacity;

		let (backing, counted) = if is_virtual {
			(VolumeBackingKind::CloudOrVirtualMount, false)
		} else if let Some(ser) = &p.serial {
			if seen_physical_serials.insert(ser.clone()) {
				physical_capacities.push(p.total);
				(VolumeBackingKind::PhysicalLocal, true)
			} else {
				(VolumeBackingKind::CloudOrVirtualMount, false)
			}
		} else {
			physical_capacities.push(p.total);
			(VolumeBackingKind::PhysicalLocal, true)
		};

		out.push(DetailedStorageEntry {
			entry: SystemStorageEntry {
				path: PathBuf::from(&p.root),
				kind: SystemTargetKind::MountedVolume,
				total_bytes: p.total,
				used_bytes: p.total.saturating_sub(p.free),
				free_bytes: p.free,
			},
			backing,
			volume_identity: p.serial.clone().or_else(|| Some(format!("{}:", p.letter))),
			volume_label: p.label.clone(),
			filesystem: p.filesystem.clone(),
			counted_in_physical_total: counted,
		});
	}

	out
}

#[cfg(windows)]
fn query_windows_diskfree(drive_root: &Path) -> Option<(u64, u64)> {
	use std::os::windows::process::CommandExt;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;

	let out = Command::new("fsutil")
		.args(["volume", "diskfree"])
		.arg(drive_root)
		.creation_flags(CREATE_NO_WINDOW)
		.output()
		.ok()?;
	if !out.status.success() {
		return None;
	}
	parse_fsutil_diskfree_output(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(windows)]
fn query_windows_vol_label_and_serial(letter: char) -> Option<(Option<String>, Option<String>)> {
	use std::os::windows::process::CommandExt;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;

	let out = Command::new("cmd")
		.args(["/c", "vol", &format!("{letter}:")])
		.creation_flags(CREATE_NO_WINDOW)
		.output()
		.ok()?;
	if !out.status.success() {
		return None;
	}
	Some(parse_cmd_vol_output(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(windows)]
fn query_windows_fsinfo_flags(letter: char) -> (Option<String>, bool) {
	use std::os::windows::process::CommandExt;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;

	let Ok(out) = Command::new("fsutil")
		.args(["fsinfo", "volumeinfo", &format!("{letter}:")])
		.creation_flags(CREATE_NO_WINDOW)
		.output()
	else {
		return (None, false);
	};
	let text = String::from_utf8_lossy(&out.stdout);
	parse_fsutil_volumeinfo_flags(&text)
}

/// Parses `cmd /c vol X:` output across English and Japanese Windows locales, extracting `(label, serial_XXXX_XXXX)`.
#[must_use]
pub fn parse_cmd_vol_output(stdout: &str) -> (Option<String>, Option<String>) {
	let mut label = None;
	let mut serial = None;

	for raw_line in stdout.lines() {
		let line = raw_line.trim();
		if line.is_empty() {
			continue;
		}
		// Extract 4-hex-hyphen-4-hex serial token (e.g. `82EF-D5A7`) anywhere on a serial line
		for token in line.split_whitespace() {
			let cleaned = token.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != '-');
			if cleaned.len() == 9
				&& cleaned.as_bytes()[4] == b'-'
				&& cleaned[..4].chars().all(|c| c.is_ascii_hexdigit())
				&& cleaned[5..].chars().all(|c| c.is_ascii_hexdigit())
			{
				serial = Some(cleaned.to_ascii_uppercase());
			}
		}

		if label.is_none() && serial.is_none() {
			if let Some((_, after_is)) = line.split_once(" is ") {
				let trimmed = after_is.trim().trim_end_matches('.');
				if !trimmed.eq_ignore_ascii_case("no label") && !trimmed.is_empty() {
					label = Some(trimmed.to_owned());
				}
			} else if let Some((_, after_jp)) = line.split_once("ボリューム ラベルは ")
				&& let Some((lbl, _)) = after_jp.split_once(" です")
			{
				let trimmed = lbl.trim();
				if !trimmed.is_empty() {
					label = Some(trimmed.to_owned());
				}
			}
		}
	}
	(label, serial)
}

/// Parses `fsutil fsinfo volumeinfo X:` output (when readable without elevation) for filesystem name and `Remote Storage`.
#[must_use]
pub fn parse_fsutil_volumeinfo_flags(stdout: &str) -> (Option<String>, bool) {
	let mut fs_name = None;
	let mut remote = false;
	for line in stdout.lines() {
		let trimmed = line.trim();
		if trimmed.contains("Remote Storage") || trimmed.contains("リモート 記憶域") || trimmed.contains("リモート ストレージ")
		{
			remote = true;
		}
		if let Some((lhs, rhs)) = trimmed.split_once(':')
			&& (lhs.contains("File System Name") || lhs.contains("ファイル システム名"))
		{
			let val = rhs.trim();
			if !val.is_empty() {
				fs_name = Some(val.to_owned());
			}
		}
	}
	(fs_name, remote)
}

/// Parses `fsutil volume diskfree` output independent of Windows display language.
/// Line 0 after `:` is caller free bytes; Line 1 after `:` is total volume bytes.
#[must_use]
pub fn parse_fsutil_diskfree_output(stdout: &str) -> Option<(u64, u64)> {
	let mut nums = Vec::with_capacity(3);
	for line in stdout.lines() {
		let Some((_, rhs)) = line.split_once(':') else {
			continue;
		};
		let before_paren = rhs.split('(').next().unwrap_or(rhs);
		let digits: String = before_paren.chars().filter(char::is_ascii_digit).collect();
		if !digits.is_empty()
			&& let Ok(val) = digits.parse::<u64>()
		{
			nums.push(val);
			if nums.len() >= 2 {
				break;
			}
		}
	}
	if nums.len() >= 2 {
		let free_bytes = nums[0];
		let total_bytes = nums[1];
		Some((total_bytes, free_bytes))
	} else {
		None
	}
}

#[cfg(not(windows))]
fn discover_detailed_volumes() -> Vec<DetailedStorageEntry> {
	let Ok(out) = Command::new("df").args(["-B1", "-P"]).output() else {
		return Vec::new();
	};
	// `df` reports failure when even one mount cannot be asked; the others it listed are still right.
	parse_posix_df_detailed(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(windows))]
fn query_unix_df_single(path: &Path) -> Option<(u64, u64)> {
	let out = Command::new("df").args(["-B1", "-P"]).arg(path).output().ok()?;
	if !out.status.success() {
		return None;
	}
	// An explicit destination may be on tmpfs even though the disk overview omits it.
	let stdout = String::from_utf8_lossy(&out.stdout);
	let (_, [total, _, available], _) = split_posix_df_line(stdout.lines().nth(1)?)?;
	(total > 0 && available <= total).then_some((total, available))
}

/// Parses `df -B1 -P` POSIX 1-byte output, filtering pseudo-filesystems.
#[must_use]
pub fn parse_posix_df_output(stdout: &str) -> Vec<SystemStorageEntry> {
	parse_posix_df_detailed(stdout).into_iter().map(|d| d.entry).collect()
}

/// Splits one `df -B1 -P` line into its source, `[total, used, available]` and mount point. Both names may hold spaces,
/// so the line is read outward from the first three numbers that a percentage follows.
fn split_posix_df_line(line: &str) -> Option<(&str, [u64; 3], &str)> {
	let mut words = Vec::new();
	let mut at = 0;
	for word in line.split_whitespace() {
		let start = at + line[at..].find(word)?;
		at = start + word.len();
		words.push((start, word));
	}
	let first = (1..words.len().checked_sub(4)?).find(|&i| {
		words[i..i + 3].iter().all(|(_, w)| w.parse::<u64>().is_ok())
			&& words[i + 3].1.strip_suffix('%').is_some_and(|n| n.parse::<u64>().is_ok())
	})?;
	let number = |i: usize| words[first + i].1.parse::<u64>().ok();
	Some((
		line[..words[first].0].trim(),
		[number(0)?, number(1)?, number(2)?],
		line[words[first + 4].0..].trim_end(),
	))
}

/// Parses `df -B1 -P` output and deduplicates secondary bind mounts sharing the same block device.
#[must_use]
pub fn parse_posix_df_detailed(stdout: &str) -> Vec<DetailedStorageEntry> {
	let mut seen_devices: HashSet<String> = HashSet::new();
	let mut out = Vec::new();
	for line in stdout.lines().skip(1) {
		let Some((fs_dev, [total, used, avail], mount)) = split_posix_df_line(line) else {
			continue;
		};
		if matches!(fs_dev, "tmpfs" | "devtmpfs" | "udev" | "overlay" | "squashfs" | "none")
			|| mount.starts_with("/proc")
			|| mount.starts_with("/sys")
			|| mount.starts_with("/run")
			|| mount.starts_with("/snap")
			|| matches!(mount, "/efi" | "/boot/efi")
		{
			continue;
		}
		if total == 0 {
			continue;
		}
		let is_network_or_virtual = fs_dev.contains(':') || fs_dev.starts_with("//") || !fs_dev.starts_with('/');
		let is_first_for_dev = seen_devices.insert(fs_dev.to_owned());
		let (backing, counted) = if is_network_or_virtual {
			(VolumeBackingKind::CloudOrVirtualMount, false)
		} else if !is_first_for_dev {
			(VolumeBackingKind::SameDisk, false)
		} else {
			(VolumeBackingKind::PhysicalLocal, true)
		};

		out.push(DetailedStorageEntry {
			entry: SystemStorageEntry {
				path: PathBuf::from(mount),
				kind: SystemTargetKind::MountedVolume,
				total_bytes: total,
				used_bytes: used,
				free_bytes: avail,
			},
			backing,
			volume_identity: Some(fs_dev.to_owned()),
			volume_label: None,
			filesystem: None,
			counted_in_physical_total: counted,
		});
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_fsutil_vol_serials_and_deduplicates_bind_and_cloud_mounts() {
		let en = "\
Total free bytes                :   146,257,903,616 (136.2 GB)
Total bytes                     : 1,999,182,491,648 (  1.8 TB)
Total quota free bytes          :   146,257,903,616 (136.2 GB)
";
		let ja = "\
空きバイト総数                  :   146,257,903,616 (136.2 GB)
バイト総数                      : 1,999,182,491,648 (  1.8 TB)
クォータ空きバイト総数          :   146,257,903,616 (136.2 GB)
";
		assert_eq!(parse_fsutil_diskfree_output(en), Some((1_999_182_491_648, 146_257_903_616)));
		assert_eq!(parse_fsutil_diskfree_output(ja), Some((1_999_182_491_648, 146_257_903_616)));

		let vol_c = " Volume in drive C has no label.\n Volume Serial Number is 82EF-D5A7\n";
		let vol_r = " Volume in drive R is READMOSTLY_ASSETS\n Volume Serial Number is C865-10B9\n";
		assert_eq!(parse_cmd_vol_output(vol_c), (None, Some("82EF-D5A7".to_owned())));
		assert_eq!(
			parse_cmd_vol_output(vol_r),
			(Some("READMOSTLY_ASSETS".to_owned()), Some("C865-10B9".to_owned()))
		);

		let gdrive_info = "File System Name : FAT32\nSupports Remote Storage\n";
		assert_eq!(parse_fsutil_volumeinfo_flags(gdrive_info), (Some("FAT32".to_owned()), true));

		// Unix df with secondary bind mount of `/dev/nvme0n1p2` must count physical device once!
		let df = "\
Filesystem     1048576-blocks         Used    Available Capacity Mounted on
/dev/nvme0n1p2  1000000000000 600000000000 400000000000      60% /
/dev/nvme0n1p2  1000000000000 600000000000 400000000000      60% /srv/bind
drivefs         1000000000000 600000000000 400000000000      60% /mnt/cloud
/dev/nvme0n1p1     1071628288      6608896   1065019392       1% /boot/efi
/dev/sda1        500000000000 100000000000 400000000000      20% /media/me/My  Photos 2026
//nas/Family Share 900000000000 100000000000 800000000000    12% /mnt/nas
/dev/loop9                  -            -            -       -% /odd
";
		let detailed = parse_posix_df_detailed(df);
		assert_eq!(detailed.len(), 5);
		assert!(detailed[0].counted_in_physical_total);
		assert!(!detailed[1].counted_in_physical_total, "bind mount must not double-count");
		assert_eq!(detailed[1].backing, VolumeBackingKind::SameDisk);
		assert!(!detailed[2].counted_in_physical_total, "virtual fs must not inflate physical total");
		assert_eq!(detailed[3].entry.path, Path::new("/media/me/My  Photos 2026"));
		assert!(detailed[3].counted_in_physical_total);
		assert_eq!(detailed[4].volume_identity.as_deref(), Some("//nas/Family Share"));
		assert_eq!(detailed[4].backing, VolumeBackingKind::CloudOrVirtualMount);
	}
}

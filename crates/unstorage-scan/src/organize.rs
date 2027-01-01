//! Checked, local, same-volume moves for the interactive folder organizer.
use crate::{
	archive,
	executor::{is_symlink_or_reparse, refuse_protected_path},
	scanned::stamp_of,
};
use std::{
	fs, io,
	path::{Component, Path},
};
use unstorage_core::{ArenaTree, NodeFlags as F, NodeId, pick};

/// Identity retained between preview, move and undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMark {
	number: u64,
	stamp: u32,
	len: u64,
	device: Option<u64>,
}

fn changed() -> String {
	pick("変更済み、リンク、または保護対象です", "Changed, linked or protected").to_owned()
}

/// Reject redirection through a linked folder, including junctions and cloud placeholders.
/// # Errors
/// Returns an error for missing or redirected folders.
pub fn plain_folder(path: &Path) -> Result<(), String> {
	if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
		return Err(changed());
	}
	for dir in path.ancestors() {
		let m = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
		if !m.is_dir() || is_symlink_or_reparse(&m) {
			return Err(changed());
		}
	}
	Ok(())
}

impl FileMark {
	/// Stable fields in the local organizer journal. Always check against live metadata before moving.
	#[must_use]
	pub const fn record(&self) -> (u64, u32, u64, Option<u64>) {
		(self.number, self.stamp, self.len, self.device)
	}
	#[must_use]
	pub const fn from_record((number, stamp, len, device): (u64, u32, u64, Option<u64>)) -> Self {
		Self {
			number,
			stamp,
			len,
			device,
		}
	}

	fn read(path: &Path, single: bool) -> Result<Self, String> {
		refuse_protected_path(path)?;
		plain_folder(path.parent().ok_or_else(changed)?)?;
		let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
		if !m.is_file() || is_symlink_or_reparse(&m) {
			return Err(changed());
		}
		#[cfg(windows)]
		{
			use std::os::windows::fs::MetadataExt;
			if m.file_attributes() & (0x1000 | 0x40000 | 0x0040_0000) != 0
				|| single && archive::identity(path).is_none_or(|(_, links)| links != 1)
			{
				return Err(changed());
			}
		}
		#[cfg(unix)]
		if single && std::os::unix::fs::MetadataExt::nlink(&m) != 1 {
			return Err(changed());
		}
		Ok(Self {
			number: archive::number(path, &m).ok_or_else(changed)?,
			stamp: stamp_of(&m),
			len: m.len(),
			device: archive::device(&m),
		})
	}

	/// Returns a mark only for an ordinary file matching a live scan.
	/// # Errors
	/// Rejects stale records, links, virtual nodes and protected entries.
	pub fn scanned(t: &ArenaTree, id: NodeId) -> Result<Self, String> {
		let i = id.0 as usize;
		if i >= t.len()
			|| t.stamp[i] == 0
			|| t.first_child[i].is_some()
			|| t.is_virtual_guest_node(id)
			|| t.flags[id.0 as usize].covers_managed_data()
			|| t.is_protected_or_inside_protected(id)
			|| [
				F::IS_CLOUD_PLACEHOLDER,
				F::IS_HARDLINK_DEDUPED,
				F::IS_SYMLINK_OR_JUNCTION,
				F::IS_DIR,
				F::ACCESS_DENIED,
			]
			.iter()
			.any(|&f| t.flags[i].contains(f))
		{
			return Err(changed());
		}
		let path = t.node_path(id);
		let mark = Self::read(Path::new(&path), true)?;
		if t.stamp[i] != mark.stamp || t.logical_bytes[i] != mark.len {
			return Err(changed());
		}
		Ok(mark)
	}

	/// # Errors
	/// Fails when the file is no longer the sole name of the original object.
	pub fn check(&self, path: &Path) -> Result<(), String> {
		if Self::read(path, true)? == *self { Ok(()) } else { Err(changed()) }
	}

	/// Moves a single regular file without replacing an existing name.
	/// # Errors
	/// Refuses changed sources, links, other volumes, and destination collisions.
	pub fn move_to(&self, from: &Path, to: &Path) -> Result<(), String> {
		let rules = unstorage_core::protection::Protection::load();
		if rules.blocks(from, true) || rules.blocks(to, true) {
			return Err(pick("保護設定のため移動できません。", "Protected path. Move cancelled.").into());
		}
		crate::disposal::check_owner(from)?;
		crate::disposal::check_owner(to)?;
		refuse_protected_path(to)?;
		plain_folder(to.parent().ok_or_else(changed)?)?;
		self.check(from)?;
		move_new(self, from, to).map_err(|e| e.to_string())
	}
}

#[cfg(target_os = "linux")]
fn move_new(_: &FileMark, from: &Path, to: &Path) -> io::Result<()> {
	use rustix::fs::{CWD, RenameFlags, renameat_with};
	renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
	Ok(())
}

#[cfg(not(target_os = "linux"))]
fn move_new(mark: &FileMark, from: &Path, to: &Path) -> io::Result<()> {
	// Create only if absent. Leave both names if either side changes during the operation.
	fs::hard_link(from, to)?;
	if ![from, to].iter().all(|p| FileMark::read(p, false).as_ref() == Ok(mark)) {
		return Err(io::Error::other(changed()));
	}
	fs::remove_file(from)
}

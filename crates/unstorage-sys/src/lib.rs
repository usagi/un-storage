//! Synchronous read-only Windows volume operations.
#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::{
	fs::{File, OpenOptions},
	io,
	os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
	path::Path,
	ptr,
};
use windows_sys::Win32::{
	Storage::FileSystem::{
		BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
		GetFileInformationByHandle,
	},
	System::{
		IO::DeviceIoControl,
		Ioctl::{FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL},
	},
};

/// Returns the volume serial and file reference, without following the final link.
///
/// # Errors
/// Returns an error for inaccessible paths and reparse points.
pub fn identity(path: &Path) -> io::Result<(u32, u64)> {
	let file = OpenOptions::new()
		.access_mode(0)
		.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
		.open(path)?;
	let mut info = BY_HANDLE_FILE_INFORMATION::default();
	// SAFETY: the handle remains open and the call fills a single writable structure synchronously.
	if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
		return Err(io::Error::last_os_error());
	}
	if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
		return Err(io::ErrorKind::InvalidInput.into());
	}
	Ok((
		info.dwVolumeSerialNumber,
		u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
	))
}

pub struct Journal(File);
impl Journal {
	/// # Errors
	/// Returns an error for invalid letters or unavailable volumes.
	pub fn open(letter: char) -> io::Result<Self> {
		if !letter.is_ascii_alphabetic() {
			return Err(io::ErrorKind::InvalidInput.into());
		}
		OpenOptions::new()
			.access_mode(windows_sys::Win32::Storage::FileSystem::FILE_TRAVERSE)
			.custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
			.open(format!(r"{letter}:\"))
			.map(Self)
	}
	/// Resolve a parent file reference to its current DOS path with the caller's rights.
	///
	/// # Errors
	/// Deleted, inaccessible and non-DOS parents cannot be used for a partial refresh.
	pub fn parent_path(&self, reference: u64) -> io::Result<std::path::PathBuf> {
		use std::os::windows::{ffi::OsStringExt, io::FromRawHandle};
		use windows_sys::Win32::{
			Foundation::INVALID_HANDLE_VALUE,
			Storage::FileSystem::{
				FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType,
				GetFinalPathNameByHandleW, OpenFileById,
			},
		};
		let desc = FILE_ID_DESCRIPTOR {
			dwSize: u32::try_from(size_of::<FILE_ID_DESCRIPTOR>()).map_err(|_| io::ErrorKind::InvalidData)?,
			Type: FileIdType,
			Anonymous: FILE_ID_DESCRIPTOR_0 {
				FileId: reference.cast_signed(),
			},
		};
		// SAFETY: FileIdType selects the initialized FileId member. Both inputs remain valid during the call.
		let handle = unsafe {
			OpenFileById(
				self.0.as_raw_handle(),
				&raw const desc,
				0,
				FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
				ptr::null(),
				FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
			)
		};
		if handle == INVALID_HANDLE_VALUE {
			return Err(io::Error::last_os_error());
		}
		// SAFETY: the successful call returned a fresh handle whose ownership is transferred exactly once.
		let file = unsafe { File::from_raw_handle(handle) };
		let mut path = vec![0u16; 32768];
		// SAFETY: capacity is given in UTF-16 units. The owning file outlives the call.
		let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), 32768, 0) } as usize;
		if n == 0 {
			return Err(io::Error::last_os_error());
		}
		if n >= path.len() || n < 7 || !path.starts_with(&[92, 92, 63, 92]) || path[5] != 58 {
			return Err(io::ErrorKind::InvalidData.into());
		}
		Ok(std::ffi::OsString::from_wide(&path[4..n]).into())
	}
	fn request(&self, code: u32, input: &[u8], out: &mut [u8]) -> io::Result<usize> {
		let mut written = 0;
		let n = u32::try_from(out.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
		let len = u32::try_from(input.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
		let ip = if input.is_empty() { ptr::null() } else { input.as_ptr().cast() };
		// SAFETY: only the two synchronous read controls below are permitted. The file is
		// not overlapped, both buffers live through the call and their lengths fit DWORD.
		if unsafe {
			DeviceIoControl(
				self.0.as_raw_handle(),
				code,
				ip,
				len,
				out.as_mut_ptr().cast(),
				n,
				&raw mut written,
				ptr::null_mut(),
			)
		} == 0
		{
			return Err(io::Error::last_os_error());
		}
		if written > n {
			return Err(io::ErrorKind::InvalidData.into());
		}
		Ok(written as usize)
	}
	/// # Errors
	/// The volume must have an accessible, active change journal.
	pub fn query(&self, out: &mut [u8]) -> io::Result<usize> {
		self.request(FSCTL_QUERY_USN_JOURNAL, &[], out)
	}
	/// # Errors
	/// Fails if the journal rolled over, changed, or cannot be read.
	pub fn read(&self, id: u64, start: i64, out: &mut [u8]) -> io::Result<usize> {
		// READ_USN_JOURNAL_DATA_V1, including zeroed padding. No wait and no filtering by reason.
		let mut input = [0u8; 48];
		input[..8].copy_from_slice(&start.to_le_bytes());
		input[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
		input[32..40].copy_from_slice(&id.to_le_bytes());
		input[40..42].copy_from_slice(&2u16.to_le_bytes());
		input[42..44].copy_from_slice(&3u16.to_le_bytes());
		self.request(FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, &input, out)
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn rejects_non_drive() {
		assert!(Journal::open('/').is_err());
	}
	#[test]
	#[ignore = "requires a local NTFS volume with an active journal"]
	fn live() {
		let root = std::env::current_dir().unwrap();
		let (_, parent) = identity(&root).unwrap();
		let j = Journal::open(root.to_str().unwrap().chars().next().unwrap()).unwrap();
		assert_eq!(j.parent_path(parent).unwrap(), root);
		let mut buf = vec![0; 65536];
		assert!(j.query(&mut buf).unwrap() >= 24);
		let id = u64::from_le_bytes(buf[0..8].try_into().unwrap());
		let next = i64::from_le_bytes(buf[16..24].try_into().unwrap());
		let test = root.join(format!("journal-probe-{}", std::process::id()));
		drop(File::create_new(&test).unwrap());
		std::fs::remove_file(test).unwrap();
		let count = j.read(id, next, &mut buf).unwrap();
		assert!(buf[..count].windows(8).any(|b| b == parent.to_le_bytes()));
	}
}

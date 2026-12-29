//! Record intended moves before touching files. A missing or changed destination is never restored.
use super::*;
use sha2::{Digest as _, Sha256};
use std::io::Write as _;

type Entry = (PathBuf, PathBuf, (u64, u32, u64, Option<u64>));
pub(super) struct Journal {
	path: PathBuf,
	_lock: File,
}
fn location(scope: &Path) -> Result<PathBuf, String> {
	let base = super::super::super::persistence::app_data_dir()
		.ok_or_else(|| tr("履歴の保存先がありません", "History location unavailable").to_string())?;
	Ok(base
		.join("organizer")
		.join(format!("{:x}.json", Sha256::digest(scope.as_os_str().as_encoded_bytes()))))
}
pub(super) fn exists(scope: &Path) -> bool {
	location(scope).is_ok_and(|p| p.metadata().is_ok_and(|m| m.len() > 2))
}
pub(super) fn read(scope: &Path) -> Result<Vec<Transfer>, String> {
	let bytes = match fs::read(location(scope)?) {
		Ok(bytes) => bytes,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
		Err(e) => return Err(e.to_string()),
	};
	decode(&bytes, scope)
}
fn decode(bytes: &[u8], scope: &Path) -> Result<Vec<Transfer>, String> {
	let entries: Vec<Entry> = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
	entries
		.into_iter()
		.map(|(from, to, mark)| {
			if !from.is_absolute()
				|| from.parent() == Some(scope)
				|| (from.parent().and_then(Path::parent) != Some(scope) && from.file_name() != to.file_name())
				|| to.parent() != Some(scope)
				|| [from.as_path(), to.as_path()]
					.iter()
					.any(|p| p.components().any(|c| c == std::path::Component::ParentDir) || p.file_name().is_none())
			{
				return Err("Invalid undo scope".into());
			}
			Ok(Transfer {
				from,
				to,
				mark: FileMark::from_record(mark),
			})
		})
		.collect()
}
impl Journal {
	pub(super) fn open(scope: &Path) -> Result<Self, String> {
		let path = location(scope)?;
		let base = path.parent().unwrap();
		fs::create_dir_all(base).map_err(|e| e.to_string())?;
		plain_folder(base)?;
		let lock = File::options()
			.read(true)
			.write(true)
			.create(true)
			.truncate(false)
			.open(path.with_extension("lock"))
			.map_err(|e| e.to_string())?;
		lock.try_lock().map_err(|e| e.to_string())?;
		Ok(Self { path, _lock: lock })
	}
	pub(super) fn save(&self, history: &[Transfer]) -> Result<(), String> {
		let tmp = self.path.with_extension(format!("{}.tmp", std::process::id()));
		let entries: Vec<_> = history.iter().map(|t| (&t.from, &t.to, t.mark.record())).collect();
		let bytes = serde_json::to_vec(&entries).map_err(|e| e.to_string())?;
		let mut file = File::options().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?;
		let result = file.write_all(&bytes).and_then(|()| file.sync_all());
		drop(file);
		if let Err(e) = result.and_then(|()| fs::rename(&tmp, &self.path)) {
			let _ = fs::remove_file(tmp);
			return Err(e.to_string());
		}
		Ok(())
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn survives_restart_but_never_replays_outside_the_scope() {
		let scope = std::env::current_dir().unwrap();
		let mark = (123u64, 456u32, 789u64, None::<u64>);
		let bytes = serde_json::to_vec(&[(scope.join("album/a.jpg"), scope.join("a.jpg"), mark)]).unwrap();
		assert_eq!(decode(&bytes, &scope).unwrap()[0].mark.record(), mark);
		assert!(decode(&bytes, &scope.join("other")).is_err());
		assert!(decode(&bytes[..bytes.len() / 2], &scope).is_err());
	}
}

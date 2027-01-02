//! Record intended moves before touching files. A missing or changed destination is never restored.
use super::*;
use sha2::{Digest as _, Sha256};
use std::io::{Read as _, Write as _};

type Entry = (PathBuf, PathBuf, (u64, u32, u64, Option<u64>));
pub(in crate::observatory::survey) struct Journal {
	path: PathBuf,
	lock: File,
}
impl Drop for Journal {
	fn drop(&mut self) {
		// A concurrent fork can retain the open file description until exec.
		let _ = self.lock.unlock();
	}
}
pub(super) fn location(scope: &Path) -> Result<PathBuf, String> {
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
		Self::at(path)
	}
	pub(super) fn board_path() -> Result<PathBuf, String> {
		Ok(location(Path::new("board"))?.with_file_name("workbench-v1.json"))
	}
	pub(in crate::observatory::survey) fn at(path: PathBuf) -> Result<Self, String> {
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
		Ok(Self { path, lock })
	}
	pub(super) fn save(&self, history: &[Transfer]) -> Result<(), String> {
		let entries: Vec<_> = history.iter().map(|t| (&t.from, &t.to, t.mark.record())).collect();
		self.write(&serde_json::to_vec(&entries).map_err(|e| e.to_string())?)
	}

	pub(in crate::observatory::survey) fn write(&self, bytes: &[u8]) -> Result<(), String> {
		let tmp = self.path.with_extension(format!("{}.tmp", std::process::id()));
		let mut file = File::options().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?;
		let result = file.write_all(bytes).and_then(|()| file.sync_all());
		drop(file);
		if let Err(e) = result.and_then(|()| fs::rename(&tmp, &self.path)) {
			let _ = fs::remove_file(tmp);
			return Err(e.to_string());
		}
		#[cfg(unix)]
		File::open(self.path.parent().unwrap())
			.and_then(|dir| dir.sync_all())
			.map_err(|e| e.to_string())?;
		Ok(())
	}
}

const DRAFT_LIMIT: u64 = 16 * 1024 * 1024;

fn too_large() -> String {
	tr(
		"下書きが 16 MiB を超えます。範囲を絞ってください。",
		"Draft exceeds 16 MiB. Choose a smaller scope.",
	)
	.into()
}

type DraftRow = (Entry, bool);

pub(super) fn save_draft(scope: &Path, rows: &[Id], moves: &HashMap<Id, Transfer>, excluded: &HashSet<Id>) -> Result<(), String> {
	let mut journal = Journal::open(scope)?;
	journal.path.set_extension("draft");
	let draft: Vec<_> = rows
		.iter()
		.map(|id| {
			let item = &moves[id];
			((&item.from, &item.to, item.mark.record()), excluded.contains(id))
		})
		.collect();
	let bytes = serde_json::to_vec(&(1_u8, draft)).map_err(|e| e.to_string())?;
	if bytes.len() as u64 > DRAFT_LIMIT {
		return Err(too_large());
	}
	journal.write(&bytes)
}

pub(super) fn open_draft(d: &Data, t: &mut Table, m: &Meter) -> Result<(), String> {
	let path = location(Path::new(&d.path(t.view.root)))?.with_extension("draft");
	let file = File::open(path).map_err(|e| format!("{} {e}", tr("下書きを開けません", "Cannot open draft")))?;
	let mut bytes = Vec::new();
	file.take(DRAFT_LIMIT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
	if bytes.len() as u64 > DRAFT_LIMIT {
		return Err(too_large());
	}
	let (version, entries): (u8, Vec<DraftRow>) = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
	if version != 1 {
		return Err(tr("未対応の下書きです", "Unsupported draft version").into());
	}
	restore_rows(d, t, m, entries)
}

pub(super) fn restore_rows(d: &Data, t: &mut Table, m: &Meter, entries: Vec<DraftRow>) -> Result<(), String> {
	let scope = PathBuf::from(d.path(t.view.root));
	let mut names = HashMap::new();
	for id in d.t.children_of(t.view.root) {
		m.check()?;
		names.insert(d.name(id), id);
	}
	let mut destinations = HashSet::new();
	let mut parents = HashSet::new();
	let rules = unstorage_core::protection::Protection::load();
	for ((from, to, record), skip) in entries {
		m.check()?;
		let stale = || {
			format!(
				"{}  {} → {}",
				tr(
					"下書きと現状が異なります。仕分けをやり直してください。",
					"Draft conflict. Plan again."
				),
				from.display(),
				to.display()
			)
		};
		let id = *names
			.get(from.file_name().and_then(|s| s.to_str()).ok_or_else(stale)?)
			.ok_or_else(stale)?;
		let parent = to.parent().ok_or_else(stale)?;
		let mark = FileMark::from_record(record);
		if from != Path::new(&d.path(id))
			|| t.moves.contains_key(&id)
			|| d.hidden[id.0 as usize]
			|| !to.is_absolute()
			|| to.components().any(|c| c == std::path::Component::ParentDir)
			|| !to.file_name().and_then(|s| s.to_str()).is_some_and(rules::valid)
			|| !destinations.insert(to.to_string_lossy().to_lowercase())
			|| !to.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
			|| rules.blocks(&from, true)
			|| rules.blocks(&to, true)
			|| FileMark::scanned(&d.t, id).as_ref() != Ok(&mark)
		{
			return Err(stale());
		}
		if parents.insert(parent.to_owned()) {
			if parent.parent() == Some(&scope) && parent.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
				if !parent.file_name().and_then(|s| s.to_str()).is_some_and(rules::valid) {
					return Err(stale());
				}
			} else {
				let folder =
					d.t.resolve_subpath(&parent.to_string_lossy())
						.filter(|&n| n != t.view.root && d.dir(n) && Path::new(&d.path(n)) == parent)
						.ok_or_else(stale)?;
				check_folder(d, folder)?;
				plain_folder(parent)?;
				organize::check_project(parent)?;
			}
		}
		t.moves.insert(id, Transfer { from, to, mark });
		t.rows.push(id);
		if skip {
			t.deferred.insert(id);
		}
	}
	Ok(())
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

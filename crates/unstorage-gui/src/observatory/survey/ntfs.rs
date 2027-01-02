//! An explicit refresh uses only a live, in-memory watermark. Snapshot data never supplies one.
use super::*;
use library::tr;
use unstorage_scan::{organize::plain_folder, usn::Cursor};

impl State {
	pub(super) fn refresh_ntfs(&mut self, bus: &EventLoopProxy<Answer>) {
		if self.refresh.is_some() || self.fresh.is_some() {
			self.notice = i18n::msg(Msg::RefreshBusyWait).into();
			return;
		}
		let Some(d) = self.data.clone() else { return };
		let exclude = self.exclude_dot_dirs;
		self.start(bus, d.t.root_path.clone(), move |m| refresh(&d, m, exclude));
	}
}

fn refresh_branches(d: &Data, m: &Meter, exclude: bool, paths: &[PathBuf]) -> Result<(Arc<Data>, String), String> {
	if paths.len() > 32 {
		return Err("too many branches".into());
	}
	let mut parts = Vec::new();
	for relative in paths {
		m.check()?;
		let path = Path::new(&d.t.root_path).join(relative);
		let id = d.t.resolve_subpath(path.to_str().ok_or("invalid name")?).ok_or("missing folder")?;
		if id == Id(0)
			|| !d.dir(id)
			|| d.hidden[id.0 as usize]
			|| Path::new(&d.path(id)) != path
			|| d.t.is_virtual_guest_node(id)
			|| d.t.flags[id.0 as usize].contains(Flags::IS_VIRTUAL_FS_MOUNT)
		{
			return Err("scope changed".into());
		}
		if paths.len() == 1 {
			return Ok((library::refresh(d, id, m, exclude)?.0, d.name(id).to_owned()));
		}
		plain_folder(&path)?;
		parts.push((id, data::open_any_target(&path, m, FileTableUse::Never)?));
	}
	let branches: Vec<_> = parts.iter().map(|(id, tree)| (*id, tree)).collect();
	let (tree, _) = library::merge_branches(&d.t, &branches, m)?;
	drop(parts);
	let mut fresh = Data::new_with_options(Arc::new(tree), Some(&d.t), m, exclude)?;
	if let Some(id) = d.source_id {
		places::verify(Path::new(&fresh.t.root_path), id)?;
	}
	fresh.source_id = d.source_id;
	Ok((Arc::new(fresh), paths.len().to_string()))
}

fn refresh(d: &Data, m: &Meter, exclude: bool) -> Result<Output, String> {
	let root = Path::new(&d.t.root_path);
	plain_folder(root)?;
	m.check()?;
	let folders = (0..d.t.len())
		.filter(|&i| d.t.flags[i].contains(Flags::IS_DIR) && !d.t.flags[i].contains(Flags::IS_SYMLINK_OR_JUNCTION))
		.map(|i| {
			if i == 0 {
				root.to_path_buf()
			} else {
				PathBuf::from(d.t.node_path(Id(u32::try_from(i).unwrap())))
			}
		});
	if let Some(cursor) = d.cursor
		&& let Ok((next, branch)) = cursor.changed(root, folders, || m.scan.cancelled.load(Relaxed))
	{
		if branch.is_empty() {
			return Ok(Output::Journal(
				None,
				Some(next),
				tr("NTFS · 対象内の変更記録なし", "NTFS · No recorded changes in this location").into(),
			));
		}
		if let Ok((fresh, label)) = refresh_branches(d, m, exclude, &branch)
			&& fresh.denied <= d.denied
		{
			m.check()?;
			return Ok(Output::Journal(
				Some(fresh),
				Some(next),
				format!("NTFS · {}  {}", tr("差分更新", "Updated branches"), label),
			));
		}
	}
	m.check()?;
	let cursor = Cursor::begin(root).ok();
	let tree = data::open_any_target(root, m, FileTableUse::WhenAllowed)?;
	let mut fresh = Data::new_with_options(Arc::new(tree), Some(&d.t), m, exclude)?;
	if let Some(id) = d.source_id {
		places::verify(Path::new(&fresh.t.root_path), id)?;
	}
	fresh.source_id = d.source_id;
	let message = if cursor.is_some() {
		tr(
			"NTFS · 対象全体を再走査し、差分の基準を更新しました",
			"NTFS · Rescanned the whole location and reset the baseline",
		)
	} else {
		tr(
			"変更履歴を利用できないため、対象全体を再走査しました",
			"Journal unavailable · Rescanned the whole location",
		)
	};
	Ok(Output::Journal(Some(Arc::new(fresh)), cursor, message.to_owned()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::fs;
	fn listing(t: &ArenaTree) -> std::collections::BTreeMap<String, (u64, u64)> {
		(0..t.len())
			.map(|i| {
				let n = Id(u32::try_from(i).unwrap());
				(t.node_path(n), (t.logical_bytes[i], t.allocated_bytes[i]))
			})
			.collect()
	}
	#[test]
	#[ignore = "requires local NTFS and a readable journal"]
	fn ntfs_matches_walk() {
		struct Fixture(PathBuf);
		impl Drop for Fixture {
			fn drop(&mut self) {
				let _ = fs::remove_dir_all(&self.0);
			}
		}
		let root = std::env::current_dir()
			.unwrap()
			.join(format!("ntfs-refresh-{}", std::process::id()));
		fs::create_dir(&root).unwrap();
		let _cleanup = Fixture(root.clone());
		let a = root.join("work/left");
		let b = root.join("work/right");
		fs::create_dir_all(&a).unwrap();
		fs::create_dir_all(&b).unwrap();
		let m = Meter::default();
		let mut old = scan_target(&root, &m, FileTableUse::Never, true, false).unwrap();
		assert!(old.cursor.is_some());
		let mut state = State::default();
		state.finish(Ok(Output::Tree(old.clone())));
		let mut partial = 0;
		for i in 0..5 {
			match i {
				0 => fs::write(a.join("文書.txt"), "initial").unwrap(),
				1 => fs::write(a.join("文書.txt"), vec![1; 65537]).unwrap(),
				2 => fs::rename(a.join("文書.txt"), b.join("renamed")).unwrap(),
				3 => fs::remove_file(b.join("renamed")).unwrap(),
				_ => {
					state.data = None;
					Arc::get_mut(&mut old).unwrap().cursor = None;
					fs::write(root.join("new"), "fallback").unwrap();
				}
			}
			let Output::Journal(Some(fresh), cursor, message) = refresh(&old, &Meter::default(), true).unwrap() else {
				panic!("change was missed")
			};
			println!("{i} {message}");
			partial += usize::from(message.contains("Updated branch") || message.contains("差分更新"));
			state.finish(Ok(Output::Journal(Some(fresh), cursor, message.clone())));
			assert!(state.notice.contains(&message));
			let fresh = state.data.clone().unwrap();
			let full = data::open_any_target(&root, &Meter::default(), FileTableUse::Never).unwrap();
			assert_eq!(listing(&fresh.t), listing(&full));
			old = fresh;
		}
		assert!(partial >= 1);
	}
}

//! Preview, execution, and session history for local moves.
use super::*;
pub(super) fn sortable_kind(d: &Data, n: Id) -> Option<&'static str> {
	let name = d.name(n);
	if matches!(
		name.to_ascii_lowercase().as_str(),
		"readme.md" | "readme.txt" | "license.txt" | "license.md" | "changelog.md" | "cmakelists.txt"
	) {
		return None;
	}
	if name.starts_with(['.', '~']) || name.contains('\u{fffd}') || d.dir(n) {
		return None;
	}
	category(d, n)
}
pub(super) fn plan(d: &Data, n: Id) -> Option<Transfer> {
	plan_to(d, n, sortable_kind(d, n)?, FileMark::scanned(&d.t, n).ok()?)
}
pub(super) fn plan_to(d: &Data, n: Id, group: &str, mark: FileMark) -> Option<Transfer> {
	let name = d.name(n);
	let from = PathBuf::from(d.path(n));
	let base = from.parent()?;
	if base
		.file_name()
		.is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(group)))
	{
		return None;
	}
	let dir = base.join(group);
	let to = dir.join(name);
	if !to.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
		return None;
	}
	if !dir.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && plain_folder(&dir).is_err() {
		return None;
	}
	Some(Transfer { from, to, mark })
}

pub(super) fn check_folder(d: &Data, root: Id) -> Result<(), String> {
	let mut folder = root;
	while folder.is_some() {
		if matches!(
			d.t.evidence[folder.0 as usize],
			ClassificationEvidence::RustCargoTarget
				| ClassificationEvidence::CachedirTagBuildOutput
				| ClassificationEvidence::NodeModulesWithPackageJson
				| ClassificationEvidence::NodeModulesStandalone
				| ClassificationEvidence::PythonVirtualEnv
				| ClassificationEvidence::BuildToolCache
		) || d.t.flags[folder.0 as usize].contains(Flags::IS_MANAGED_APP_BOUNDARY)
			|| d.t.is_protected_or_inside_protected(folder)
		{
			return Err(tr(
				"保護領域・ビルド出力は仕分けできません",
				"Cannot organize protected or build output folders",
			)
			.into());
		}
		folder = parent(d, folder);
	}
	Ok(())
}
// A later move can reuse a path after the original was moved away externally.
// Replace that history entry, and only forget undos that actually succeeded.
pub(super) fn updated_history(previous: &[Transfer], mut completed: Vec<Transfer>, undo: bool) -> Vec<Transfer> {
	let changed: HashSet<_> = completed.iter().map(|item| if undo { &item.to } else { &item.from }).collect();
	let mut result: Vec<_> = previous.iter().filter(|item| !changed.contains(&item.from)).cloned().collect();
	if !undo {
		result.append(&mut completed);
	}
	result
}

// Each organizer move adds exactly one directory level. Index requested names
// once instead of walking all siblings again for every history entry.
pub(super) fn undo_rows(d: &Data, t: &mut Table, history: &[Transfer], m: &Meter) -> Result<(), String> {
	let root = t.view.root;
	let scope = PathBuf::from(d.path(root));
	let key = |s: &str| if cfg!(windows) { s.to_ascii_lowercase() } else { s.to_owned() };
	let mut pending = HashMap::<String, HashMap<&str, usize>>::new();
	let mut found = vec![None; history.len()];
	for (i, item) in history.iter().enumerate() {
		m.check()?;
		if item.to.parent() == Some(scope.as_path())
			&& let Some(dir) = item.from.parent()
			&& dir.parent() == Some(scope.as_path())
			&& let Some(folder) = dir.file_name().and_then(|s| s.to_str())
			&& let Some(name) = item.from.file_name().and_then(|s| s.to_str())
		{
			pending.entry(key(folder)).or_default().insert(name, i);
		}
	}
	for folder in d.t.children_of(root) {
		m.check()?;
		if pending.is_empty() {
			break;
		}
		if !d.dir(folder) {
			continue;
		}
		let Some(mut names) = pending.remove(&key(d.name(folder))) else {
			continue;
		};
		for n in d.t.children_of(folder) {
			m.check()?;
			if names.is_empty() {
				break;
			}
			if !d.hidden[n.0 as usize]
				&& !d.dir(n)
				&& let Some(i) = names.remove(d.name(n))
			{
				found[i] = Some(n);
			}
		}
	}
	for (id, item) in found.into_iter().zip(history) {
		if let Some(n) = id {
			t.rows.push(n);
			t.moves.insert(n, item.clone());
		}
	}
	t.skipped = history.len() - t.rows.len();
	Ok(())
}
pub(super) fn check_project(dir: &Path) -> Result<(), String> {
	for name in advice::PROJECT_MARKERS {
		if !dir
			.join(name)
			.symlink_metadata()
			.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
		{
			return Err(tr("プロジェクト直下は仕分け対象外です", "Project roots are excluded from organizing").into());
		}
	}
	Ok(())
}

pub(super) fn transfer(item: &Transfer) -> Result<Transfer, String> {
	let dir = item.to.parent().ok_or_else(|| "Missing parent".to_owned())?;
	item.mark.check(&item.from)?;
	let source = item.from.parent().ok_or_else(|| "Missing parent".to_owned())?;
	if dir.parent() == Some(source) {
		check_project(source)?;
		match fs::create_dir(dir) {
			Ok(()) => {}
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
			Err(e) => return Err(e.to_string()),
		}
	} else if source.parent() != Some(dir) {
		return Err("Invalid move scope".into());
	}
	item.mark.move_to(&item.from, &item.to)?;
	Ok(Transfer {
		from: item.to.clone(),
		to: item.from.clone(),
		mark: item.mark.clone(),
	})
}

impl State {
	pub(super) fn apply_files(&mut self, bus: &EventLoopProxy<Answer>, d: Arc<Data>) {
		if self.refresh.is_some() || self.fresh.is_some() || !self.basket.items().is_empty() {
			self.notice = tr(
				"走査を完了し、バスケットを空にしてから仕分けてください",
				"Finish the scan and empty the Basket before organizing",
			)
			.into();
			return;
		}
		let undo = self.files.current.view.mode == Mode::Undo;
		let list: Vec<_> = self
			.rows
			.iter()
			.filter(|n| !self.files.excluded.contains(n))
			.filter_map(|n| self.files.current.moves.get(n).cloned())
			.collect();
		if list.is_empty() {
			return;
		}
		let root = self.files.root();
		let exclude = self.exclude_dot_dirs;
		let scope = PathBuf::from(d.path(root));
		let previous = self.files.undo.get(&scope).cloned();
		self.start_exec(bus, tr("ファイルを移動", "Moving files").into(), move |m| {
			let mut first = String::new();
			let mut completed = vec![];
			m.phase(3, list.len());
			for (i, item) in list.iter().enumerate() {
				if m.check().is_err() {
					break;
				}
				match transfer(item) {
					Ok(rev) => {
						completed.push(rev);
					}
					Err(e) => {
						if first.is_empty() {
							first = format!("{}  {e}", item.from.display());
						}
					}
				}
				m.done.store(i + 1, Relaxed);
			}
			let count = completed.len();
			let mut message = format!("{} {count} / {}  {first}", tr("移動済み", "Moved"), list.len());
			let mut result = ResultView {
				table: None,
				fresh: None,
				direction: 0,
				moves: Some((
					scope,
					updated_history(previous.as_deref().map_or(&[], Vec::as_slice), completed, undo),
				)),
				message: String::new(),
			};
			// Always reconcile completed moves, even when the user stopped the rest.
			let meter = Meter::default();
			match refresh(&d, root, &meter, exclude) {
				Ok((new, n)) => {
					result.table = Some(build(
						&new,
						View {
							root: n,
							..View::default()
						},
						&[],
						&meter,
					)?);
					result.fresh = Some(new);
				}
				Err(e) => {
					use std::fmt::Write as _;
					let _ = write!(message, "  {} {e}", tr("再走査が必要です", "Rescan required"));
				}
			}
			result.message = message;
			Ok(Output::Files(Box::new(result)))
		});
	}
}

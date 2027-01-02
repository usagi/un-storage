//! Preview, execution, and persistent history for local moves.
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
	if d.protection.blocks(&from, true) || d.protection.blocks(&to, true) {
		return None;
	}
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

// Resolve each destination folder once. A saved record must still match the live file.
pub(super) fn undo_rows(d: &Data, t: &mut Table, history: &[Transfer], m: &Meter) -> Result<(), String> {
	let scope = PathBuf::from(d.path(t.view.root));
	let mut pending = HashMap::<&Path, HashMap<&str, usize>>::new();
	let mut found = vec![None; history.len()];
	for (i, item) in history.iter().enumerate() {
		m.check()?;
		if item.to.parent() == Some(scope.as_path())
			&& let Some(dir) = item.from.parent()
			&& let Some(name) = item.from.file_name().and_then(|s| s.to_str())
		{
			pending.entry(dir).or_default().insert(name, i);
		}
	}
	for (dir, mut names) in pending {
		m.check()?;
		let Some(folder) = d.t.resolve_subpath(&dir.to_string_lossy()) else {
			continue;
		};
		if !d.dir(folder) || !same_root(&d.path(folder), &dir.to_string_lossy()) {
			continue;
		}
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
		if let Some(n) = id
			&& item.mark.check(&item.from).is_ok()
			&& item.to.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
		{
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
	let rules = unstorage_core::protection::Protection::load();
	if rules.blocks(&item.from, true) || rules.blocks(&item.to, true) {
		return Err(tr("保護設定により移動できません", "Move blocked by protection settings").into());
	}
	let dir = item.to.parent().ok_or_else(|| "Missing parent".to_owned())?;
	item.mark.check(&item.from)?;
	let source = item.from.parent().ok_or_else(|| "Missing parent".to_owned())?;
	check_project(source)?;
	if dir.parent() == Some(source) {
		match fs::create_dir(dir) {
			Ok(()) => {}
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
			Err(e) => return Err(e.to_string()),
		}
	} else {
		plain_folder(dir)?;
	}
	check_project(dir)?;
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
		let identity = self.files.current.view.source_identity;

		self.start_exec(bus, tr("ファイルを移動", "Moving files").into(), move |m| {
			routines::check_scope(&scope, identity)?;
			let journal = journal::Journal::open(&scope)?;
			let previous = journal::read(&scope)?;
			if undo {
				let records: std::collections::HashMap<_, _> = previous.iter().map(|t| (&t.from, (&t.to, &t.mark))).collect();
				if list.iter().any(|t| records.get(&t.from) != Some(&(&t.to, &t.mark))) {
					return Err(tr(
						"履歴が変わりました。元へ戻すを開き直してください。",
						"History changed. Reopen Undo.",
					)
					.into());
				}
			}
			let refresh_root = if list.iter().all(|item| {
				let path = if undo { &item.from } else { &item.to };
				path.starts_with(&scope)
			}) {
				root
			} else {
				Id(0)
			};

			if !undo {
				let pending = list
					.iter()
					.map(|item| Transfer {
						from: item.to.clone(),
						to: item.from.clone(),
						mark: item.mark.clone(),
					})
					.collect();
				journal.save(&updated_history(&previous, pending, false))?;
			}
			let mut first = String::new();
			let mut completed = vec![];
			m.phase(3, list.len());
			for (i, item) in list.iter().enumerate() {
				if m.check().is_err() {
					break;
				}
				match routines::check_scope(&scope, identity).and_then(|()| transfer(item)) {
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
			let history = updated_history(&previous, completed, undo);
			if let Err(e) = journal.save(&history) {
				use std::fmt::Write as _;
				let _ = write!(message, "  {} {e}", tr("履歴の更新に失敗", "History update failed"));
			}
			drop(journal);
			let mut result = ResultView {
				table: None,
				fresh: None,
				direction: 0,

				message: String::new(),
			};
			// Always reconcile completed moves, even when the user stopped the rest.
			let meter = Meter::default();
			match refresh(&d, refresh_root, &meter, exclude) {
				Ok((new, n)) => {
					let n = if refresh_root == root {
						n
					} else {
						new.t.resolve_subpath(&scope.to_string_lossy()).unwrap_or(n)
					};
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

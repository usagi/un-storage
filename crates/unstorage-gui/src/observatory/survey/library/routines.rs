//! Named folder rules are independent of drafts, move journals and the recent input list.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use unstorage_scan::organize::folder_identity;

const MAX_RULES: usize = 6;
const BUDGET: usize = 4 << 20;
type Snapshot = BTreeMap<String, (u64, u32, u64, Option<u64>)>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::observatory::survey) struct Routine {
	label: String,
	folder: (u64, u64),
	destination: String,
	query: String,
	sort: Vec<(usize, bool)>,
	previous: Option<Snapshot>,
}
fn invalid() -> String {
	tr(
		"ルールの名前・移動先・検索条件を確認してください",
		"Check rule name, destination and filter",
	)
	.into()
}
fn changed() -> String {
	tr(
		"フォルダーまたはルールが変わりました。開き直してください",
		"Folder or rules changed. Reopen the folder.",
	)
	.into()
}
pub(super) fn check_scope(scope: &Path, expected: Option<(u64, u64)>) -> Result<(), String> {
	if let Some(id) = expected
		&& folder_identity(scope)? != id
	{
		return Err(changed());
	}
	Ok(())
}
impl Routine {
	fn new(label: String, input: &str, folder: (u64, u64), sort: Vec<(usize, bool)>) -> Result<Self, String> {
		let (destination, query) = input.split_once('|').ok_or_else(invalid)?;
		let rule = Self {
			label,
			folder,
			destination: destination.trim().into(),
			query: query.trim().into(),
			sort,
			previous: None,
		};
		rule.validate()?;
		Ok(rule)
	}
	fn validate(&self) -> Result<(), String> {
		if self.label.trim().is_empty()
			|| self.label.chars().count() > 36
			|| self.label.chars().any(char::is_control)
			|| !rules::valid(&self.destination)
			|| self.query.trim().is_empty()
			|| self.query.len() > 4096
			|| self.query.chars().any(char::is_control)
			|| self.sort.len() > 7
			|| self.sort.iter().any(|&(col, _)| col >= 7)
		{
			return Err(invalid());
		}
		filters::Filters::parse(&self.query)?;
		Ok(())
	}
	fn preview(&mut self, d: &Data, root: Id, m: &Meter, exclude: bool) -> Result<ResultView, String> {
		m.check()?;
		self.validate()?;
		let scope = PathBuf::from(d.path(root));
		check_scope(&scope, Some(self.folder))?;
		let destination = scope.join(&self.destination);
		if !destination
			.symlink_metadata()
			.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
		{
			plain_folder(&destination)?;
			organize::check_project(&destination)?;
		}
		let (fresh, id) = refresh(d, root, m, exclude)?;
		if Path::new(&fresh.path(id)) != scope {
			return Err(changed());
		}
		let mut t = build(
			&fresh,
			View {
				root: id,
				mode: Mode::Arrange,
				source_identity: Some(self.folder),
				query: self.query.clone(),
				sort: self.sort.clone(),
				rule: rules::Rule {
					recipe: Recipe::Named,
					name: self.destination.clone(),
					..rules::Rule::default()
				},
				..View::default()
			},
			&[],
			m,
		)?;
		check_scope(&scope, Some(self.folder))?;
		let now: Snapshot = t
			.moves
			.iter()
			.map(|(&id, item)| (fresh.name(id).to_string(), item.mark.record()))
			.collect();
		let diff = if let Some(old) = &self.previous {
			let mut new = 0;
			let mut modified = 0;
			for (&id, item) in &t.moves {
				let label = match old.get(fresh.name(id)) {
					None => {
						new += 1;
						tr("新規", "New")
					}
					Some(last) if *last != item.mark.record() => {
						modified += 1;
						tr("変更", "Changed")
					}
					_ => continue,
				};
				t.changes.insert(id, label);
			}
			let gone = old.len() - (now.len() - new);
			format!(
				"{} {new}  ·  {} {modified}  ·  {} {gone}",
				tr("新規", "New"),
				tr("変更", "Changed"),
				tr("候補外に変化", "No longer eligible")
			)
		} else {
			tr("初回のプレビュー", "First preview").into()
		};
		t.overlap = Some(format!("{diff}   ·   {} → {}", self.label, self.destination));
		self.previous = Some(now);
		let mut result = ResultView::new(t, 0);
		result.message = format!("{}   {}  |  {}", tr("移動前の確認", "Preview only"), scope.display(), self.query);
		result.fresh = Some(fresh);
		Ok(result)
	}
}

fn full() -> String {
	tr(
		"ルールの保存上限です（6件・合計4 MiB）。条件を絞るか不要なルールを外してください",
		"Rule limit reached (6 rules, 4 MiB). Narrow the filter or remove a rule.",
	)
	.into()
}
fn read(path: &Path) -> Result<Vec<Routine>, String> {
	let meta = match path.symlink_metadata() {
		Ok(v) => v,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
		Err(e) => return Err(e.to_string()),
	};
	if !meta.is_file() || meta.len() > BUDGET as u64 {
		return Err(full());
	}
	let saved: Vec<Routine> = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
	if saved.len() > MAX_RULES {
		return Err(full());
	}
	for r in &saved {
		r.validate()?;
	}
	Ok(saved)
}
fn save(j: &journal::Journal, entries: &[Routine]) -> Result<(), String> {
	let bytes = serde_json::to_vec(entries).map_err(|e| e.to_string())?;
	if bytes.len() > BUDGET || entries.len() > MAX_RULES {
		return Err(full());
	}
	j.write(&bytes)
}
pub(super) fn reason(d: &Data, n: Id, group: &str) -> &'static str {
	let path = PathBuf::from(d.path(n));
	let Some(parent) = path.parent() else {
		return tr("場所が不明", "Unknown location");
	};
	let to = parent.join(group).join(d.name(n));
	if d.protection.blocks(&path, true) || d.protection.blocks(&to, true) {
		tr("保護対象", "Protected")
	} else if organize::sortable_kind(d, n).is_none() {
		tr("仕分け対象外の形式・名前", "Unsupported type or name")
	} else if FileMark::scanned(&d.t, n).is_err() {
		tr("リンク・未取得・変更など", "Linked, unavailable or changed")
	} else if to.symlink_metadata().is_ok() {
		tr("同名あり", "Name in use")
	} else {
		tr("移動先を確認できません", "Cannot verify destination")
	}
}
impl State {
	pub(in crate::observatory::survey) fn show_routines(&mut self, rules: Vec<Routine>) {
		self.phase = AppPhase::Ready;
		self.files.routines = rules;
		self.files.panel = Some(Cmd::Routines);
		self.notice.clear();
	}
	pub(in crate::observatory::survey) fn routine(&mut self, cmd: Cmd, label: String, bus: &EventLoopProxy<Answer>) {
		let Some(d) = self.data.clone() else { return };
		if matches!(cmd, Cmd::TryRoutine(_)) && (self.refresh.is_some() || self.fresh.is_some() || !self.basket.items().is_empty()) {
			self.notice = tr(
				"再走査を終え、バスケットを空にしてください",
				"Finish the scan and empty the Basket first",
			)
			.into();
			return;
		}
		let root = self.files.root();
		let scope = PathBuf::from(d.path(root));
		if matches!(cmd, Cmd::TryRoutine(_) | Cmd::SaveRoutine(_))
			&& (self.files.exclusion_error.is_some()
				|| self
					.files
					.ignored
					.iter()
					.any(|v| exclusion_key(&scope).starts_with(exclusion_key(v))))
		{
			self.notice = tr(
				"除外した場所と除外設定を確認してください",
				"Check excluded locations and exclusion settings",
			)
			.into();
			return;
		}
		let exclude = self.exclude_dot_dirs;
		let input = if let Cmd::SaveRoutine(i) = cmd {
			self.files.recipes.get(i).cloned()
		} else {
			None
		};
		let expected = match cmd {
			Cmd::TryRoutine(i) | Cmd::RemoveRoutine(i) => self.files.routines.get(i).cloned(),
			_ => None,
		};
		let sort = self.files.current.view.sort.clone();
		let ignored = self.files.ignored.clone();
		self.start(bus, tr("この場所のルール", "Folder rules").into(), move |m| {
			let path = journal::location(&scope)?.with_extension("rules-v1");
			let journal = journal::Journal::at(path.clone())?;
			let mut saved = read(&path)?;
			match cmd {
				Cmd::SaveRoutine(_) => {
					let folder = folder_identity(&scope)?;
					check_folder(&d, root)?;
					organize::check_project(&scope)?;
					let rule = Routine::new(label, input.as_deref().ok_or_else(invalid)?, folder, sort)?;
					if saved.iter().any(|r| r.label.to_lowercase() == rule.label.to_lowercase()) {
						return Err(tr("別の名前で保存してください", "Choose a different rule name").into());
					}
					saved.insert(0, rule);
					save(&journal, &saved)?;
				}
				Cmd::TryRoutine(i) | Cmd::RemoveRoutine(i) => {
					let rule = saved.get_mut(i).ok_or_else(changed)?;
					if Some(&*rule) != expected.as_ref() {
						return Err(changed());
					}
					if cmd == Cmd::TryRoutine(i) {
						if overlaps_exclusion(&scope.join(&rule.destination), &ignored) {
							return Err(tr("移動先が除外されています", "Destination is excluded").into());
						}
						let out = rule.preview(&d, root, m, exclude)?;
						m.check()?;
						save(&journal, &saved)?;
						return Ok(Output::Files(Box::new(out)));
					}
					saved.remove(i);
					save(&journal, &saved)?;
				}
				Cmd::Routines => {}
				_ => return Err(invalid()),
			}
			Ok(Output::Routines(saved))
		});
	}
	pub(super) fn draw_routines(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette) {
		use super::super::draw::{fit_path_middle, text};
		let x = r.x + 22.;
		let y = r.y + 18.;
		text(c, x, y, r.w - 165., 19., p.ink, tr("この場所のルール", "Rules for this folder"), 0.);
		text(
			c,
			x,
			y + 38.,
			r.w - 55.,
			14.,
			p.accent,
			tr(
				"再走査して直下の候補を表示します。選択は引き継ぎません。外してもファイルは残ります。",
				"Preview rescans loose files without reusing selections. Removing a rule keeps all files.",
			),
			0.,
		);
		let scope = self.data.as_ref().unwrap().path(self.files.root());
		let path = fit_path_middle(c, &scope, 13., r.w - 66.);
		text(c, x, y + 67., r.w - 55., 13., p.dim, path, 0.);
		if self.files.routines.is_empty() {
			text(
				c,
				x,
				y + 119.,
				r.w - 55.,
				15.,
				p.ink,
				tr(
					"「仕分け」で「請求書 | *.pdf」のように入力し、履歴の「保存」で名前を付けます。",
					"In Organize, enter a rule such as Invoices | *.pdf. Choose Save next to that recent rule to name it.",
				),
				0.,
			);
		}
		for i in 0..self.files.routines.len() {
			let rule = &self.files.routines[i];
			let top = y + 100. + i as f32 * 55.;
			text(c, x, top, r.w - 315., 15., p.ink, &rule.label, 0.);
			text(
				c,
				x,
				top + 23.,
				r.w - 315.,
				13.,
				p.dim,
				format!("{} → {}", rule.query, rule.destination),
				0.,
			);
			self.tool(
				c,
				area(r.right() - 273., top, 154., 38.),
				Cmd::TryRoutine(i),
				tr("再走査して確認", "Rescan & preview"),
				false,
				p,
			);
			self.tool(
				c,
				area(r.right() - 110., top, 88., 38.),
				Cmd::RemoveRoutine(i),
				tr("外す", "Remove"),
				false,
				p,
			);
		}
		self.tool(
			c,
			area(x, r.bottom() - 52., 180., 36.),
			Cmd::Preview,
			tr("仕分け方法へ", "Back to Organize"),
			false,
			p,
		);
	}
	pub(super) fn draw_reasons(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette, start: usize) {
		use super::super::draw::text;
		let x = r.x + 20.;
		let y = r.y + 20.;
		let page = (((r.h - 140.) / 32.) as usize).max(1);
		let rows = &self.files.current.reasons;
		let count = rows.len();
		let end = (start + page).min(count);
		text(
			c,
			x,
			y,
			r.w - 170.,
			19.,
			p.ink,
			format!("{}   {}–{end} / {count}", tr("対象外の理由", "Skipped files"), start + 1),
			0.,
		);
		for (i, (id, why)) in rows.iter().enumerate().take(end).skip(start) {
			let at = y + 54. + (i - start) as f32 * 32.;
			text(c, x, at, 275., 14., p.accent, *why, 0.);
			text(c, x + 280., at, r.w - 330., 14., p.ink, self.data.as_ref().unwrap().name(*id), 0.);
		}
		if start > 0 {
			self.tool(
				c,
				area(x, r.bottom() - 56., 60., 36.),
				Cmd::Reasons(start.saturating_sub(page)),
				"←",
				false,
				p,
			);
		}
		if end < count {
			self.tool(c, area(x + 70., r.bottom() - 56., 60., 36.), Cmd::Reasons(end), "→", false, p);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn invalid_rules_are_never_used_as_unfiltered_moves() {
		for text in [
			"Images",
			"Images | ",
			"../other | *.pdf",
			"/other | *.pdf",
			"Images | re:[",
			"target | *.pdf",
		] {
			assert!(Routine::new("Daily".into(), text, (1, 2), vec![]).is_err(), "{text}");
		}
		assert!(Routine::new("Daily".into(), "Images | *.pdf", (1, 2), vec![(7, true)]).is_err());
	}
	#[test]
	fn replay_refreshes_without_moving_or_reusing_old_ids() {
		struct Temp(PathBuf);
		impl Drop for Temp {
			fn drop(&mut self) {
				fs::remove_dir_all(&self.0).unwrap();
			}
		}
		let dir = std::env::temp_dir().join(format!("unstorage-rule-{}", std::process::id()));
		fs::create_dir(&dir).unwrap();
		let _temp = Temp(dir.clone());
		let scope = dir.join("Inbox");
		fs::create_dir(&scope).unwrap();
		let old = scope.join("old.pdf");
		let other = scope.join("keep.jpg");
		fs::write(&old, b"old").unwrap();
		fs::write(&other, b"photo").unwrap();
		let m = Meter::default();
		let tree = data::open_any_target(&dir, &m, FileTableUse::Never).unwrap();
		let root = tree.resolve_subpath("Inbox").unwrap();
		let d = Data::new(Arc::new(tree), None, &m).unwrap();
		let mut rule = Routine::new("Reading".into(), "Books | *.pdf", folder_identity(&scope).unwrap(), vec![(2, true)]).unwrap();
		let first = rule.preview(&d, root, &m, false).unwrap().table.unwrap();
		assert!(first.view.rule.only.is_empty());
		assert_eq!(first.rows.len(), 1);
		assert!(!scope.join("Books").exists());
		let path = dir.join("saved.rules-v1");
		let journal = journal::Journal::at(path.clone()).unwrap();
		save(&journal, &[rule]).unwrap();
		let mut rule = read(&path).unwrap().pop().unwrap();
		let new = scope.join("new.pdf");
		fs::write(&new, b"new").unwrap();
		fs::write(&old, b"modified").unwrap();
		let second = rule.preview(&d, root, &m, false).unwrap().table.unwrap();
		assert_eq!(second.changes.len(), 2);
		assert_eq!(second.rows.len(), 2);
		assert_eq!(second.moves[&second.rows[0]].from, old);
		assert_eq!(second.moves[&second.rows[1]].from, new);
		assert!(!scope.join("Books").exists());
		organize::transfer(&second.moves[&second.rows[0]]).unwrap();
		let repeated = rule.preview(&d, root, &m, false).unwrap().table.unwrap();
		assert_eq!(repeated.rows.len(), 1);
		assert!(repeated.changes.is_empty());
		fs::write(&old, b"collision").unwrap();
		let conflict = rule.preview(&d, root, &m, false).unwrap().table.unwrap();
		assert_eq!(conflict.reasons.len(), 1);
		assert_eq!(conflict.reasons[0].1, tr("同名あり", "Name in use"));
		assert_eq!(fs::read(scope.join("Books/old.pdf")).unwrap(), b"modified");
		assert_eq!(fs::read(&old).unwrap(), b"collision");
		assert_eq!(fs::read(&other).unwrap(), b"photo");
		let cancel = Meter::default();
		cancel.scan.cancelled.store(true, Relaxed);
		assert!(rule.preview(&d, root, &cancel, false).is_err());
		fs::rename(&scope, dir.join("previous")).unwrap();
		fs::create_dir(&scope).unwrap();
		assert!(rule.preview(&d, root, &m, false).is_err());
		assert!(check_scope(&scope, Some(rule.folder)).is_err());
		fs::write(&path, b"[").unwrap();
		assert!(read(&path).is_err());
	}
}

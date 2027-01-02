//! Each entry is a reversible move, independent of the current scan's arena IDs.
use super::*;
use journal::Journal;
use serde::{Deserialize, Serialize};
use unstorage_scan::organize::folder_identity;
type Stamp = (u64, u32, u64, Option<u64>);
type Folder = (u64, u64);
const LIMIT: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
enum Stage {
	Ready,
	Started,
	Verified(Stamp),
}
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Step {
	from: PathBuf,
	to: PathBuf,
	source: Folder,
	destination: Option<Folder>,
	mark: Stamp,
	stage: Stage,
	undo: bool,
	selected: bool,
}

fn conflict() -> String {
	tr(
		"場所・名前・保護状態が変わりました。元と先を確認してください",
		"Location, name or protection changed. Inspect both paths.",
	)
	.into()
}
fn missing(path: &Path) -> bool {
	path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}
fn parent_of(path: &Path) -> Result<&Path, String> {
	if !path.is_absolute()
		|| path.components().any(|p| matches!(p, std::path::Component::ParentDir))
		|| !path.file_name().and_then(|s| s.to_str()).is_some_and(rules::valid)
	{
		return Err(conflict());
	}
	path.parent().ok_or_else(conflict)
}
impl Step {
	fn original(&self) -> &Path {
		if self.undo { &self.to } else { &self.from }
	}
	fn new(item: &Transfer) -> Result<Self, String> {
		let base = parent_of(&item.from)?;
		let dir = parent_of(&item.to)?;
		let destination = if missing(dir) && parent_of(dir)? == base {
			None
		} else {
			Some(folder_identity(dir)?)
		};
		let step = Self {
			from: item.from.clone(),
			to: item.to.clone(),
			source: folder_identity(base)?,
			destination,
			mark: item.mark.record(),
			stage: Stage::Ready,
			undo: false,
			selected: true,
		};
		step.validate()?;
		Ok(step)
	}
	fn validate(&self) -> Result<(), String> {
		let base = parent_of(&self.from)?;
		let dir = parent_of(&self.to)?;
		if folder_identity(base)? != self.source || !missing(&self.to) {
			return Err(conflict());
		}
		organize::check_project(base)?;
		if let Some(dest) = self.destination {
			if folder_identity(dir)? != dest {
				return Err(conflict());
			}
			organize::check_project(dir)?;
		} else if parent_of(dir)? != base || !missing(dir) {
			return Err(conflict());
		}
		let rules = unstorage_core::protection::Protection::load();
		if rules.blocks(&self.from, true) || rules.blocks(&self.to, true) {
			return Err(conflict());
		}
		let mark = FileMark::from_record(self.mark);
		if self.destination.is_some() {
			mark.preflight(&self.from, &self.to)
		} else {
			mark.check(&self.from)
		}
	}
	fn reverse(&mut self, stamp: Stamp) -> Result<(), String> {
		let dest = self.destination.ok_or_else(conflict)?;
		std::mem::swap(&mut self.from, &mut self.to);
		self.destination = Some(self.source);
		self.source = dest;
		self.mark = stamp;
		self.stage = Stage::Ready;
		self.undo = !self.undo;
		Ok(())
	}
	// Never infer success from the presence of a new name alone.
	fn reconcile(&mut self) -> Result<(), String> {
		if self.stage == Stage::Ready {
			return Ok(());
		}
		if !missing(&self.from) && missing(&self.to) {
			self.validate()?;
			self.stage = Stage::Ready;
			return Ok(());
		}
		let dest = self.destination.ok_or_else(conflict)?;
		if !missing(&self.from) || folder_identity(parent_of(&self.from)?)? != self.source || folder_identity(parent_of(&self.to)?)? != dest
		{
			return Err(conflict());
		}
		let stamp = match self.stage {
			Stage::Verified(s) => s,
			Stage::Started if self.source.0 == dest.0 => self.mark,
			_ => return Err(conflict()),
		};
		FileMark::from_record(stamp).check(&self.to)?;
		self.reverse(stamp)
	}
}
#[derive(Default, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(in crate::observatory::survey) struct Board {
	steps: Vec<Step>,
	#[serde(skip)]
	pub(super) issue: Option<(usize, String)>,
}
impl Board {
	fn load(path: &Path) -> Result<Self, String> {
		if missing(path) {
			return Ok(Self::default());
		}
		let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
		if !meta.is_file() || meta.len() > 8 << 20 {
			return Err(conflict());
		}
		let b: Self = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
		b.distinct()?;
		Ok(b)
	}
	fn distinct(&self) -> Result<(), String> {
		if self.steps.len() > LIMIT {
			return Err(tr("作業台の上限は512件です", "The workbench holds 512 items").into());
		}
		let mut seen = HashSet::new();
		for step in &self.steps {
			for path in [&step.from, &step.to] {
				parent_of(path)?;
				if !seen.insert(path.to_string_lossy().to_lowercase()) {
					return Err(format!("{} {}", tr("重複する予定", "Overlapping plan"), path.display()));
				}
			}
		}
		Ok(())
	}
	fn save(&self, log: &Journal) -> Result<(), String> {
		let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
		if bytes.len() > 8 << 20 {
			return Err(conflict());
		}
		log.write(&bytes)
	}
	fn execute(&mut self, undo: bool, log: &Journal, m: &Meter) -> Result<usize, (usize, String)> {
		let mut ids = Vec::new();
		let mut needed = HashMap::<u64, (u64, usize)>::new();
		for (i, item) in self.steps.iter().enumerate() {
			if !item.selected || item.undo != undo {
				continue;
			}
			m.check().map_err(|e| (i, e))?;
			if item.stage != Stage::Ready {
				return Err((i, conflict()));
			}
			item.validate().map_err(|e| (i, e))?;
			if let Some((v, _)) = item.destination
				&& v != item.source.0
			{
				let (bytes, _) = needed.entry(v).or_insert((0, i));
				*bytes = bytes.saturating_add(item.mark.2);
			}
			ids.push(i);
		}
		for (bytes, i) in needed.into_values() {
			if unstorage_scan::volumes::query_volume_space(&self.steps[i].to).is_none_or(|(_, free)| bytes > free) {
				return Err((i, tr("空き容量が不足または不明です", "Insufficient or unknown free space").into()));
			}
		}
		if undo {
			ids.reverse();
		}
		m.phase(3, ids.len());
		for (at, &i) in ids.iter().enumerate() {
			m.check().map_err(|e| (i, e))?;
			self.apply(i, log, m).map_err(|e| (i, e))?;
			m.done.store(at + 1, Relaxed);
		}
		Ok(ids.len())
	}
	fn apply(&mut self, i: usize, log: &Journal, m: &Meter) -> Result<(), String> {
		let mut item = self.steps[i].clone();
		if item.destination.is_none() {
			let dir = parent_of(&item.to)?;
			item.validate()?;
			fs::create_dir(dir).map_err(|e| e.to_string())?;
			let id = folder_identity(dir)?;
			for row in &mut self.steps {
				if row.destination.is_none() && row.to.parent() == Some(dir) {
					row.destination = Some(id);
				}
			}
			item.destination = Some(id);
		}
		item.validate()?;
		self.steps[i].stage = Stage::Started;
		self.save(log)?;
		let arrived = FileMark::from_record(item.mark).relocate(
			&item.from,
			&item.to,
			|| m.check(),
			|mark| {
				self.steps[i].stage = Stage::Verified(mark.record());
				self.save(log)
			},
		)?;
		self.steps[i].reverse(arrived.record())?;
		self.save(log)
	}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::observatory::survey) enum Op {
	Open,
	Add,
	Toggle(usize),
	Remove(usize),
	Destination,
	Page(usize),
	Run(bool),
}
fn perform(path: &Path, op: Op, expected: &Board, add: &[Transfer], folder: Option<&Path>, m: &Meter) -> Result<(Board, String), String> {
	let log = Journal::at(path.to_owned())?;
	let mut plan = Board::load(path)?;
	if !matches!(op, Op::Open | Op::Add) && plan.steps != expected.steps {
		return Err(tr("作業台が変わりました。開き直してください", "Workbench changed. Reopen it.").into());
	}
	let mut msg = String::new();
	match op {
		Op::Open => {
			let mut changed = false;
			for (i, row) in plan.steps.iter_mut().enumerate() {
				if row.stage != Stage::Ready {
					if row.reconcile().is_ok() {
						changed = true;
					} else {
						plan.issue = Some((
							i,
							tr(
								"両方の場所を確認してください。自動で削除しません",
								"Inspect both locations. Neither copy will be deleted automatically.",
							)
							.into(),
						));
					}
				}
			}
			if changed {
				plan.save(&log)?;
			}
			return Ok((plan, msg));
		}
		Op::Add => {
			for item in add {
				m.check()?;
				plan.steps.push(Step::new(item)?);
			}
			msg = format!("{} {}", tr("追加しました", "Added"), add.len());
		}
		Op::Toggle(i) => {
			let row = plan.steps.get(i).ok_or_else(conflict)?;
			let enabled = !row.selected;
			let group = pair_key(row.original()).filter(|key| {
				let roles = plan
					.steps
					.iter()
					.filter(|v| v.undo == row.undo && pair_key(v.original()).as_ref() == Some(key))
					.filter_map(|v| daily::companion(&v.original().file_name()?.to_str()?.to_lowercase()).map(|(_, role)| role))
					.fold(0, |a, b| a | b);
				daily::family(roles)
			});
			let undo = row.undo;
			for (at, v) in plan.steps.iter_mut().enumerate() {
				if at == i || (group.is_some() && undo == v.undo && pair_key(v.original()) == group) {
					v.selected = enabled;
				}
			}
		}
		Op::Remove(i) => {
			if i >= plan.steps.len() {
				return Err(conflict());
			}
			plan.steps.remove(i);
			msg = tr("作業台の記録だけを外しました", "Removed only the workbench record").into();
		}
		Op::Destination => {
			let dir = folder.ok_or_else(conflict)?;
			let dest = folder_identity(dir)?;
			for row in plan.steps.iter_mut().filter(|r| !r.undo && r.selected) {
				m.check()?;
				if row.stage != Stage::Ready {
					return Err(conflict());
				}
				row.to = dir.join(row.to.file_name().ok_or_else(conflict)?);
				row.destination = Some(dest);
				row.validate()?;
			}
		}
		Op::Run(undo) => {
			match plan.execute(undo, &log, m) {
				Ok(n) => {
					msg = format!(
						"{} {n} · {}",
						tr("完了", "Completed"),
						tr("元の一覧を F5 で更新してください", "Refresh the source list with F5")
					);
				}
				Err((i, e)) => {
					plan = Board::load(path)?;
					plan.issue = Some((i, e.clone()));
					msg = e;
				}
			}
			return Ok((plan, msg));
		}
		Op::Page(_) => return Err(conflict()),
	}
	plan.distinct()?;
	plan.save(&log)?;
	Ok((plan, msg))
}
fn pair_key(p: &Path) -> Option<(PathBuf, String)> {
	let name = p.file_name()?.to_str()?.to_lowercase();
	let (stem, _) = daily::companion(&name)?;
	Some((p.parent()?.to_owned(), stem.to_owned()))
}
impl State {
	pub(in crate::observatory::survey) fn show_bench(&mut self, board: Board, msg: String) {
		self.phase = AppPhase::Ready;
		self.files.board_page = board
			.issue
			.as_ref()
			.map_or(self.files.board_page, |v| v.0)
			.min(board.steps.len().saturating_sub(1));
		self.files.board_plan = board;
		self.files.panel = Some(Cmd::Bench(Op::Open));
		self.files.board_confirm = None;
		self.notice = msg;
	}
	pub(in crate::observatory::survey) fn workbench(&mut self, op: Op, bus: &EventLoopProxy<Answer>, folder: Option<PathBuf>) {
		let confirmed = self.files.board_confirm.take();
		match op {
			Op::Page(at) => {
				self.files.board_page = at;
				return;
			}
			Op::Remove(_) if confirmed != Some(op) => {
				self.files.board_confirm = Some(op);
				return;
			}
			Op::Run(_) => {
				if self.refresh.is_some() || self.fresh.is_some() || !self.basket.items().is_empty() {
					self.notice = tr("走査を終え、バスケットを空にしてください", "Finish the scan and empty the Basket").into();
					return;
				}
				if confirmed != Some(op) {
					self.files.board_confirm = Some(op);
					return;
				}
			}
			Op::Destination if folder.is_none() => {
				self.files.panel = None;
				self.editing = Some(Action::Files(Cmd::Bench(op)));
				self.set_input_text("");
				return;
			}
			Op::Open => self.files.board_page = 0,
			_ => {}
		}
		let mut add = vec![];
		if op == Op::Add && self.files.current.view.mode == Mode::Arrange {
			if self.files.current.moves.len().saturating_sub(self.files.excluded.len()) > LIMIT {
				self.notice = tr(
					"作業台は512件までです。移動対象を絞ってください",
					"Workbench holds 512 items. Narrow the selection.",
				)
				.into();
				return;
			}
			add.extend(
				self.rows
					.iter()
					.filter(|n| !self.files.excluded.contains(n))
					.filter_map(|id| self.files.current.moves.get(id).cloned()),
			);
			if add.is_empty() {
				self.notice = tr("移動対象を選んでください", "Select moves first").into();
				return;
			}
		}
		let expected = self.files.board_plan.clone();
		let identity = self.files.current.view.source_identity;
		self.start_exec(bus, tr("整理作業台", "Workbench").into(), move |m| {
			if let Some(item) = add.first() {
				routines::check_scope(parent_of(&item.from)?, identity)?;
			}
			let (board, msg) = perform(&Journal::board_path()?, op, &expected, &add, folder.as_deref(), m)?;
			Ok(Output::Workbench(board, msg))
		});
	}
	pub(super) fn draw_bench(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette) {
		use super::super::draw::{fit_path_middle, text};
		let x = r.x + 20.;
		let y = r.y + 16.;
		let count = self.files.board_plan.steps.len();
		let page = (((r.h - 180.) / 56.) as usize).max(1);
		let start = self.files.board_page.min(count.saturating_sub(1));
		let end = (start + page).min(count);
		let half = (r.w - 210.) / 2.;
		let pending = self.files.board_plan.steps.iter().filter(|s| s.selected && !s.undo).count();
		let done = self.files.board_plan.steps.iter().filter(|s| s.selected && s.undo).count();
		text(
			c,
			x,
			y,
			r.w - 160.,
			19.,
			p.ink,
			format!("{}   {} / {count}", tr("整理作業台", "Workbench"), end),
			0.,
		);
		let explanation = if let Some((_, e)) = &self.files.board_plan.issue {
			e.as_str()
		} else if matches!(self.files.board_confirm, Some(Op::Remove(_))) {
			tr(
				"もう一度押すと記録と取消手段を外します。ファイルは残ります。",
				"Confirm to forget this record and its undo. Files stay in place.",
			)
		} else if self.files.board_confirm.is_some() {
			tr(
				"選択した行の元と先を確認し、もう一度押すと実行します。",
				"Review the selected paths. Press again to confirm.",
			)
		} else if count == 0 {
			tr(
				"別の場所でも「仕分け」から「作業台に追加」を選べます。",
				"Use Organize → Add to bench in each source folder.",
			)
		} else {
			tr(
				"行で選択を切替。関連名は一緒に選択。「外す」はファイルを残し、取消記録も外します。",
				"Click rows to toggle related names. Forget removes the record and its undo, never the file.",
			)
		};
		text(c, x, y + 34., r.w - 50., 14., p.accent, explanation, 0.);
		for i in start..end {
			let at = y + 70. + (i - start) as f32 * 56.;
			let row = &self.files.board_plan.steps[i];
			let on = row.selected;
			let ink = if on { p.ink } else { p.dim };
			let label = if row.stage != Stage::Ready {
				tr("要確認", "Review")
			} else if row.undo {
				tr("戻す", "Undo")
			} else {
				tr("移動", "Move")
			};
			let (a, b) = (&row.from, &row.to);
			let left = fit_path_middle(c, &a.display().to_string(), 13., half - 24.);
			let right = fit_path_middle(c, &b.display().to_string(), 13., half - 24.);
			let hit = area(x, at, r.w - 130., 49.);
			if on {
				c.rect(hit, 6., p.raised, 0.);
			}
			self.hits.push((hit, Action::Files(Cmd::Bench(Op::Toggle(i)))));
			text(
				c,
				x + 8.,
				at + 13.,
				76.,
				13.,
				if on { p.mint } else { p.dim },
				if on { label } else { tr("保留", "Skip") },
				0.,
			);
			text(c, x + 86., at + 13., half - 18., 13., ink, left, 0.);
			text(c, x + half + 66., at + 13., 26., 13., p.accent, "→", 0.);
			text(c, x + half + 96., at + 13., half - 12., 13., ink, right, 0.);
			self.tool(
				c,
				area(r.right() - 98., at + 6., 78., 34.),
				Cmd::Bench(Op::Remove(i)),
				if self.files.board_confirm == Some(Op::Remove(i)) {
					tr("確定", "Confirm")
				} else {
					tr("外す", "Forget")
				},
				self.files.board_confirm == Some(Op::Remove(i)),
				p,
			);
		}
		let foot = r.bottom() - 58.;
		for (x0, w, op, label, show) in [
			(x, 54., Op::Page(start.saturating_sub(page)), "←".into(), start > 0),
			(x + 60., 54., Op::Page(end), "→".into(), end < count),
			(
				x + 132.,
				212.,
				Op::Destination,
				tr("選択分の移動先を変更", "Set destination").into(),
				pending > 0,
			),
			(
				r.right() - 448.,
				200.,
				Op::Run(true),
				format!("{} ({done})", tr("元へ戻す", "Undo")),
				done > 0,
			),
			(
				r.right() - 230.,
				210.,
				Op::Run(false),
				format!("{} ({pending})", tr("移動する", "Move")),
				pending > 0,
			),
		] {
			if show {
				let confirm = self.files.board_confirm == Some(op);
				self.tool(
					c,
					area(x0, foot, w, 40.),
					Cmd::Bench(op),
					if confirm { tr("確認して実行", "Confirm") } else { &label },
					confirm,
					p,
				);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	struct Temp(PathBuf);
	impl Temp {
		fn new(path: &Path, name: &str) -> Self {
			let root = path.join(format!("storage-workbench-{name}-{}", std::process::id()));
			fs::create_dir(&root).unwrap();
			Self(root)
		}
	}
	impl Drop for Temp {
		fn drop(&mut self) {
			fs::remove_dir_all(&self.0).unwrap();
		}
	}
	fn fixture(base: &Path, other: &Path) {
		let log = base.join("bench.json");
		let m = Meter::default();
		let lease = Journal::at(log.clone()).unwrap();
		assert!(Journal::at(log.clone()).is_err());
		drop(lease);
		let mut plan = Board::default();
		for (dir, name, data) in [("A", "movie.mp4", "a"), ("A", "movie.ja.srt", "b"), ("B", "notes.pdf", "c")] {
			let scope = base.join(dir);
			if !scope.exists() {
				fs::create_dir(&scope).unwrap();
			}
			let from = scope.join(name);
			fs::write(&from, data.repeat(300_000)).unwrap();
			let row = Transfer {
				mark: FileMark::current(&from).unwrap(),
				from,
				to: scope.join("Sorted").join(name),
			};
			plan = perform(&log, Op::Add, &plan, &[row], None, &m).unwrap().0;
		}
		plan = perform(&log, Op::Toggle(0), &plan, &[], None, &m).unwrap().0;
		assert!(!plan.steps[0].selected && !plan.steps[1].selected && plan.steps[2].selected);
		plan = perform(&log, Op::Toggle(1), &plan, &[], None, &m).unwrap().0;
		plan = perform(&log, Op::Destination, &plan, &[], Some(other), &m).unwrap().0;
		fs::write(other.join("notes.pdf"), "occupied").unwrap();
		let failed = perform(&log, Op::Run(false), &plan, &[], None, &m).unwrap().0;
		assert!(failed.issue.is_some());
		assert!(plan.steps.iter().all(|s| s.from.exists()));
		assert_eq!(fs::read(other.join("notes.pdf")).unwrap(), b"occupied");
		fs::remove_file(other.join("notes.pdf")).unwrap();
		let moved = perform(&log, Op::Run(false), &plan, &[], None, &m).unwrap().0;
		assert!(moved.issue.is_none(), "{:?}", moved.issue);
		assert!(moved.steps.iter().all(|s| s.undo && s.from.exists() && missing(&s.to)));
		assert!(perform(&log, Op::Run(true), &plan, &[], None, &m).is_err());
		let restored = perform(&log, Op::Run(true), &moved, &[], None, &m).unwrap().0;
		assert!(restored.issue.is_none(), "{:?}", restored.issue);
		for (row, letter) in restored.steps.iter().zip(*b"abc") {
			assert_eq!(fs::read(&row.from).unwrap(), vec![letter; 300_000]);
			assert!(missing(&row.to));
		}
	}
	#[test]
	fn multi_root_plan() {
		let root = Temp::new(&std::env::temp_dir(), "two");
		let other = Temp::new(&root.0, "other");
		fixture(&root.0, &other.0);
	}
	#[test]
	fn interrupted_before_and_after_rename() {
		let root = Temp::new(&std::env::temp_dir(), "interrupt");
		let from = root.0.join("report.txt");
		let to = root.0.join("saved.txt");
		fs::write(&from, b"document").unwrap();
		let mark = FileMark::current(&from).unwrap();
		let mut row = Step::new(&Transfer {
			from: from.clone(),
			to: to.clone(),
			mark: mark.clone(),
		})
		.unwrap();
		row.stage = Stage::Started;
		row.reconcile().unwrap();
		assert!(!row.undo);
		row.stage = Stage::Started;
		mark.move_to(&from, &to).unwrap();
		row.reconcile().unwrap();
		assert!(row.undo);
		assert_eq!(row.from, to);
	}
	#[test]
	#[ignore = "requires a second writable volume"]
	fn real_volume_move_and_undo() {
		let root = Temp::new(&std::env::temp_dir(), "primary");
		let other = Temp::new(Path::new(&std::env::var_os("UNSTORAGE_TEST_VOLUME").unwrap()), "second");
		assert_ne!(folder_identity(&root.0).unwrap().0, folder_identity(&other.0).unwrap().0);
		fixture(&root.0, &other.0);
		let from = root.0.join("interrupted.txt");
		let to = other.0.join("copy.txt");
		fs::write(&from, b"retained").unwrap();
		let mark = FileMark::current(&from).unwrap();
		let mut row = Step::new(&Transfer {
			from: from.clone(),
			to: to.clone(),
			mark: mark.clone(),
		})
		.unwrap();
		assert!(
			mark.relocate(
				&from,
				&to,
				|| Ok(()),
				|v| {
					row.stage = Stage::Verified(v.record());
					Err("interrupted".into())
				}
			)
			.is_err()
		);
		assert!(row.reconcile().is_err());
		assert_eq!(fs::read(&from).unwrap(), b"retained");
		assert_eq!(fs::read(&to).unwrap(), b"retained");
		fs::remove_file(&from).unwrap();
		row.reconcile().unwrap();
		assert!(row.undo);
	}
}

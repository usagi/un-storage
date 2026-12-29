//! Calendar-based proposals. Each preview and move is scoped to one period.
use super::organize::{plan_to, sortable_kind};
use super::*;
use chrono::{Local, NaiveDate};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::observatory::survey) enum Basis {
	Created,
	Modified,
}
impl Basis {
	pub(super) fn label(self) -> &'static str {
		match self {
			Self::Created => tr("作成日", "Created"),
			Self::Modified => tr("更新日", "Modified"),
		}
	}
}

pub(super) fn modified(seconds: i64) -> Option<NaiveDate> {
	if seconds <= 0 {
		return None;
	}
	Some(chrono::DateTime::from_timestamp(seconds, 0)?.with_timezone(&Local).date_naive())
}

fn file_date(path: &Path, mtime: i64, basis: Basis) -> Option<(NaiveDate, Basis)> {
	if basis == Basis::Created
		&& let Ok(created) = path.symlink_metadata().and_then(|m| m.created())
		&& let Ok(elapsed) = created.duration_since(std::time::UNIX_EPOCH)
		&& let Some(day) = i64::try_from(elapsed.as_secs()).ok().and_then(modified)
	{
		return Some((day, Basis::Created));
	}
	modified(mtime).map(|day| (day, Basis::Modified))
}

#[derive(Default)]
struct Batch {
	label: String,
	rows: Vec<Id>,
	excluded: HashSet<Id>,
}
#[derive(Default)]
pub(super) struct Periods {
	batches: Vec<Batch>,
	index: usize,
	pub(super) dates: HashMap<Id, (NaiveDate, Basis)>,
}
// Use calendar days, including across DST, month and year boundaries.
// Consume from the newest end so that a long run cannot become one unbounded group.
fn windows<T>(mut days: BTreeMap<NaiveDate, T>, merge: impl Fn(&mut T, T)) -> impl Iterator<Item = (NaiveDate, NaiveDate, T)> {
	std::iter::from_fn(move || {
		let (last, mut items) = days.pop_last()?;
		let mut first = last;
		while (last - first).num_days() < 2 && days.last_key_value().is_some_and(|(&day, _)| day.succ_opt() == Some(first)) {
			let (day, more) = days.pop_last()?;
			first = day;
			merge(&mut items, more);
		}
		Some((first, last, items))
	})
}

pub(super) fn summarize(days: BTreeMap<NaiveDate, usize>) -> (usize, usize) {
	windows(days, |a, b| *a += b)
		.filter(|&(_, _, n)| n >= 2)
		.fold((0, 0), |(groups, files), (_, _, n)| (groups + 1, files + n))
}

struct Candidate {
	node: Id,
	mark: FileMark,
	date: NaiveDate,
	source: Basis,
}

pub(super) fn build_periods(d: &Data, t: &mut Table, basis: Basis, m: &Meter) -> Result<(), String> {
	let mut days = BTreeMap::<NaiveDate, Vec<Candidate>>::new();
	let total = t.rows.len();
	m.phase(3, total);
	for (i, n) in t.rows.drain(..).enumerate() {
		m.check()?;
		m.done.store(i, Relaxed);
		if sortable_kind(d, n).is_none() {
			continue;
		}
		let Ok(mark) = FileMark::scanned(&d.t, n) else {
			continue;
		};
		if let Some((date, source)) = file_date(Path::new(&d.path(n)), d.t.mtime_unix_secs[n.0 as usize], basis) {
			days.entry(date).or_default().push(Candidate {
				node: n,
				mark,
				date,
				source,
			});
		}
	}
	for (first, last, items) in windows(days, Extend::extend) {
		m.check()?;
		if items.len() < 2 {
			continue;
		}
		let label = if first == last {
			last.to_string()
		} else {
			format!("{first}_{last}")
		};
		let mut batch = Batch { label, ..Batch::default() };
		for Candidate {
			node: n,
			mark,
			date,
			source,
		} in items
		{
			m.check()?;
			if let Some(item) = plan_to(d, n, &batch.label, mark) {
				batch.rows.push(n);
				t.moves.insert(n, item);
				t.periods.dates.insert(n, (date, source));
			}
		}
		if batch.rows.len() < 2 {
			for n in batch.rows {
				t.moves.remove(&n);
				t.periods.dates.remove(&n);
			}
			continue;
		}
		batch.rows.sort_unstable_by(|&a, &b| {
			t.periods.dates[&b]
				.0
				.cmp(&t.periods.dates[&a].0)
				.then_with(|| d.name(a).cmp(d.name(b)))
		});
		t.periods.batches.push(batch);
	}
	t.skipped = total - t.moves.len();
	if let Some(first) = t.periods.batches.first_mut() {
		std::mem::swap(&mut first.rows, &mut t.rows);
	}
	m.check()
}

impl State {
	pub(super) fn shift_period(&mut self, delta: isize) {
		let periods = &mut self.files.current.periods;
		let next = periods.index.saturating_add_signed(delta);
		if next >= periods.batches.len() || next == periods.index {
			return;
		}
		for i in [periods.index, next] {
			let batch = &mut periods.batches[i];
			std::mem::swap(&mut self.rows, &mut batch.rows);
			std::mem::swap(&mut self.files.excluded, &mut batch.excluded);
		}
		periods.index = next;
		self.offset = 0;
		self.selected = None;
		self.selection = list::Selection::default();
		self.click = None;
		self.hover = None;
	}

	pub(super) fn draw_period(&mut self, c: &mut Canvas<'_>, w: f32, p: Palette, basis: Basis) {
		let root = self.files.root();
		let periods = &self.files.current.periods;
		let i = periods.index;
		let count = periods.batches.len();
		let title = periods.batches.get(i).map_or_else(
			|| tr("まとまりがありません", "No groups found").to_string(),
			|batch| format!("{}   ·   {} / {count}", batch.label, i + 1),
		);
		c.rect(area(22., 135., w - 44., 44.), 8., p.raised, 0.);
		for (j, b) in [Basis::Created, Basis::Modified].into_iter().enumerate() {
			self.tool(
				c,
				area(28. + j as f32 * 108., 141., 102., 32.),
				Cmd::Open(root, Mode::Period(b)),
				b.label(),
				b == basis,
				p,
			);
		}
		if i > 0 {
			self.tool(c, area(258., 141., 44., 32.), Cmd::ShiftPeriod(-1), "←", false, p);
		}
		text(c, 307., 145., 280., 15., p.mint, title, 0.5);
		if i + 1 < count {
			self.tool(c, area(592., 141., 44., 32.), Cmd::ShiftPeriod(1), "→", false, p);
		}
		text(
			c,
			648.,
			146.,
			w - 687.,
			12.,
			p.dim,
			tr(
				"直下のみ · 連続する最大3日 · 2件以上",
				"Loose files · 1–3 consecutive days · 2+ files",
			),
			1.,
		);
		let hint = if basis == Basis::Created {
			tr(
				"作成日が不明なら更新日を使用　·　行を押して対象を切替",
				"Missing creation date uses modified date · Click rows to include or skip",
			)
		} else {
			tr(
				"更新日が近いファイル　·　行を押して対象を切替",
				"Nearby modification dates · Click rows to include or skip",
			)
		};
		text(c, 26., 187., w - 270., 13., p.accent, hint, 0.);
		text(
			c,
			w - 240.,
			187.,
			206.,
			12.,
			p.dim,
			format!("{} {}", tr("対象外", "Skipped"), self.files.current.skipped),
			1.,
		);
	}
}

#[cfg(test)]
mod tests {
	use super::super::organize::transfer;
	use super::*;
	use std::time::{Duration, UNIX_EPOCH};

	fn day(s: &str) -> NaiveDate {
		s.parse().unwrap()
	}
	#[test]
	fn three_day_cap_gaps_and_calendar_boundaries() {
		let days = BTreeMap::from([
			(day("2026-12-29"), 1),
			(day("2026-12-30"), 1),
			(day("2026-12-31"), 1),
			(day("2027-01-01"), 1),
			(day("2027-01-03"), 2),
		]);
		assert_eq!(summarize(days.clone()), (2, 5));
		assert_eq!(
			windows(days, |a, b| *a += b).collect::<Vec<_>>(),
			[
				(day("2027-01-03"), day("2027-01-03"), 2),
				(day("2026-12-30"), day("2027-01-01"), 3),
				(day("2026-12-29"), day("2026-12-29"), 1)
			]
		);
		assert_eq!(modified(0), None);
		assert_eq!(modified(i64::MAX), None);
		let missing = Path::new("missing-folder/unknown");
		assert_eq!(
			file_date(missing, 1_700_000_000, Basis::Created),
			modified(1_700_000_000).map(|date| (date, Basis::Modified))
		);
	}
	struct Fixture(PathBuf);
	impl Drop for Fixture {
		fn drop(&mut self) {
			fs::remove_dir_all(&self.0).unwrap();
		}
	}
	#[test]
	fn mixed_types_period_navigation_and_scoped_undo() {
		let dir = std::env::temp_dir().join(format!("storage-periods-{}", std::process::id()));
		fs::create_dir(&dir).unwrap();
		let _cleanup = Fixture(dir.clone());
		let name = "2026-08-01_2026-08-02";
		let dest = dir.join(name);
		fs::create_dir(&dest).unwrap();
		fs::write(dest.join("conflict.jpg"), b"original").unwrap();
		let write = |file: &str, date: &str| {
			let at = day(date)
				.and_hms_opt(12, 0, 0)
				.unwrap()
				.and_local_timezone(Local)
				.single()
				.unwrap()
				.timestamp();
			let path = dir.join(file);
			fs::write(&path, file).unwrap();
			File::options()
				.write(true)
				.open(&path)
				.unwrap()
				.set_modified(UNIX_EPOCH + Duration::from_secs(at.try_into().unwrap()))
				.unwrap();
		};
		for (file, date) in [
			("photo.jpg", "2026-08-01"),
			("invoice.pdf", "2026-08-02"),
			("conflict.jpg", "2026-08-02"),
			("x.mp4", "2026-05-01"),
			("y.zip", "2026-05-01"),
			("only.txt", "2026-02-01"),
			("tool.exe", "2026-08-01"),
			(".private.txt", "2026-08-01"),
		] {
			write(file, date);
		}
		let meter = Meter::default();
		let tree = data::open_any_target(&dir, &meter, FileTableUse::Never).unwrap();
		let d = Arc::new(Data::new(Arc::new(tree), None, &meter).unwrap());
		let view = View {
			mode: Mode::Period(Basis::Modified),
			..View::default()
		};
		let t = build(&d, view.clone(), &[], &meter).unwrap();
		assert_eq!(t.periods.batches.len(), 2);
		assert_eq!(t.periods.batches[0].label, name);
		assert_eq!(t.rows.len(), 2);
		assert_eq!(t.moves.len(), 4);
		assert!(!dest.join("invoice.pdf").exists());
		let mut state = State::default();
		state.finish(Ok(Output::Tree(d.clone())));
		state.accept_files(ResultView::new(t, 0));
		let invoice = state.rows[0];
		assert_eq!(d.name(invoice), "invoice.pdf");
		state.files.excluded.insert(invoice);
		state.shift_period(1);
		assert_eq!(state.files.excluded.len(), 0);
		assert_eq!(state.rows.len(), 2);
		assert!(
			state
				.rows
				.iter()
				.all(|n| state.files.current.moves[n].to.starts_with(dir.join("2026-05-01")))
		);
		state.shift_period(-1);
		assert!(state.files.excluded.contains(&invoice));
		let item = &state.files.current.moves[&state.rows[1]];
		let undo = transfer(item).unwrap();
		assert_eq!(fs::read(dest.join("photo.jpg")).unwrap(), b"photo.jpg");
		assert!(dir.join("invoice.pdf").exists() && dir.join("x.mp4").exists());
		assert_eq!(fs::read(dest.join("conflict.jpg")).unwrap(), b"original");
		transfer(&undo).unwrap();
		assert!(dir.join("photo.jpg").exists());
		fs::write(dir.join("Cargo.toml"), b"").unwrap();
		assert!(build(&d, view, &[], &meter).is_err());
	}
}

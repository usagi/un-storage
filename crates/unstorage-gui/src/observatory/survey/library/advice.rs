//! Folder suggestions are computed once from scan metadata. No files are opened here.
use super::organize::sortable_kind;
use super::*;

pub(super) const PROJECT_MARKERS: [&str; 17] = [
	".git",
	"Cargo.toml",
	"package.json",
	"pyproject.toml",
	"CMakeLists.txt",
	"go.mod",
	"pom.xml",
	"settings.gradle",
	"settings.gradle.kts",
	"build.gradle",
	"build.gradle.kts",
	"project.godot",
	"ProjectSettings",
	"pubspec.yaml",
	"global.json",
	"setup.py",
	"pyvenv.cfg",
];

#[derive(Default, Debug)]
pub(super) struct Advice {
	mixed: Option<(usize, usize)>,
	matching: usize,
	related: usize,
	groups: usize,
	cluster: usize,
	pub(super) older: Option<(usize, String)>,
	pub dismissed: bool,
}

impl Advice {
	pub(super) fn visible(&self) -> bool {
		!self.dismissed && (self.related > 0 || self.cluster > 0 || self.mixed.is_some() || self.matching > 0 || self.older.is_some())
	}

	pub(super) fn inspect(d: &Data, root: Id, rows: &[Id], meter: &Meter) -> Result<Self, String> {
		let mut out = Self::default();
		if rows.len() < 2 || check_folder(d, root).is_err() {
			return Ok(out);
		}
		let mut sizes = HashMap::<u64, usize>::new();
		let mut companions = HashMap::<String, u8>::new();
		let mut counts = [0usize; 5];
		let mut older = 0;
		let mut days = std::collections::BTreeMap::<chrono::NaiveDate, usize>::new();
		let date = chrono::Local::now().date_naive() - chrono::Months::new(6);
		let cutoff = date
			.and_hms_opt(0, 0, 0)
			.and_then(|v| v.and_local_timezone(chrono::Local).earliest())
			.map_or(0, |dt| dt.timestamp());
		for (i, &n) in rows.iter().enumerate() {
			if i % 8192 == 0 {
				meter.check()?;
			}
			let name = d.name(n);
			if PROJECT_MARKERS.iter().any(|s| name.eq_ignore_ascii_case(s)) {
				return Ok(Self::default());
			}
			let j = n.0 as usize;
			let flags = d.t.flags[j];
			if flags.covers_managed_data()
				|| d.dir(n)
				|| d.t.stamp[j] == 0
				|| name.starts_with(['.', '~'])
				|| [
					Flags::IS_SYMLINK_OR_JUNCTION,
					Flags::IS_CLOUD_PLACEHOLDER,
					Flags::ACCESS_DENIED,
					Flags::IS_HARDLINK_DEDUPED,
				]
				.iter()
				.any(|&f| flags.contains(f))
			{
				continue;
			}
			if let Some((stem, role)) = daily::companion(&name.to_lowercase()) {
				*companions.entry(stem.to_owned()).or_default() |= role;
			}
			let len = d.t.logical_bytes[j];
			if len > 0 {
				let count = sizes.entry(len).or_default();
				*count += 1;
				if *count == 2 {
					out.matching += 2;
				} else if *count > 2 {
					out.matching += 1;
				}
			}
			if let Some(kind) = sortable_kind(d, n)
				&& let Some(idx) = KINDS.iter().position(|k| k.1 == kind)
			{
				counts[idx] += 1;
				if let Some(day) = periods::modified(d.t.mtime_unix_secs[j]) {
					*days.entry(day).or_default() += 1;
				}
				if (1..cutoff).contains(&d.t.mtime_unix_secs[j]) {
					older += 1;
				}
			}
		}
		out.related = companions.values().filter(|&&r| daily::family(r)).count();
		(out.groups, out.cluster) = periods::summarize(days);
		let loose = counts.iter().sum::<usize>();
		let kinds = counts.iter().filter(|&&n| n > 0).count();
		if loose >= 6 && kinds >= 2 {
			out.mixed = Some((loose, kinds));
		} else if loose >= 12 && older >= 6 {
			out.older = Some((older, format!("before:{date}")));
		}
		Ok(out)
	}
}

impl State {
	pub(super) fn draw_advice(&mut self, c: &mut Canvas<'_>, w: f32, p: Palette) {
		let a = &self.files.current.advice;
		if !a.visible() {
			return;
		}
		let mut prompts = Vec::with_capacity(2);
		if a.related > 0 {
			let count = a.related;
			let why = if i18n::is_ja() {
				format!("本体と関連ファイルの候補 {count} 組")
			} else {
				format!("{count} possible sets of related files")
			};
			prompts.push((why, Cmd::Recipe(Recipe::Related), tr("組ごとに確認", "Review sets")));
		} else if let Some((count, kinds)) = a.mixed {
			let why = if i18n::is_ja() {
				format!("直下に {kinds} 種類・{count} 件が混在")
			} else {
				format!("{count} loose files across {kinds} types")
			};
			prompts.push((why, Cmd::Preview, tr("仕分け案を見る", "Plan moves")));
		} else if let Some((count, _)) = &a.older {
			let why = if i18n::is_ja() {
				format!("直下に半年以上更新のないファイルが {count} 件")
			} else {
				format!("{count} loose files unchanged for 6+ months")
			};
			prompts.push((why, Cmd::Older, tr("配下も探す", "Find older files")));
		}
		if a.matching > 0 {
			let count = a.matching;
			let why = if i18n::is_ja() {
				format!("直下に同サイズのファイルが {count} 件")
			} else {
				format!("{count} loose files share sizes")
			};
			prompts.push((why, Cmd::Compare, tr("重複を確かめる", "Check copies")));
		}
		if a.cluster > 0 {
			let count = a.cluster;
			let why = if i18n::is_ja() {
				format!("更新日が近い {count} 件 · {} 組", a.groups)
			} else {
				format!(
					"{count} files · {} {}",
					a.groups,
					if a.groups == 1 { "date group" } else { "date groups" }
				)
			};
			prompts.push((
				why,
				Cmd::Open(self.files.root(), Mode::Period(Basis::Modified)),
				tr("時期でまとめる", "Group by date"),
			));
		}
		let width = (w - 112.) / prompts.len() as f32;
		for (i, (why, cmd, action)) in prompts.into_iter().enumerate() {
			let x = 22. + width * i as f32;
			let accent = match cmd {
				Cmd::Compare => p.blue,
				Cmd::Open(_, _) => p.accent,
				_ => p.mint,
			};
			c.rect(area(x, 135., width - 8., 44.), 8., p.raised, 0.);
			c.rect(area(x + 10., 145., 3., 24.), 1.5, accent, 0.);
			let compact = width < 430.;
			text(
				c,
				x + 24.,
				if compact { 136. } else { 146. },
				if compact { width - 44. } else { width - 185. },
				13.,
				p.ink,
				why,
				0.,
			);
			draw_quiet_button(
				self,
				c,
				if compact {
					area(x + 16., 155., width - 34., 23.)
				} else {
					area(x + width - 154., 141., 140., 32.)
				},
				Action::Files(cmd),
				action,
				false,
				p,
			);
		}
		draw_quiet_button(
			self,
			c,
			area(w - 88., 141., 66., 32.),
			Action::Files(Cmd::Dismiss),
			tr("閉じる", "Hide"),
			false,
			p,
		);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn inspect(names: &[&str], same_size: bool) -> Advice {
		let (d, _) = super::super::super::tests::opened("C:/workspace", |t| {
			for (i, name) in names.iter().enumerate() {
				let size = if same_size { 128 } else { i as u64 + 1 };
				let id = t.add_node(Id(0), name, size, 4096, 1 + i64::try_from(i).unwrap() * 2 * 86400, Flags::default());
				t.stamp[id.0 as usize] = 1;
			}
		});
		build(&d, View::default(), &[], &Meter::default()).unwrap().advice
	}
	#[test]
	fn small_mixed_folders_and_same_size_candidates() {
		let names = ["a.jpg", "b.pdf", "c.mp4", "d.wav", "e.png", "f.txt"];
		assert!(!inspect(&names[..5], false).visible());
		let a = inspect(&names, true);
		assert_eq!(a.mixed, Some((6, 4)));
		assert_eq!(a.matching, 6);
		assert!(!inspect(&["Cargo.toml", "a.jpg", "b.jpg"], true).visible());
	}
	#[test]
	fn older_files_are_reviewed_only_in_busy_folders() {
		let names: Vec<_> = (0..12).map(|i| format!("file{i}.pdf")).collect();
		let names: Vec<_> = names.iter().map(String::as_str).collect();
		assert!(!inspect(&names[..11], false).visible());
		let mut a = inspect(&names, false);
		let (n, q) = a.older.as_ref().unwrap();
		assert_eq!(*n, 12);
		assert!(filters::Filters::parse(q).is_ok());
		a.dismissed = true;
		assert!(!a.visible());
	}
}

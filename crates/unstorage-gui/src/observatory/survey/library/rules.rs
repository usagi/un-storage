//! Explicit folder recipes. A recipe describes a preview, never an unattended move.
use super::*;
use image::{ImageDecoder as _, ImageReader};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::observatory::survey) enum Recipe {
	#[default]
	Kind,
	Year,
	Month,
	Day,
	Taken,
	Named,
	Numbered,
	Downloads,
	Tasks,
	Related,
	Batch,
	Draft,
}
impl Recipe {
	pub(super) fn daily(self) -> bool {
		matches!(self, Self::Downloads | Self::Tasks | Self::Related | Self::Batch)
	}
}
#[derive(Default, Clone, Debug)]
pub(super) struct Rule {
	pub recipe: Recipe,
	pub name: String,
	pub only: HashSet<Id>,
}
fn reserved(name: &str) -> bool {
	let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
	matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
		|| ["com", "lpt"].iter().any(|prefix| {
			stem.strip_prefix(prefix)
				.is_some_and(|v| matches!(v, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
		})
}
pub(super) fn valid(name: &str) -> bool {
	!name.is_empty()
		&& !reserved(name)
		&& !name.starts_with(['.', '~'])
		&& !name.ends_with(['.', ' '])
		&& name.len() <= 180
		&& !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
		&& !name.chars().any(char::is_control)
		&& !["target", "node_modules", "build", "deps", "incremental"]
			.iter()
			.any(|s| name.eq_ignore_ascii_case(s))
}

fn taken(path: &Path) -> Option<chrono::NaiveDate> {
	taken_time(path).map(|v| v.date())
}
pub(super) fn taken_time(path: &Path) -> Option<chrono::NaiveDateTime> {
	if path.metadata().ok()?.len() > 64 << 20 {
		return None;
	}
	let mut reader = ImageReader::new(std::io::BufReader::new(File::open(path).ok()?))
		.with_guessed_format()
		.ok()?;
	let mut limits = image::Limits::default();
	limits.max_alloc = Some(64 << 20);
	limits.max_image_width = Some(16384);
	limits.max_image_height = Some(16384);
	reader.limits(limits);
	let bytes = reader.into_decoder().ok()?.exif_metadata().ok()??;
	exif_time(&bytes)
}
#[cfg(test)]
fn exif_date(bytes: &[u8]) -> Option<chrono::NaiveDate> {
	exif_time(bytes).map(|v| v.date())
}
pub(super) fn exif_time(bytes: &[u8]) -> Option<chrono::NaiveDateTime> {
	exif_ascii(bytes, false).and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S").ok())
}
pub(super) fn exif_ascii(bytes: &[u8], camera: bool) -> Option<&str> {
	let data = bytes.strip_prefix(b"Exif\0\0").unwrap_or(bytes);
	let little = match data.get(..4)? {
		b"II*\0" => true,
		b"MM\0*" => false,
		_ => return None,
	};
	let short = |at: usize| -> Option<u16> {
		let b = data.get(at..at.checked_add(2)?)?.try_into().ok()?;
		Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
	};
	let long = |at: usize| -> Option<usize> {
		let b = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
		Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as usize)
	};
	let tag = |offset: usize, key: u16, ty: u16, count: usize| -> Option<usize> {
		let len = usize::from(short(offset)?);
		for i in 0..len {
			let at = offset + 2 + i * 12;
			if short(at)? == key && short(at + 2)? == ty && long(at + 4)? == count {
				return long(at + 8);
			}
		}
		None
	};
	if camera {
		let offset = long(4)?;
		for i in 0..usize::from(short(offset)?) {
			let entry = offset + 2 + i * 12;
			if short(entry)? != 0x0110 || short(entry + 2)? != 2 {
				continue;
			}
			let len = long(entry + 4)?;
			if !(2..=128).contains(&len) {
				return None;
			}
			let at = if len <= 4 { entry + 8 } else { long(entry + 8)? };
			let s = std::str::from_utf8(data.get(at..at.checked_add(len)?)?)
				.ok()?
				.trim_end_matches('\0')
				.trim();
			return (!s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic() || b == b' ')).then_some(s);
		}
		return None;
	}
	let sub = tag(long(4)?, 0x8769, 4, 1)?;
	let at = tag(sub, 0x9003, 2, 20)?;
	let timestamp = std::str::from_utf8(data.get(at..at.checked_add(19)?)?).ok()?;
	Some(timestamp)
}

pub(super) fn plan_rule(d: &Data, n: Id, rule: &Rule, used: &mut HashSet<PathBuf>) -> Option<Transfer> {
	if !rule.only.is_empty() && !rule.only.contains(&n) {
		return None;
	}
	let kind = organize::sortable_kind(d, n)?;
	let mark = FileMark::scanned(&d.t, n).ok()?;
	let modified = || periods::modified(d.t.mtime_unix_secs[n.0 as usize]);
	let folder = match rule.recipe {
		Recipe::Kind | Recipe::Numbered => kind.to_owned(),
		Recipe::Year => modified()?.format("%Y").to_string(),
		Recipe::Month => modified()?.format("%Y-%m").to_string(),
		Recipe::Day => modified()?.to_string(),
		Recipe::Taken if kind == "Pictures" => taken(Path::new(&d.path(n)))?.to_string(),
		Recipe::Named if valid(&rule.name) || Path::new(&rule.name).is_absolute() => rule.name.clone(),
		_ => return None,
	};
	if rule.recipe != Recipe::Numbered {
		return organize::plan_to(d, n, &folder, mark);
	}
	let from = PathBuf::from(d.path(n));
	let base = from.parent()?;
	if base
		.file_name()
		.is_some_and(|n| n.eq_ignore_ascii_case(std::ffi::OsStr::new(&folder)))
	{
		return None;
	}
	let dir = base.join(folder);
	if dir.exists() {
		plain_folder(&dir).ok()?;
	}
	let stem = from.file_stem()?.to_str()?;
	let ext = from.extension()?.to_str()?;
	for i in 1..=1000 {
		let to = if i == 1 {
			dir.join(d.name(n))
		} else {
			dir.join(format!("{stem} ({i}).{ext}"))
		};
		if to.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && used.insert(to.clone()) {
			return Some(Transfer { from, to, mark });
		}
	}
	None
}

impl State {
	pub(in crate::observatory::survey) fn submit_rule(&mut self, input: &str, bus: &EventLoopProxy<Answer>) {
		let (name, query) = input.split_once('|').unwrap_or((input, ""));
		let name = name.trim();
		let query = query.trim();
		if (!valid(name) && !Path::new(name).is_absolute()) || filters::Filters::parse(query).is_err() {
			self.notice = tr(
				"サブフォルダー名と検索条件を確認してください",
				"Check subfolder name and search filter",
			)
			.into();
			return;
		}
		let root = self.files.root();
		let mut only = self.selection.many.clone();
		if only.is_empty()
			&& let Some(n) = self.selected
		{
			only.insert(n);
		}
		let rule = Rule {
			recipe: Recipe::Named,
			name: name.to_owned(),
			only,
		};
		self.files.recipes.retain(|s| s != input);
		self.files.recipes.insert(0, input.to_owned());
		self.files.recipes.truncate(4);
		if let Err(e) = self.files.save() {
			self.notice = e;
			return;
		}
		self.visit(
			bus,
			View {
				root,
				mode: Mode::Arrange,
				rule,
				query: query.to_owned(),
				..View::default()
			},
			0,
		);
	}
	pub(super) fn draw_recipes(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette) {
		let x = r.x + 24.;
		let y = r.y + 24.;
		text(c, x, y, r.w - 180., 19., p.ink, tr("仕分け方法を選ぶ", "Organize loose files"), 0.);
		text(
			c,
			x,
			y + 38.,
			r.w - 60.,
			14.,
			p.dim,
			tr(
				"直下のみ。撮影日は写真の EXIF を読み、連番は同名・同サイズの内容を照合します。",
				"Loose files only. Date taken reads EXIF. Numbering compares contents for matching names and sizes.",
			),
			0.,
		);
		let root = self.files.root();
		for (i, (recipe, label)) in [
			(Recipe::Kind, tr("種類別", "By type")),
			(Recipe::Numbered, tr("種類別・同名は連番", "By type · number conflicts")),
			(Recipe::Year, tr("更新年", "Year modified")),
			(Recipe::Month, tr("更新年月", "Month modified")),
			(Recipe::Day, tr("更新日", "Day modified")),
			(Recipe::Taken, tr("写真の撮影日", "Date taken")),
		]
		.into_iter()
		.enumerate()
		{
			self.tool(
				c,
				area(x + (i % 2) as f32 * 318., y + 78. + (i / 2) as f32 * 48., 306., 38.),
				Cmd::Recipe(recipe),
				label,
				false,
				p,
			);
		}
		self.tool(
			c,
			area(x, y + 226., 306., 38.),
			Cmd::Named,
			tr("選択・条件でまとめる", "Group by selection or filter"),
			false,
			p,
		);
		let count = self.selection.many.len().max(usize::from(self.selected.is_some()));
		let hint = if count > 0 {
			format!("{} {count}", tr("選択数", "Selected"))
		} else {
			tr("例：旅行 | *.jpg", "Example: Trip | *.jpg").to_owned()
		};
		text(c, x + 320., y + 232., r.w - 370., 14., p.accent, hint, 0.);
		text(
			c,
			x,
			y + 282.,
			r.w - 80.,
			13.,
			p.dim,
			tr(
				"名前または走査内の既存フォルダーの絶対パス | 検索条件。未選択なら直下全体。直近4件を保存。",
				"Name or existing absolute folder in this scan | filter. No selection means all loose files. The last four rules are saved.",
			),
			0.,
		);
		for (i, (recipe, label)) in [
			(Recipe::Downloads, tr("ダウンロード整理", "Downloads")),
			(Recipe::Tasks, tr("作業ごとにまとめる", "Group by task")),
			(Recipe::Batch, tr("保存条件を適用", "Saved rules")),
			(Recipe::Related, tr("本体と関連ファイル", "Related files")),
		]
		.into_iter()
		.enumerate()
		{
			self.tool(
				c,
				area(x + i as f32 * 195., y + 332., 187., 36.),
				Cmd::Recipe(recipe),
				label,
				false,
				p,
			);
		}
		self.tool(
			c,
			area(x + 780., y + 332., (r.w - 825.).min(150.), 36.),
			Cmd::Recipe(Recipe::Draft),
			tr("下書きを開く", "Open draft"),
			false,
			p,
		);
		self.tool(
			c,
			area(x, y + 387., 245., 36.),
			Cmd::Routines,
			tr("この場所のルール", "Rules for this folder"),
			false,
			p,
		);
		text(
			c,
			x + 260.,
			y + 393.,
			r.w - 315.,
			13.,
			p.dim,
			tr(
				"右の履歴で「サブフォルダー名 | 検索条件」に名前を付けて保存できます。",
				"Save a recent “subfolder | filter” rule on the right to reuse it here.",
			),
			0.,
		);
		let column = x + 646.;
		let width = r.w - 712.;
		for i in 0..self.files.recipes.len() {
			let label = self.files.recipes[i].clone();
			let at = y + 78. + i as f32 * 48.;
			let reusable = label
				.split_once('|')
				.is_some_and(|(name, condition)| valid(name.trim()) && !condition.trim().is_empty());
			self.tool(
				c,
				area(column, at, width - if reusable { 134. } else { 62. }, 38.),
				Cmd::RecallRule(i),
				&label,
				false,
				p,
			);
			if reusable {
				self.tool(
					c,
					area(column + width - 128., at, 66., 38.),
					Cmd::SaveRoutine(i),
					tr("保存", "Save"),
					false,
					p,
				);
			}
			self.tool(
				c,
				area(column + width - 56., at, 56., 38.),
				Cmd::ForgetRule(i),
				tr("解除", "Clear"),
				false,
				p,
			);
		}
		text(c, x, y + 310., r.w - 80., 13., p.dim, self.data.as_ref().unwrap().path(root), 0.);
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn camera_model_is_bounded() {
		let b = b"II*\0\x08\0\0\0\x01\0\x10\x01\x02\0\x06\0\0\0\x1a\0\0\0\0\0\0\0Alpha\0";
		assert_eq!(exif_ascii(b, true), Some("Alpha"));
		for end in 0..b.len() {
			assert!(exif_ascii(&b[..end], true).is_none());
		}
	}
	#[test]
	fn reads_only_original_date_with_checked_offsets() {
		let mut b =
			b"II*\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0\x01\0\x03\x90\x02\0\x14\0\0\0\x2c\0\0\0\0\0\0\0".to_vec();
		b.extend_from_slice(b"2024:02:29 08:11:12\0");
		assert_eq!(exif_date(&b).unwrap().to_string(), "2024-02-29");
		for end in 0..b.len() - 1 {
			assert!(exif_date(&b[..end]).is_none());
		}
		b[4..8].fill(255);
		assert!(exif_date(&b).is_none());
		for s in [
			".",
			"..",
			"../x",
			"a:b",
			"a/b",
			"a\\b",
			".git",
			"target",
			"CON.txt",
			"Lpt3",
			"aux.jpg",
			"COM¹.txt",
		] {
			assert!(!valid(s));
		}
	}
}

//! Predictable first-match rules, always reviewed as individual moves.
use super::*;

fn installer(name: &str) -> Option<(String, Vec<u32>)> {
	let (stem, ext) = name.rsplit_once('.')?;
	if !matches!(ext, "msi" | "msix" | "deb" | "rpm" | "dmg" | "pkg" | "appimage")
		&& !(ext == "exe" && (stem.contains("setup") || stem.contains("install")))
	{
		return None;
	}
	let mut version = vec![];
	let mut family = String::new();
	for part in stem.split(['-', '_', ' ']) {
		let numbers = part
			.trim_start_matches('v')
			.split('.')
			.map(str::parse)
			.collect::<Result<Vec<u32>, _>>();
		if let Ok(v) = numbers
			&& v.len() >= 2
			&& version.is_empty()
		{
			version = v;
		} else {
			family.push_str(part);
			family.push('-');
		}
	}
	if family.is_empty() {
		return None;
	}
	family.push_str(ext);
	Some((family, version))
}
fn copy_name(s: &str) -> bool {
	s.strip_suffix(')')
		.and_then(|s| s.rsplit_once('('))
		.is_some_and(|(base, num)| !base.trim().is_empty() && num.parse::<u32>().is_ok())
		|| s.ends_with(" - copy")
		|| s.ends_with(" - コピー")
}
fn task(s: &str) -> Option<&str> {
	let prefix = s.split_once(['-', '_', ' '])?.0;
	(prefix.chars().count() >= 2 && prefix.chars().any(char::is_alphabetic) && rules::valid(prefix)).then_some(prefix)
}
// Only pair files in the same directory. Never infer equality from the stem.
pub(super) fn companion(name: &str) -> Option<(&str, u8)> {
	let (stem, ext) = name.rsplit_once('.')?;
	let (stem, role) = match ext {
		"cr2" | "cr3" | "dng" | "nef" | "arw" | "orf" | "raf" | "rw2" => (stem, 1),
		"jpg" | "jpeg" | "png" | "webp" | "heic" => (stem, 2),
		"mov" | "mkv" | "mp4" | "webm" | "avi" => (stem, 4),
		"ass" | "vtt" | "srt" | "xmp" | "lrc" => (stem.strip_suffix(".ja").or_else(|| stem.strip_suffix(".en")).unwrap_or(stem), 8),
		"msi" | "msix" | "exe" | "deb" | "rpm" => (stem, 16),
		"pdf" | "txt" | "md" => (stem, 32),
		_ => return None,
	};
	(rules::valid(stem) && stem.len() <= 150).then_some((stem, role))
}
pub(super) fn family(roles: u8) -> bool {
	(roles & 0b101 != 0 && roles & 0b1010 != 0) || (roles & 2 != 0 && roles & 8 != 0) || (roles & 0b11_0000 == 0b11_0000)
}
#[test]
fn companions_require_a_source_and_a_related_format() {
	assert_eq!(companion("movie.ja.srt"), Some(("movie", 8)));
	assert!(family(4 | 8) && family(1 | 2) && family(16 | 32));
	assert!(!family(2) && !family(32 | 8));
	assert!(companion("../unsafe.jpg").is_none());
}
pub(super) fn propose(d: &Data, t: &mut Table, m: &Meter) -> Result<(), String> {
	let mut latest = HashMap::<String, Vec<u32>>::new();
	let mut counts = HashMap::<String, usize>::new();
	let mut dirs = HashSet::new();
	let mut families = HashMap::<String, u8>::new();
	let recipe = t.view.rule.recipe;
	let mut saved = vec![];
	if recipe == Recipe::Batch {
		for input in &t.view.batch {
			if let Some((name, q)) = input.split_once('|')
				&& rules::valid(name.trim())
				&& !q.trim().is_empty()
			{
				saved.push((name.trim(), filters::Filters::parse(q.trim())?));
			}
		}
		if saved.is_empty() {
			return Err(tr(
				"条件付きの仕分けを先に保存してください",
				"First save a subfolder rule with a filter",
			)
			.into());
		}
	}
	for n in d.t.children_of(t.view.root) {
		m.check()?;
		let name = d.name(n).to_lowercase();
		if d.dir(n) {
			dirs.insert(name);
			continue;
		}
		if recipe == Recipe::Related
			&& let Some((stem, role)) = companion(&name)
		{
			*families.entry(stem.to_owned()).or_default() |= role;
		}
		if let Some((key, v)) = installer(&name) {
			let value = latest.entry(key).or_default();
			if *value < v {
				*value = v;
			}
		}
		if let Some(key) = task(&name) {
			*counts.entry(key.into()).or_default() += 1;
		}
	}
	for n in std::mem::take(&mut t.rows) {
		m.check()?;
		let lower = d.name(n).to_lowercase();
		let stem = lower.rsplit_once('.').map_or(lower.as_str(), |v| v.0);
		let kind = organize::sortable_kind(d, n);
		let folder = match recipe {
			Recipe::Batch => kind.and_then(|_| {
				saved
					.iter()
					.find(|(_, f)| f.matches_name(&lower) && f.accepts(d, n))
					.map(|(s, _)| s.to_string())
			}),
			Recipe::Related => {
				companion(&lower).and_then(|(key, _)| families.get(key).filter(|&&roles| family(roles)).map(|_| format!("Set - {key}")))
			}
			Recipe::Tasks => kind.and_then(|_| {
				task(stem)
					.filter(|key| counts.get(*key).copied().unwrap_or_default() >= 2)
					.map(|key| format!("Task - {key}"))
			}),
			_ if lower.starts_with(['.', '~']) || lower.contains('\u{fffd}') => None,
			_ if copy_name(stem) && kind.is_some() => Some("Possible copies".into()),
			_ if kind == Some("Archives") && dirs.contains(stem) => Some("Archives with matching folders".into()),
			_ => installer(&lower)
				.map(|(family, v)| {
					if !v.is_empty() && latest[&family] > v {
						"Earlier installers"
					} else {
						"Installers"
					}
					.into()
				})
				.or_else(|| kind.map(str::to_owned)),
		};
		if let Some(folder) = folder
			&& let Ok(mark) = FileMark::scanned(&d.t, n)
			&& let Some(item) = organize::plan_to(d, n, &folder, mark)
		{
			t.moves.insert(n, item);
			t.rows.push(n);
		} else {
			t.skipped += 1;
		}
	}
	if recipe == Recipe::Related {
		let mut ready = HashMap::<PathBuf, u8>::new();
		for item in t.moves.values() {
			if let Some((_, role)) = companion(&item.from.file_name().unwrap_or_default().to_string_lossy().to_lowercase()) {
				*ready.entry(item.to.parent().unwrap().to_owned()).or_default() |= role;
			}
		}
		let before = t.rows.len();
		t.moves.retain(|_, v| ready.get(v.to.parent().unwrap()).is_some_and(|&r| family(r)));
		t.rows.retain(|n| t.moves.contains_key(n));
		t.skipped += before - t.rows.len();
	}
	t.rows.sort_unstable_by(|a, b| t.moves[a].to.cmp(&t.moves[b].to));
	Ok(())
}

impl Files {
	pub(super) fn number_rows(&mut self, d: &Data, rows: &[Id]) -> Result<(), String> {
		let t = &self.current;
		if t.view.mode != Mode::Arrange || rows.is_empty() {
			return Err(tr("仕分けを開いてください", "Open Organize").into());
		}
		let scope = PathBuf::from(d.path(t.view.root));
		let rules = unstorage_core::protection::Protection::load();
		let mut planned = Vec::new();
		let mut used = HashSet::new();
		for &id in rows {
			let item = t
				.moves
				.get(&id)
				.ok_or_else(|| tr("一覧を開き直してください", "Reopen the plan").to_owned())?;
			if self.excluded.contains(&id) {
				used.insert(item.to.to_string_lossy().to_lowercase());
				continue;
			}
			let invalid = || {
				format!(
					"{}  {}",
					tr(
						"直下の新しいフォルダー名・日付・拡張子を確認してください",
						"Check local folder, date and extension"
					),
					item.from.display()
				)
			};
			if item.to.parent().and_then(Path::parent) != Some(&scope) {
				return Err(invalid());
			}
			let ext = item.from.extension().and_then(|s| s.to_str()).ok_or_else(invalid)?;
			let date = periods::modified(d.t.mtime_unix_secs[id.0 as usize]).ok_or_else(invalid)?;
			let name = format!("{date}-{:04}.{ext}", planned.len() + 1);
			let to = item.to.with_file_name(&name);
			if !rules::valid(&name)
				|| rules.blocks(&to, true)
				|| !to.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
			{
				return Err(format!(
					"{}  {}",
					tr("この名前には変更できません", "Name unavailable"),
					to.display()
				));
			}
			planned.push((id, to));
		}
		if planned.is_empty() || planned.iter().any(|(_, p)| !used.insert(p.to_string_lossy().to_lowercase())) {
			return Err(tr("対象と重複する名前を確認してください", "Check selection and conflicting names").into());
		}
		for (id, to) in planned {
			if let Some(item) = self.current.moves.get_mut(&id) {
				item.to = to;
			}
			self.current.conflicts.remove(&id);
		}
		self.current.branches.clear();
		self.update_impact();
		Ok(())
	}
	pub(in crate::observatory::survey) fn redirect_row(&mut self, from: Id, target: Id) -> Result<(), String> {
		let t = &mut self.current;
		if t.view.mode != Mode::Arrange || from == target || self.excluded.contains(&target) || self.excluded.contains(&from) {
			return Err(tr("移動対象の行どうしで指定してください", "Use two included rows").into());
		}
		let error = || tr("移動先を確認できません", "Cannot verify destination").to_string();
		let dir = t.moves.get(&target).and_then(|v| v.to.parent()).ok_or_else(error)?;
		let source = t.moves.get(&from).ok_or_else(error)?;
		if source.to.parent() == Some(dir) {
			return Ok(());
		}
		if !dir.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
			plain_folder(dir)?;
			organize::check_project(dir)?;
		}
		let rules = unstorage_core::protection::Protection::load();
		let mut names: HashSet<_> = t.moves.values().map(|v| v.to.to_string_lossy().to_lowercase()).collect();
		let mut changes = Vec::new();
		for (&id, item) in &t.moves {
			if id != from && (t.view.rule.recipe != Recipe::Related || item.to.parent() != source.to.parent()) {
				continue;
			}
			let dest = dir.join(item.to.file_name().ok_or_else(error)?);
			if self.excluded.contains(&id) || rules.blocks(&item.from, true) || rules.blocks(&dest, true) {
				return Err(error());
			}
			item.mark.check(&item.from)?;
			if !dest.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
				|| !names.insert(dest.to_string_lossy().to_lowercase())
			{
				return Err(tr("同名のファイルまたは移動予定があります", "Destination name is already in use").into());
			}
			changes.push((id, dest));
		}
		for (id, dest) in changes {
			t.moves.get_mut(&id).ok_or_else(error)?.to = dest;
			t.conflicts.remove(&id);
		}
		t.branches.clear();
		self.update_impact();
		Ok(())
	}
	pub(super) fn update_impact(&mut self) {
		let table = &mut self.current;
		if table.view.mode != Mode::Arrange {
			return;
		}
		if table.branches.is_empty() {
			table.branches.extend(table.moves.keys().copied());
			table.branches.sort_unstable_by(|a, b| table.moves[a].to.cmp(&table.moves[b].to));
		}
		let mut groups = std::collections::BTreeMap::new();
		let mut count = 0;
		for (id, item) in &table.moves {
			if !self.excluded.contains(id)
				&& let Some(folder) = item.to.parent().and_then(Path::file_name)
			{
				*groups.entry(folder.to_string_lossy()).or_insert(0usize) += 1;
				count += 1;
			}
		}
		let summary = groups
			.iter()
			.take(5)
			.map(|(name, n)| format!("{name}/ ({n})"))
			.collect::<Vec<_>>()
			.join("  ·  ");
		table.impact = format!(
			"{count} {} → {} {}    {summary}",
			tr("ファイル", "files"),
			groups.len(),
			tr("フォルダー", "folders")
		);
	}
}

impl State {
	pub(super) fn draw_branches(&mut self, c: &mut Canvas<'_>, r: Bounds, at: usize, p: Palette) {
		let x = r.x + 24.;
		let y = r.y + 14.;
		let width = (r.w - 64.) / 2.;
		let amount = (((r.h - 140.) / 42.) as usize).max(1);
		let table = &self.files.current;
		let len = table.branches.len();
		let at = at.min(len.saturating_sub(1));
		let end = (at + amount).min(len);
		text(c, x, y, r.w - 170., 15., p.mint, &table.impact, 0.);
		text(
			c,
			x,
			y + 40.,
			width,
			15.,
			p.ink,
			tr("整理前 · 現在の場所", "Before · Current folder"),
			0.,
		);
		text(
			c,
			x + width,
			y + 40.,
			width,
			15.,
			p.accent,
			tr("整理後 · 移動予定", "After · Proposed moves"),
			0.,
		);
		for (i, n) in table.branches[at..end].iter().enumerate() {
			let item = &table.moves[n];
			let top = y + 76. + i as f32 * 42.;
			let name = item.from.file_name().unwrap_or_default().to_string_lossy();
			let left = draw::fit_path_middle(c, &name, 13., width - 54.);
			let off = self.files.excluded.contains(n);
			text(c, x, top, width - 54., 13., if off { p.dim } else { p.ink }, left, 0.);
			text(c, x + width - 42., top, 34., 13., p.dim, "→", 0.);
			if off {
				text(c, x + width, top, width, 13., p.dim, tr("そのまま", "Unchanged"), 0.);
			} else {
				let dir = item.to.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
				let dest = item.to.file_name().unwrap_or_default().to_string_lossy();
				let title = draw::fit_path_middle(c, &format!("{dir}/"), 12., width - 30.);
				text(c, x + width, top - 8., width - 16., 12., p.blue, title, 0.);
				let file = draw::fit_path_middle(c, &format!("└  {dest}"), 13., width - 30.);
				text(c, x + width + 12., top + 9., width - 28., 13., p.ink, file, 0.);
			}
		}
		text(c, x, r.bottom() - 40., width, 13., p.dim, format!("{}–{end} / {len}", at + 1), 0.);
		if at > 0 {
			self.tool(
				c,
				area(x + width, r.bottom() - 44., 74., 32.),
				Cmd::Tree(at.saturating_sub(amount)),
				"←",
				false,
				p,
			);
		}
		if end < len {
			self.tool(c, area(x + width + 82., r.bottom() - 44., 74., 32.), Cmd::Tree(end), "→", false, p);
		}
	}
}

//! File table, selection card, and settings panels.
use super::*;
fn title(i: usize) -> &'static str {
	if i18n::is_ja() {
		["名前", "占有量", "サイズ", "更新日時", "拡張子", "場所", "前回比"][i]
	} else {
		["Name", "On disk", "Size", "Modified", "Ext.", "Folder", "Change"][i]
	}
}
pub(super) fn cell(d: &Data, n: Id, col: usize) -> String {
	let i = n.0 as usize;
	match col {
		0 => d.name(n).to_string(),
		1 => size(d.t.allocated_bytes[i]),
		2 => size(d.t.logical_bytes[i]),
		3 => chrono::DateTime::from_timestamp(d.t.mtime_unix_secs[i], 0)
			.filter(|_| d.t.mtime_unix_secs[i] > 0)
			.map_or_else(
				|| "—".into(),
				|v| v.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
			),
		4 => {
			if d.dir(n) {
				String::new()
			} else {
				ext(d, n).into()
			}
		}
		5 => {
			let path = d.path(parent(d, n));
			let rel = Path::new(&path).strip_prefix(&d.t.root_path).unwrap_or(Path::new(&path));
			if rel.as_os_str().is_empty() {
				d.name(Id(0)).to_owned()
			} else {
				rel.display().to_string()
			}
		}
		_ => {
			if d.earlier.is_some() {
				draw::signed(d.delta(n))
			} else {
				"—".into()
			}
		}
	}
}
impl State {
	pub(super) fn tool(&mut self, c: &mut Canvas<'_>, r: Bounds, cmd: Cmd, label: &str, active: bool, p: Palette) {
		draw_step_button(self, c, r, Action::Files(cmd), label, active, p);
	}
	fn file_panel(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette, cmd: Cmd) {
		self.hits.clear();
		self.track = None;
		let left = r.x + 18.;
		let y = r.y + 12.;
		draw_button(
			self,
			c,
			area(r.right() - 106., y, 90., 30.),
			Action::Files(Cmd::Close),
			tr("閉じる", "Close"),
			false,
			p,
		);
		match cmd {
			Cmd::Routines => self.draw_routines(c, r, p),
			Cmd::Reasons(at) => self.draw_reasons(c, r, p, at),
			Cmd::ZipPage(at) => self.draw_zip(c, r, p, at),
			Cmd::Bench(_) => self.draw_bench(c, r, p),
			Cmd::Tree(at) => self.draw_branches(c, r, at, p),
			Cmd::History => {
				text(c, left, y, r.w - 180., 16., p.accent, tr("保存した検索", "Saved searches"), 0.);
				let width = (r.w - 64.) / 2.;
				text(
					c,
					left + width + 18.,
					y,
					width - 112.,
					16.,
					p.accent,
					tr("今回の履歴", "Recent searches"),
					0.,
				);
				for side in 0..2 {
					let x = left + side as f32 * (width + 18.);
					let list = if side == 0 {
						self.files.saved.clone()
					} else {
						self.files.history.clone()
					};
					let h = ((r.h - 78.) / 12.).clamp(22., 34.);
					for (i, q) in list.iter().enumerate() {
						let at = y + 42. + h * i as f32;
						let index = if side == 0 { i } else { i + self.files.saved.len() };
						draw_quiet_button(
							self,
							c,
							area(x, at, width - 62., h - 2.),
							Action::Files(Cmd::Recall(index)),
							query_label(q),
							false,
							p,
						);
						if side == 0 {
							draw_quiet_button(
								self,
								c,
								area(x + width - 58., at, 52., h - 2.),
								Action::Files(Cmd::Forget(i)),
								tr("外す", "Drop"),
								false,
								p,
							);
						}
					}
				}
				text(
					c,
					left,
					r.bottom() - 25.,
					r.w - 48.,
					12.,
					p.dim,
					tr(
						"検索後に「保存」で条件を登録。履歴はこの起動中のみ。",
						"Save a search to reuse it. Recent searches last even after restart.",
					),
					0.,
				);
			}
			Cmd::Columns => {
				text(
					c,
					left,
					y,
					r.w - 170.,
					15.,
					p.accent,
					tr(
						"表示列と幅　　Shift＋見出しで並べ替え条件を追加",
						"Columns & widths     Shift-click a header to add a sort key",
					),
					0.,
				);
				for i in 0..7 {
					let at = y + 46. + i as f32 * 38.;
					let checked = if self.files.visible[i] { "●" } else { "○" };
					let label = format!("{checked}   {}", title(i));
					self.tool(c, area(left, at, 190., 32.), Cmd::Visible(i), &label, self.files.visible[i], p);
					for (x, delta, label) in [(210., -1, "−"), (316., 1, "+")] {
						self.tool(c, area(left + x, at, 42., 32.), Cmd::Width(i, delta), label, false, p);
					}
					text(
						c,
						left + 252.,
						at + 6.,
						64.,
						13.,
						p.ink,
						format!("{:.0}", self.files.widths[i]),
						0.5,
					);
					c.rect(
						area(left + 380., at + 11., self.files.widths[i], 8.),
						4.,
						if self.files.visible[i] { p.blue } else { p.edge },
						0.,
					);
				}
			}
			Cmd::Policies if self.files.current.view.reference.is_some() => {
				text(
					c,
					left,
					y + 18.,
					r.w - 190.,
					16.,
					p.ink,
					tr("比較先はそのまま残します", "The reference folder remains untouched"),
					0.,
				);
				self.tool(
					c,
					area(left, y + 96., 330., 38.),
					Cmd::Keep(0),
					tr("こちらの一致分をすべて選択", "Select all matches on this side"),
					false,
					p,
				);
			}
			Cmd::Policies => {
				text(
					c,
					left,
					y + 8.,
					r.w - 190.,
					18.,
					p.ink,
					tr("各組に残すファイルを選択", "Keep one file in each group"),
					0.,
				);
				text(
					c,
					left,
					y + 50.,
					r.w - 100.,
					14.,
					p.dim,
					tr(
						"残りを選択します。移動・削除はしません。",
						"Select the other copies for review. Nothing is moved or deleted.",
					),
					0.,
				);
				for (i, label) in [
					tr("新しい方", "Newest"),
					tr("古い方", "Oldest"),
					tr("コピーらしくない名前", "Prefer original-looking names"),
					tr("選択したファイルのある場所", "Prefer selected file’s folder"),
				]
				.iter()
				.enumerate()
				{
					if i != 3 || self.selected.is_some() {
						self.tool(
							c,
							area(left, y + 94. + i as f32 * 48., 340., 38.),
							Cmd::Keep(i as u8),
							label,
							false,
							p,
						);
					}
				}
			}
			Cmd::Preview => self.draw_recipes(c, r, p),
			Cmd::Compare => {
				let root = self.files.root();
				let heading = tr("中身の同じファイルを探す", "Find identical files");
				let hint = tr(
					"同サイズのファイルを配下まで読み、SHA-256 で照合します。",
					"Read same-size files recursively and compare SHA-256 digests.",
				);
				let detail = tr(
					"別の場所と比較すると、その場所を残し、ここで一致した物だけを表示します。",
					"Compare another folder to keep it intact and list matching files here.",
				);
				self.tool(
					c,
					area(left + 570., y + 224., 200., 40.),
					Cmd::Zip,
					tr("ZIP と照合", "Compare ZIP"),
					false,
					p,
				);
				let go = tr("この中で照合する", "Compare within folder");
				self.tool(
					c,
					area(left + 250., y + 224., 300., 40.),
					Cmd::Reference,
					tr("別フォルダー・ドライブと比較", "Compare another folder or drive"),
					false,
					p,
				);
				let x = left + 24.;
				let width = r.w - 100.;
				text(c, x, y + 39., width, 21., p.ink, heading, 0.);
				text(c, x, y + 84., width, 14., p.accent, self.data.as_ref().unwrap().path(root), 0.);
				text(c, x, y + 136., width, 14., p.ink, hint, 0.);
				text(c, x, y + 168., width, 13., p.dim, detail, 0.);
				draw_button(
					self,
					c,
					area(x, y + 224., 208., 40.),
					Action::Files(Cmd::Open(root, Mode::Duplicates)),
					go,
					true,
					p,
				);
			}
			_ => {}
		}
	}

	pub(in crate::observatory::survey) fn draw_files(&mut self, c: &mut Canvas<'_>, w: f32, footer: f32, d: &Data, p: Palette) {
		let bottom = if self.basket_exact.is_empty() { footer + 62. } else { footer - 6. };
		let r = area(12., 55., w - 24., bottom - 60.);
		c.rect(r, 10., p.panel, 0.);
		if let Some(cmd) = self.files.panel {
			self.file_panel(c, r, p, cmd);
			return;
		}
		let root = self.files.root();
		let mode = self.files.current.view.mode;
		let preview = self.files.preview();
		let duplicates = mode == Mode::Duplicates;
		let environments = mode == Mode::Environments;
		let mut x = 22.;
		for (cmd, label) in [(Cmd::Prev, "←"), (Cmd::Next, "→"), (Cmd::Up, "↑")] {
			draw_quiet_button(self, c, area(x, 62., 36., 28.), Action::Files(cmd), label, false, p);
			x += 39.;
		}
		if matches!(mode, Mode::Folder | Mode::All) {
			let pinned = self
				.files
				.tabs
				.iter()
				.any(|v| v.mode == mode && v.root == root && v.query == self.files.current.view.query);
			if pinned || self.files.tabs.len() < 3 {
				self.tool(c, area(x, 62., 52., 28.), Cmd::Pin, if pinned { "−" } else { "+ Tab" }, pinned, p);
			}
			x += 55.;
			for i in 0..self.files.tabs.len() {
				let tab = &self.files.tabs[i];
				let label = if tab.query.is_empty() { d.name(tab.root) } else { &tab.query }.to_owned();
				let active = tab.mode == mode && tab.root == root && tab.query == self.files.current.view.query;
				self.tool(c, area(x, 62., 80., 28.), Cmd::Tab(i), &label, active, p);
				x += 83.;
			}
		}
		let mut crumbs = vec![];
		let mut id = root;
		while id.is_some() {
			crumbs.push(id);
			id = parent(d, id);
		}
		for n in crumbs
			.iter()
			.rev()
			.filter(|&&n| n == Id(0) || crumbs.iter().take(3).any(|&x| x == n))
		{
			let name = if *n == Id(0) {
				Path::new(&d.t.root_path)
					.file_name()
					.map_or(d.t.root_path.as_str(), |s| s.to_str().unwrap_or("…"))
			} else {
				d.name(*n)
			};
			let width = ((w - 620. - self.files.tabs.len() as f32 * 83.) / 4.)
				.clamp(45., 165.)
				.min(w - 530. - x);
			if width < 38. {
				break;
			}
			draw_quiet_button(
				self,
				c,
				area(x, 62., width, 28.),
				Action::Files(Cmd::Open(*n, Mode::Folder)),
				name,
				*n == root,
				p,
			);
			x += width;
			text(c, x, 66., 14., 13., p.dim, "›", 0.5);
			x += 14.;
		}
		draw_button(
			self,
			c,
			area(w - 396., 62., 140., 28.),
			Action::Find,
			tr("検索   Ctrl+F", "Search   Ctrl+F"),
			false,
			p,
		);
		self.tool(
			c,
			area(w - 524., 62., 122., 28.),
			Cmd::Bench(bench::Op::Open),
			tr("整理作業台", "Workbench"),
			false,
			p,
		);
		self.tool(c, area(w - 250., 62., 98., 28.), Cmd::History, tr("検索履歴", "Saved"), false, p);
		self.tool(
			c,
			area(w - 146., 62., 124., 28.),
			Cmd::Refresh,
			tr("再走査   F5", "Rescan   F5"),
			false,
			p,
		);
		x = 22.;
		for (cmd, label, width, active) in [
			(Cmd::Open(root, Mode::Folder), tr("直下", "Folder"), 96., mode == Mode::Folder),
			(Cmd::Open(root, Mode::All), tr("全ファイル", "All files"), 126., mode == Mode::All),
			(
				Cmd::Open(root, Mode::Media(media::Lens::All)),
				tr("写真・動画", "Gallery"),
				110.,
				matches!(mode, Mode::Media(_)),
			),
			(Cmd::Compare, tr("重複を探す", "Duplicates"), 118., duplicates),
			(Cmd::Preview, tr("仕分け", "Organize"), 108., mode == Mode::Arrange),
			(
				Cmd::Open(
					root,
					if matches!(mode, Mode::Period(_)) {
						mode
					} else {
						Mode::Period(Basis::Created)
					},
				),
				tr("時期でまとめる", "By date"),
				136.,
				matches!(mode, Mode::Period(_)),
			),
			(Cmd::Undo, tr("元へ戻す", "Undo moves"), 120., mode == Mode::Undo),
			(Cmd::Columns, tr("表示列", "Columns"), 94., false),
		] {
			if matches!(cmd, Cmd::Open(_, Mode::Period(_))) && !matches!(mode, Mode::Folder | Mode::Period(_)) {
				continue;
			}
			if environments && matches!(cmd, Cmd::Open(_, Mode::Media(_))) {
				continue;
			}
			if environments && matches!(cmd, Cmd::Preview | Cmd::Undo | Cmd::Compare) {
				continue;
			}
			if cmd == Cmd::Columns && environments {
				continue;
			}
			if cmd == Cmd::Undo && !self.files.current.has_history {
				continue;
			}
			let width = if mode == Mode::Arrange && w < 1180. && self.files.current.has_history {
				width - 10.
			} else {
				width
			};
			self.tool(c, area(x, 98., width, 30.), cmd, label, active, p);
			x += width + 6.;
		}
		if matches!(mode, Mode::Folder | Mode::Environments) && x + 114. < w - 142. {
			self.tool(
				c,
				area(x, 98., 108., 30.),
				Cmd::Open(root, Mode::Environments),
				tr("環境別", "By app"),
				environments,
				p,
			);
			x += 114.;
		}
		if environments {
			self.tool(
				c,
				area(x, 98., 182., 30.),
				Cmd::Idle,
				tr("半年以上未更新", "Idle for 180 days"),
				self.files.current.view.idle,
				p,
			);
			self.tool(
				c,
				area(x + 188., 98., 154., 30.),
				Cmd::Shared,
				tr("共有ストア", "Shared stores"),
				self.files.current.view.shared,
				p,
			);
			self.tool(
				c,
				area(x + 348., 98., 154., 30.),
				Cmd::Projects,
				tr("場所でまとめる", "Group by location"),
				self.files.current.view.by_owner,
				p,
			);
		}
		if duplicates {
			self.tool(c, area(x, 98., 140., 30.), Cmd::Policies, tr("残す条件", "Choose copies"), false, p);
			x += 146.;
		}
		let mut count_fits = true;
		if mode == Mode::Arrange && !self.rows.is_empty() {
			let slot = ((w - 22. - x) / 2.).min(154.);
			count_fits = x + slot * 2. <= w - 166.;
			self.tool(
				c,
				area(x + slot, 98., slot - 6., 30.),
				Cmd::Bench(bench::Op::Add),
				tr("作業台に追加", "Add to bench"),
				false,
				p,
			);
			self.tool(
				c,
				area(x, 98., slot - 6., 30.),
				Cmd::NumberRows,
				tr("更新日＋連番", "Date + number"),
				false,
				p,
			);
		}
		if mode == Mode::All {
			self.tool(c, area(x, 98., 80., 30.), Cmd::Plot, tr("図", "Plot"), self.atlas.results, p);
			x += 86.;
		}
		if !self.files.current.view.query.is_empty() && !preview {
			self.tool(c, area(x, 98., 82., 30.), Cmd::SaveQuery, tr("保存", "Save"), false, p);
			x += 90.;
			text(
				c,
				x,
				102.,
				w - x - 152.,
				13.,
				p.accent,
				query_label(&self.files.current.view.query),
				0.,
			);
		}
		if count_fits {
			text(
				c,
				w - 166.,
				102.,
				136.,
				13.,
				p.ink,
				format!("{} {}", disc::grouped(self.rows.len()), tr("件", "items")),
				1.,
			);
		}
		let top = self.files.table_top();
		self.draw_photos(c, w, d, p);
		self.draw_advice(c, w, p);
		let dy = if self.files.current.advice.visible() || matches!(mode, Mode::Period(_)) {
			52.
		} else {
			0.
		};
		let card = area(12., bottom - 88., w - 24., 84.);
		let side = if mode == Mode::All && self.atlas.results {
			let width = (if self.atlas.width > 0. { self.atlas.width } else { w * 0.29 }).clamp(230., (w - 744.).max(230.));
			self.map_buttons(c, area(20., 133., width, 28.), p);
			self.paint_map(c, area(20., top, width, card.y - top - 5.), d, root, true, p);
			self.hits.push((area(width + 21., 134., 9., card.y - 138.), Action::ResizeMap));
			c.rect(area(width + 24., f32::midpoint(card.y, 134.) - 25., 3., 50.), 1., p.edge, 0.);
			width + 12.
		} else {
			0.
		};
		let left = 26. + side;
		let usable = w - 66. - side;
		if let Mode::Media(lens) = mode {
			self.draw_board(c, w, card.y, d, lens, p);
		} else {
			self.page = (((card.y - top - 4.) / ROW) as usize).max(1);
			if std::mem::take(&mut self.reveal) {
				self.reveal_selected();
			}
			self.clamp();

			let sum: f32 = (0..7).filter(|&i| self.files.visible[i]).map(|i| self.files.widths[i]).sum();
			let mut columns = Vec::new();
			let mut at = left;
			for col in 0..7 {
				if !self.files.visible[col] {
					continue;
				}
				let width = self.files.widths[col] * usable / sum;
				columns.push((col, at, width));
				if !preview && !duplicates && !environments {
					let key = self
						.files
						.current
						.view
						.sort
						.iter()
						.enumerate()
						.find(|(_, s)| s.0 == col)
						.map_or(String::new(), |(rank, s)| format!(" {}{}", if s.1 { "↓" } else { "↑" }, rank + 1));
					let head = area(at, 133. + dy, width - 3., 28.);
					self.hits.push((head, Action::Files(Cmd::Order(col, false))));
					text(
						c,
						at + 3.,
						137. + dy,
						width - 8.,
						12.,
						if key.is_empty() { p.dim } else { p.accent },
						format!("{}{key}", title(col)),
						if matches!(col, 1 | 2 | 6) { 1. } else { 0. },
					);
				}
				at += width;
			}
			if environments {
				for (offset, width, label, alignment) in [
					(0., 164., tr("環境", "Environment"), 0.),
					(166., 104., tr("占有量", "On disk"), 1.),
					(292., 164., tr("取り扱い", "Handling"), 0.),
					(460., 158., tr("最新の更新", "Last change"), 0.),
					(625., usable - 627., tr("場所", "Location"), 0.),
				] {
					text(c, left + offset, 137., width, 13., p.accent, label, alignment);
				}
			} else if let Mode::Period(basis) = mode {
				self.draw_period(c, w, p, basis);
			} else if preview || duplicates {
				let hint = if let Some(summary) = &self.files.current.overlap {
					summary.as_str()
				} else if duplicates && !self.files.current.same_folders.is_empty() {
					tr(
						"＝ はサブフォルダーを含む名前と内容が一致するフォルダーです。バックアップは残してください。",
						"= means names and contents match recursively. Preserve intentional backups.",
					)
				} else if duplicates {
					tr(
						"同じ番号は内容一致　　残す物を確認してからバスケットへ",
						"Matching contents share a number. Choose what to keep before staging.",
					)
				} else if mode == Mode::Arrange {
					tr(
						"クリックで選択を切替 · 別の行へドラッグして同じフォルダーへ",
						"Click to toggle · Drag onto another row to use its destination folder",
					)
				} else {
					tr("移動する行を選択　　元の場所 → 移動先", "Choose rows to move     From → To")
				};
				text(c, left, 137., usable - 190., 13., p.accent, hint, 0.);
				if self.files.current.reasons.is_empty() {
					text(
						c,
						w - 230.,
						137.,
						190.,
						12.,
						p.dim,
						format!(
							"{} {} · {} {}",
							tr("対象外", "Skipped"),
							self.files.current.skipped,
							tr("リンク", "Links"),
							self.files.current.linked
						),
						1.,
					);
				} else {
					self.tool(
						c,
						area(w - 217., 132., 185., 28.),
						Cmd::Reasons(0),
						&format!("{} ({})", tr("対象外の理由", "Why skipped"), self.files.current.reasons.len()),
						false,
						p,
					);
				}
			}
			c.rect(area(left, 163. + dy, usable, 1.), 0., p.edge, 0.);
			for i in 0..self.page {
				let Some(&n) = self.rows.get(self.offset + i) else {
					break;
				};
				let y = top + i as f32 * ROW;
				let row = area(left - 4., y, usable + 6., ROW - 1.);
				let act = if preview { Action::Files(Cmd::Exclude(n)) } else { Action::Row(n) };
				self.hits.push((row, act));
				let active = !preview && (self.selected == Some(n) || self.selection.many.contains(&n));
				if mode == Mode::Arrange
					&& self.hover == Some(act)
					&& matches!(self.press,Some(Action::Files(Cmd::Exclude(other))) if other!=n)
				{
					c.rect(row, 5., p.mint, 1.5);
				} else if active || self.hover == Some(act) {
					c.rect(row, 5., if active { p.sel } else { p.raised }, 0.);
				}
				if self.is_node_staged(n) {
					c.rect(area(left - 4., y + 4., 3., ROW - 9.), 1., p.mint, 0.);
				}
				if let Some(entry) = self.files.current.environments.get(&n) {
					let ignored = self.files.excluded_path(&d.path(n));
					text(c, left, y + 4., 164., 13., p.ink, entry.label, 0.);
					text(
						c,
						left + 166.,
						y + 4.,
						104.,
						13.,
						p.mint,
						size(d.t.allocated_bytes[n.0 as usize]),
						1.,
					);
					text(
						c,
						left + 292.,
						y + 4.,
						164.,
						13.,
						p.accent,
						if ignored { tr("除外中", "Excluded") } else { entry.cost.label() },
						0.,
					);
					let location = draw::fit_path_middle(c, &d.path(n), 13., usable - 630.);
					text(
						c,
						left + 460.,
						y + 4.,
						158.,
						13.,
						p.dim,
						periods::modified(entry.latest).map_or_else(|| "—".to_owned(), |v| v.to_string()),
						0.,
					);
					text(c, left + 625., y + 4., usable - 627., 13., p.ink, location, 0.);
				} else if let Some(item) = self.files.current.moves.get(&n) {
					let off = self.files.excluded.contains(&n);
					text(
						c,
						left,
						y + 4.,
						32.,
						15.,
						if off { p.dim } else { p.mint },
						if off { "○" } else { "●" },
						0.,
					);
					text(
						c,
						left + 34.,
						y + 4.,
						if matches!(mode, Mode::Period(_))
							|| self.files.current.conflicts.contains_key(&n)
							|| self.files.current.changes.contains_key(&n)
						{
							usable * 0.38 - 164.
						} else {
							usable * 0.38
						},
						13.,
						if off { p.dim } else { p.ink },
						item.from.file_name().unwrap_or_default().to_string_lossy(),
						0.,
					);
					if let Some((date, basis)) = self.files.current.periods.dates.get(&n) {
						text(
							c,
							left + usable * 0.43 - 162.,
							y + 4.,
							158.,
							12.,
							p.dim,
							format!("{}  {date}", basis.label()),
							0.,
						);
					}
					if let Some(label) = self.files.current.changes.get(&n) {
						text(c, left + usable * 0.43 - 162., y + 4., 158., 12., p.accent, *label, 0.);
					}
					if let Some(matched) = self.files.current.conflicts.get(&n) {
						let label = match matched {
							Some(true) => tr("同名・内容一致", "Same contents"),
							Some(false) => tr("同名・内容違い", "Different contents"),
							None => tr("同名・未確認", "Not compared"),
						};
						text(c, left + usable * 0.43 - 162., y + 4., 158., 12., p.accent, label, 0.);
					}
					let dest = draw::fit_path_middle(c, &item.to.display().to_string(), 13., usable * 0.54);
					text(
						c,
						left + usable * 0.43,
						y + 4.,
						usable * 0.56,
						13.,
						if off { p.dim } else { p.blue },
						dest,
						0.,
					);
				} else if let Some(group) = self.files.current.copies.get(&n) {
					text(
						c,
						left,
						y + 4.,
						70.,
						13.,
						if group % 2 == 0 { p.blue } else { p.mint },
						if self.files.current.same_folders.contains(&parent(d, n)) {
							format!("#{group} =")
						} else {
							format!("#{group}")
						},
						0.,
					);
					text(c, left + 74., y + 4., 110., 13., p.ink, size(d.t.logical_bytes[n.0 as usize]), 1.);
					let mut label = d.path(n);
					let mut folder = parent(d, n);
					let mut outer = None;
					while folder.is_some() && self.files.current.same_folders.contains(&folder) {
						outer = Some(folder);
						folder = parent(d, folder);
					}
					if let Some(base) = outer {
						label = format!("{}  ·  {label}", d.name(base));
					}
					if let Some((file, _, _)) = &self.files.current.checked[*group - 1].external {
						label = format!("{label}  ↔  {}", file.display());
					}
					let path = draw::fit_path_middle(c, &label, 13., usable - 218.);
					text(c, left + 205., y + 4., usable - 208., 13., p.ink, path, 0.);
				} else {
					for &(col, x, width) in &columns {
						let mut pos = x + 3.;
						if col == 0 && d.dir(n) {
							folder(c, pos, y + 6., p.blue);
							pos += 24.;
						}
						let ink = if col == 0 {
							p.ink
						} else if col == 1 {
							p.mint
						} else {
							p.dim
						};
						text(
							c,
							pos,
							y + 4.,
							(x + width - pos - 6.).max(0.),
							13.,
							ink,
							cell(d, n, col),
							if matches!(col, 1 | 2 | 6) { 1. } else { 0. },
						);
					}
				}
			}
			if self.rows.len() > self.page {
				let track = area(w - 28., top, 8., self.page as f32 * ROW);
				let thumb = (track.h * self.page as f32 / self.rows.len() as f32).clamp(22., track.h);
				let y = top + (track.h - thumb) * self.offset as f32 / (self.rows.len() - self.page) as f32;
				c.rect(track, 4., p.bg, 0.);
				c.rect(area(track.x, y, 8., thumb), 4., p.blue, 0.);
				self.track = Some((track, thumb));
				self.hits.push((track, Action::Track));
			}
		}
		let left = 26.;
		let usable = w - 66.;
		c.rect(card, 8., p.raised, 0.);
		if environments {
			self.environment_card(c, card, d, p);
		} else if preview {
			let count = self.rows.len() - self.files.excluded.len();
			let hint = if self.rows.is_empty() && matches!(mode, Mode::Period(_)) {
				tr(
					"同時期に移せるファイルが2件未満です。日付の基準を変えるか F5 で再走査してください。",
					"No eligible group of two. Try the other date or rescan with F5.",
				)
			} else if self.rows.is_empty() {
				tr(
					"移動候補がありません。記録を開いた場合は F5 で再走査できます。",
					"No moves available. If viewing a record, press F5 to rescan.",
				)
			} else if matches!(mode, Mode::Period(_)) {
				tr(
					"表示中の期間だけ移動します。上書きなし・再起動後も元へ戻せます。",
					"Only this period moves. No overwrites. Undo even after restart.",
				)
			} else if mode == Mode::Undo {
				tr(
					"変更した物や、元の名前が埋まっている物は残します",
					"Changed items and occupied names are skipped",
				)
			} else {
				tr(
					"同名ファイルは上書きしません。移動は再起動後も取り消せます。",
					"No overwrites. Undo is available even after restart.",
				)
			};
			text(c, left, card.y + 15., w - 604., 14., p.ink, hint, 0.);
			let detail = if mode == Mode::Arrange && count > 0 {
				self.files.current.impact.clone()
			} else {
				d.path(root)
			};
			text(c, left, card.y + 45., w - 604., 12., p.dim, detail, 0.);
			if mode == Mode::Arrange && !self.rows.is_empty() {
				self.tool(
					c,
					area(w - 562., card.y + 20., 134., 42.),
					Cmd::SaveDraft,
					tr("下書き保存", "Save draft"),
					false,
					p,
				);
			}
			if count > 0 && mode == Mode::Arrange {
				self.tool(
					c,
					area(w - 418., card.y + 20., 172., 42.),
					Cmd::Tree(0),
					tr("整理前と整理後", "Before / after"),
					false,
					p,
				);
			}
			if count > 0 {
				draw_button(
					self,
					c,
					area(w - 235., card.y + 20., 206., 42.),
					Action::Files(Cmd::Apply),
					&format!(
						"{} ({count})",
						if mode == Mode::Undo {
							tr("元へ戻す", "Undo")
						} else {
							tr("移動する", "Move")
						}
					),
					true,
					p,
				);
			}
		} else if let Some(n) = self.selected.filter(|_| self.selection.many.is_empty()) {
			let label = draw::fit_path_middle(c, &d.path(n), 13., w - 568.);
			text(c, left, card.y + 14., w - 560., 13., p.ink, label, 0.);
			text(
				c,
				left,
				card.y + 45.,
				w - 560.,
				12.,
				p.dim,
				if d.dir(n) {
					tr(
						"ダブルクリックで開く　·　F5 でこの中を再走査",
						"Double-click to open · F5 rescans this folder",
					)
				} else {
					tr(
						"Ctrl / Shift で複数選択　·　Space でバスケットへ",
						"Ctrl / Shift to select · Space for Basket",
					)
				},
				0.,
			);
			draw_button(
				self,
				c,
				area(w - 518., card.y + 21., 124., 36.),
				Action::RevealNodeOs(n),
				tr("場所を開く", "Show in folder"),
				false,
				p,
			);
			let caps = self.capabilities(d, n);
			if caps.can_stage_archive {
				self.tool(
					c,
					area(w - 386., card.y + 21., 150., 36.),
					Cmd::Move,
					tr("別ドライブへ", "Move to drive"),
					false,
					p,
				);
			}
			if caps.can_stage_delete || caps.is_staged {
				draw_button(
					self,
					c,
					area(w - 228., card.y + 21., 198., 36.),
					Action::ToggleCheck(n),
					if caps.is_staged {
						tr("バスケットから外す", "Unstage")
					} else {
						tr("バスケットへ", "Add to Basket")
					},
					true,
					p,
				);
			}
		} else if self.rows.is_empty() {
			text(
				c,
				left,
				card.y + 24.,
				card.w - 50.,
				14.,
				p.ink,
				if duplicates && self.files.current.skipped > 0 {
					tr(
						"照合できた範囲に一致はありません。対象外の件数を確認し、必要なら F5 で再走査してください。",
						"No matches among checked files. Check skipped items or rescan with F5.",
					)
				} else if duplicates {
					tr("内容が一致するファイルはありません", "No matching files found")
				} else {
					tr("この範囲に該当する項目はありません", "No items in this view")
				},
				0.,
			);
		} else if self.selection.many.is_empty() {
			let hint = if duplicates {
				tr(
					"同じ番号の行を選ぶと、場所や操作を確認できます。",
					"Select a match to check its location and actions.",
				)
			} else {
				tr(
					"この場所から探す　·　サブフォルダーも含みます",
					"Find files here, including subfolders",
				)
			};
			text(c, left, card.y + 8., usable, 13., p.dim, hint, 0.);
			if !duplicates {
				self.tool(
					c,
					area(left, card.y + 36., 168., 34.),
					Cmd::Recent,
					tr("最近更新した順", "Recently modified"),
					false,
					p,
				);
				let step = ((usable - 182.) / 5.).min(158.);
				for (i, &(ja, en, _)) in KINDS.iter().enumerate() {
					draw_quiet_button(
						self,
						c,
						area(left + 182. + step * i as f32, card.y + 36., step - 6., 34.),
						Action::Files(Cmd::Kind(i)),
						tr(ja, en),
						false,
						p,
					);
				}
			}
		} else {
			self.draw_list_card(c, card, d, p);
		}
	}
}

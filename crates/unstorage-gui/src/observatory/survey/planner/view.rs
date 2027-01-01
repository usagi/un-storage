use super::*;
impl State {
	pub(in crate::observatory::survey) fn draw_space_plan(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some(o) = self.planner.options.take() else { return };
		let width = (w - 40.).min(920.);
		let height = (h - 44.).min(592.);
		let frame = area((w - width) * 0.5, (h - height) * 0.5, width, height);
		overlays::push_backdrop_close_hits(self, w, h, frame, Action::CloseOverlay);
		c.rect(frame, 16., p.panel, 0.);
		c.rect(frame, 16., p.edge, 1.);
		let x = frame.x + 20.;
		let y = frame.y + 14.;
		let tw = width - 40.;
		let selected = self.planner.selected;
		let plan = &o.plans[selected];
		let heading = format!(
			"{} {}    ·    {} {}    ·    {} {}",
			tr("目標", "Goal"),
			size(o.goal),
			tr("現在", "Now"),
			size(o.free),
			tr("除外中", "Excluded"),
			o.excluded
		);
		text(c, x, y, tw, 16., p.ink, heading, 0.);
		let col = (tw - 16.) / 3.;
		for (i, label) in [
			tr("再取得を避ける", "Local rebuild"),
			tr("キャッシュも含む", "Include downloads"),
			tr("退避のみ", "Archive only"),
		]
		.iter()
		.enumerate()
		{
			let left = x + i as f32 * (col + 8.);
			draw_button(
				self,
				c,
				area(left, y + 32., col, 36.),
				Action::Space(Command::Select(i)),
				label,
				i == selected,
				p,
			);
			let gain = o.plans[i].gain;
			let when = if i == 2 || o.direct {
				tr("直後", "Now")
			} else {
				tr("解放後", "After release")
			};
			text(
				c,
				left,
				y + 71.,
				col,
				12.,
				if i == selected { p.mint } else { p.dim },
				format!("{when} +{}  ·  {}", size(gain), o.plans[i].items.len()),
				0.5,
			);
		}
		let (gain, later) = o.gains(selected);
		let now = o.free.saturating_add(gain);
		let after = now.saturating_add(later);
		let need = o.goal.saturating_sub(o.free);
		let line = format!(
			"{} {}    ·    {} +{}    →    {} +{}",
			tr("目標まで", "Needed"),
			size(need),
			tr("予定込みの直後", "Immediate gain"),
			size(gain),
			tr("解放後の合計", "Total after release"),
			size(gain.saturating_add(later))
		);
		text(c, x, y + 99., tw, 13., p.ink, line, 0.);
		c.rect(area(x, y + 124., tw, 9.), 4., p.bg, 0.);
		for (amount, col) in [(gain.saturating_add(later), p.accent), (gain, p.mint)] {
			let length = if need == 0 {
				tw
			} else {
				tw * amount.min(need) as f32 / need as f32
			};
			if length > 1. {
				c.rect(area(x, y + 124., length, 9.), 4., col, 0.);
			}
		}
		let info = match selected {
			0 => tr(
				"個人ファイルを除外。次のビルドや起動に時間がかかる場合があります。",
				"Excludes personal files. The next build or launch may take longer.",
			),
			1 => tr(
				"個人ファイルを除外。再ビルドや再ダウンロードが必要な場合があります。",
				"Excludes personal files. Rebuilds or new downloads may be needed.",
			),
			_ => tr(
				"標準フォルダー直下で90日以上未更新のメディア・書類・アーカイブ（1 MiB以上）。",
				"Media, PDFs and archives ≥1 MiB directly in common folders, unchanged for 90 days.",
			),
		};
		text(c, x, y + 143., tw, 12., p.dim, info, 0.);
		if selected == 2 {
			let label = if let (Some(dst), Some(_)) = (&o.dest, o.room) {
				archive_label(&dst.display().to_string(), o.room, o.reserved.saturating_add(plan.demand))
			} else {
				tr(
					"空きを確認できる別ドライブを指定してください",
					"Choose another drive with available space",
				)
				.to_string()
			};
			let line = fit_path_middle(c, &label, 12., tw - 150.);
			text(c, x, y + 173., tw - 150., 12., p.blue, line, 0.);
			draw_button(
				self,
				c,
				area(x + tw - 142., y + 165., 142., 30.),
				Action::Space(Command::Destination),
				tr("退避先を設定", "Set destination"),
				false,
				p,
			);
		} else {
			let note = if o.direct {
				tr(
					"現在の設定は直接削除です。追加だけでは削除されません。",
					"Direct deletion selected. Adding items does not delete them.",
				)
			} else {
				tr(
					"預かり中の空きは増えません。解放時に増えます。",
					"Held items only free space when released.",
				)
			};
			text(c, x, y + 172., tw, 12., if o.direct { p.rose } else { p.accent }, note, 0.);
		}
		let bottom = frame.bottom() - 60.;
		let top = y + 204.;
		let page = ((bottom - top - 60.) / 32.).floor().max(1.) as usize;
		self.planner.page = page;
		let start = self.planner.first.min(plan.items.len().saturating_sub(page));
		let end = (start + page).min(plan.items.len());
		if plan.items.is_empty() {
			text(
				c,
				x,
				top,
				tw,
				13.,
				p.dim,
				if o.free >= o.goal {
					tr("すでに目標に達しています", "Goal already reached")
				} else {
					tr(
						"この条件で追加できる候補はありません",
						"No additional candidates meet these conditions",
					)
				},
				0.,
			);
		}
		for (row, item) in plan.items[start..end].iter().enumerate() {
			let ry = top + 32. * row as f32;
			let path = fit_path_middle(c, &o.data.path(item.id), 12., tw - 324.);
			text(c, x, ry + 5., tw - 324., 12., p.ink, path, 0.);
			text(c, x + tw - 315., ry + 5., 128., 12., p.dim, item.impact.label(), 0.);
			text(c, x + tw - 184., ry + 5., 96., 12., p.mint, size(item.bytes), 1.);
			draw_button(
				self,
				c,
				area(x + tw - 78., ry, 78., 27.),
				Action::Space(Command::Omit(item.id)),
				tr("外す", "Omit"),
				false,
				p,
			);
		}
		if let Some(&(id, bytes)) = o.returned.get(self.planner.returned_index) {
			let label = format!(
				"{} ({}/{})   {}   {}",
				tr("再増加 · 保存先の設定を確認", "Grew again · check storage settings"),
				self.planner.returned_index + 1,
				o.returned.len(),
				size(bytes),
				o.data.path(id)
			);
			let width = if o.returned.len() > 1 {
				draw_button(
					self,
					c,
					area(x + tw - 80., bottom - 58., 80., 24.),
					Action::Space(Command::NextReturn),
					tr("次へ", "Next"),
					false,
					p,
				);
				tw - 86.
			} else {
				tw
			};
			let line = fit_path_middle(c, &label, 12., width);
			text(c, x, bottom - 53., width, 12., p.accent, line, 0.);
		}
		let shortage = o.goal.saturating_sub(now);
		let line = if shortage == 0 {
			tr("実行直後に目標達成の見込み", "Expected to reach the goal immediately").into()
		} else {
			format!(
				"{} {}    ·    {} {}",
				tr("直後の不足", "Short now"),
				size(shortage),
				tr("解放後の不足", "Short after release"),
				size(o.goal.saturating_sub(after))
			)
		};
		text(
			c,
			x,
			bottom - 29.,
			tw - 125.,
			13.,
			if shortage == 0 { p.mint } else { p.rose },
			line,
			0.,
		);
		if end > 0 {
			text(
				c,
				x + tw - 124.,
				bottom - 29.,
				124.,
				12.,
				p.dim,
				format!("{}–{end} / {}", start + 1, plan.items.len()),
				1.,
			);
		}
		draw_button(
			self,
			c,
			area(x, bottom, 130., 36.),
			Action::CloseOverlay,
			tr("閉じる", "Close"),
			false,
			p,
		);
		if !plan.items.is_empty() {
			draw_button(
				self,
				c,
				area(x + tw - 235., bottom, 235., 36.),
				Action::Space(Command::Apply),
				tr("この案をバスケットへ", "Add plan to Basket"),
				true,
				p,
			);
		}
		self.planner.options = Some(o);
	}
}

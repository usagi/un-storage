use super::*;
use draw::{Palette, fit_path_middle, text};
use library::tr;
use unstorage_core::protection::{Protection, Rule};

#[derive(Default)]
pub(super) struct Desk {
	pub pins: Vec<Id>,
	pub offset: usize,
	rows: Vec<(String, Action)>,
	rules: Protection,
}

fn baseline(records: &[Record], now: i64, days: i64) -> Option<usize> {
	let age = days * 86_400;
	records
		.iter()
		.enumerate()
		.filter(|(_, r)| now.saturating_sub(r.scanned_at).abs_diff(age) <= age as u64 / 3)
		.min_by_key(|(_, r)| now.saturating_sub(r.scanned_at).abs_diff(age))
		.map(|(i, _)| i)
}

impl State {
	fn chosen(&self) -> Option<Id> {
		if self.active_tab == WorkspaceTab::Disk {
			self.disc.picked()
		} else {
			self.selected
		}
	}
	pub(super) fn open_commands(&mut self) {
		self.editing = Some(Action::Commands);
		self.set_input_text("");
		self.desk.offset = 0;
		self.desk.rules = Protection::load();
		let mut rows = Vec::new();
		if let Some(d) = &self.data {
			if let Some(n) = self.chosen() {
				let path = d.path(n);
				let title = if self.desk.pins.contains(&n) {
					tr("固定を外す", "Unpin")
				} else {
					tr("比較に固定", "Pin for comparison")
				};
				rows.push((format!("{title}   {path}"), Action::Pin(n)));
				if let Some((p, r)) = self.desk.rules.inherited(Path::new(&path)) {
					rows.push((
						format!("{} · {} · {}", tr("適用中", "Effective rule"), rule(*r), p.display()),
						Action::Rules,
					));
				}
				if let Some(owner) = d.t.owner_of(n) {
					rows.push((
						format!("{} · {}", tr("推定管理元", "Likely owner"), owner.label(i18n::is_ja())),
						Action::JumpToNode(n),
					));
				}
			}
			if self.active_tab == WorkspaceTab::Disk || self.active_tab == WorkspaceTab::Explorer && self.listing == Listing::Folders {
				rows.push((
					tr("選択した場所だけ再走査 · F5", "Rescan selected location · F5").into(),
					Action::RefreshSelection,
				));
			}
			#[cfg(windows)]
			if Path::new(&d.t.root_path).is_absolute() {
				rows.push((
					tr("NTFS 差分更新 · Ctrl+F5", "Refresh NTFS changes · Ctrl+F5").into(),
					Action::RefreshNtfs,
				));
			}
			for &n in &self.desk.pins {
				let delta = if d.earlier.is_some() {
					draw::signed(d.delta(n))
				} else {
					String::new()
				};
				rows.push((
					format!("{}   {}   {delta}   {}", tr("固定", "Pinned"), size(d.now(n)), d.path(n)),
					Action::JumpToNode(n),
				));
			}
			for (n, bytes) in planner::returned_paths(d, &self.history_logs).into_iter().take(8) {
				rows.push((
					format!(
						"{}   {}   {}",
						tr("整理した場所に再びデータあり", "Data present again after cleanup"),
						size(bytes),
						d.path(n)
					),
					Action::JumpToNode(n),
				));
			}
			for days in [7, 30] {
				if let Some(i) = baseline(&self.records, d.t.scanned_at_unix_secs, days) {
					let r = &self.records[i];
					let elapsed = (d.t.scanned_at_unix_secs - r.scanned_at) / 86_400;
					let delta = draw::signed(i128::from(d.estimated_total) - i128::from(r.allocated_bytes));
					rows.push((
						format!(
							"{days}{}  ·  {elapsed}{}   {delta}",
							tr("日間の増減", "d trend"),
							tr("日前と比較（推定容量）", "d ago (estimated size)")
						),
						Action::CompareRecord(i),
					));
				}
			}
			for (j, e, a) in [
				("ディスクを開く", "Disk", Action::ShowDisk),
				("面積図の階層を変更", "Treemap depth", Action::MapDepth),
				("増えた場所を比較", "Growth ranking", Action::Purpose(1)),
				("ファイル検索", "Find files", Action::Find),
				(
					"写真・動画・フォルダー整理",
					"Organize photos, videos and files",
					Action::Purpose(2),
				),
				("重複比較", "Compare duplicates", Action::Purpose(3)),
				("開発環境", "Development environments", Action::Purpose(4)),
				("整理候補", "Cleanup suggestions", Action::Purpose(0)),
				("バスケット", "Basket", Action::ShowBasket),
				("空きの目標", "Free space goal", Action::EditGoal),
			] {
				rows.push((tr(j, e).to_owned(), a));
			}
		}
		for (j, e, a) in [
			("保護領域の管理", "Manage protected paths", Action::Rules),
			("預かり中・復元", "Custody and restore", Action::ShowCustody),
			("記録・履歴", "History", Action::ShowHistory),
			("走査する場所", "Scan locations", Action::ShowLocations),
			("設定", "Settings", Action::ShowSettings),
		] {
			rows.push((tr(j, e).to_owned(), a));
		}
		let total = RecordStore::for_user().map_or(0, |s| s.total_bytes());
		rows.push((
			format!(
				"{}  {} / 512 MiB  ·  {}",
				tr("自動記録", "Auto records"),
				size(total),
				if self.keep_records {
					tr("保存を停止", "Stop saving")
				} else {
					tr("保存を開始", "Start saving")
				}
			),
			Action::ToggleKeepRecords,
		));
		self.desk.rows = rows;
	}
	pub(super) fn rules_list(&mut self, confirm: Option<usize>) {
		self.editing = Some(Action::Commands);
		self.set_input_text("");
		self.desk.offset = 0;
		let mut rows = vec![(tr("← 操作一覧へ", "← All commands").to_owned(), Action::Commands)];
		if let Some(e) = self.desk.rules.error() {
			rows.push((e.to_owned(), Action::Close));
		}
		for (i, (path, r)) in self.desk.rules.entries().iter().enumerate() {
			if confirm.is_some_and(|c| i != c) {
				continue;
			}
			let (label, a) = if confirm.is_some() {
				(tr("この保護を解除する", "Confirm removal"), Action::RemoveRule(i))
			} else {
				(tr("解除を確認…", "Review removal…"), Action::ReviewRule(i))
			};
			rows.push((format!("{label}   ·   {}   ·   {}", rule(*r), path.display()), a));
		}
		if rows.len() == 1 {
			rows.push((
				tr(
					"指定保護なし · 項目を右クリックして設定",
					"No custom rules · Right-click an item to protect it",
				)
				.to_owned(),
				Action::Close,
			));
		}
		self.desk.rows = rows;
	}
	pub(super) fn remove_rule(&mut self, i: usize) {
		let Some((path, r)) = self.desk.rules.entries().get(i) else {
			return;
		};
		match Protection::set(path, Some(*r), None) {
			Ok(_) => {
				if let Some(d) = &self.data {
					self.data = Some(d.with_recomputed_insights(self.exclude_dot_dirs));
					self.selected_insight = None;
					self.refresh_basket_visuals();
				}
				self.notice = tr(
					"指定した保護を解除しました。親の保護は引き続き有効です",
					"Rule removed. Parent rules still apply.",
				)
				.into();
			}
			Err(e) => self.notice = e.to_string(),
		}
	}
	fn matches_command(&self) -> impl Iterator<Item = usize> + '_ {
		let q = self.input.value().trim().to_lowercase();
		self.desk
			.rows
			.iter()
			.enumerate()
			.filter(move |(_, (s, _))| q.is_empty() || s.to_lowercase().contains(&q))
			.map(|(i, _)| i)
	}
	pub(super) fn run_command(&mut self, which: Option<usize>, bus: &EventLoopProxy<Answer>) {
		let Some(i) = which.or_else(|| self.matches_command().nth(self.desk.offset)) else {
			return;
		};
		let Some((_, a)) = self.desk.rows.get(i) else { return };
		let a = *a;
		self.editing = None;
		self.input.blur();
		if matches!(a, Action::MapDepth | Action::CompareRecord(_)) {
			self.act(Action::ShowDisk, bus);
		}
		self.act(a, bus);
	}
	pub(super) fn draw_commands(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		self.hits.retain(|(_, a)| matches!(a, Action::Close | Action::Submit));
		self.track = None;
		let ids: Vec<_> = self.matches_command().collect();
		let slots = ((h - 142.) / 38.).max(1.) as usize;
		self.desk.offset = self.desk.offset.min(ids.len().saturating_sub(1));
		c.rect(area(0., 50., w, h - 50.), 0., p.bg, 0.);
		let width = (w - 60.).min(920.);
		let x = (w - width) * 0.5;
		text(
			c,
			x,
			65.,
			width,
			14.,
			p.dim,
			format!(
				"Ctrl+K    {}   ·   {} / {}    ↑ ↓    Enter    Esc",
				tr("操作を検索", "Find a command"),
				(self.desk.offset + 1).min(ids.len()),
				ids.len()
			),
			0.,
		);
		for (slot, i) in ids.into_iter().skip(self.desk.offset).take(slots).enumerate() {
			let action = Action::RunCommand(i);
			let row = area(x, 96. + slot as f32 * 38., width, 34.);
			self.hits.push((row, action));
			let hot = self.hover == Some(action);
			c.rect(row, 6., if slot == 0 || hot { p.raised } else { p.panel }, 0.);
			if slot == 0 {
				c.rect(area(x + 2., row.y + 4., 4., 26.), 2., p.accent, 0.);
			}
			let mut tw = width - 40.;
			if let Action::JumpToNode(n) = self.desk.rows[i].1
				&& self.desk.pins.contains(&n)
				&& let Some(d) = &self.data
			{
				let max = self.desk.pins.iter().map(|id| d.now(*id)).max().unwrap_or(0).max(1);
				tw -= 202.;
				let bar = area(row.right() - 200., row.y + 14., 180., 6.);
				c.rect(bar, 3., p.bg, 0.);
				c.rect(area(bar.x, bar.y, bar.w * d.now(n) as f32 / max as f32, bar.h), 3., p.mint, 0.);
			}
			let label = fit_path_middle(c, &self.desk.rows[i].0, 14., tw);
			text(
				c,
				x + 18.,
				row.y + 7.,
				tw,
				14.,
				if hot || slot == 0 { p.accent } else { p.ink },
				label,
				0.,
			);
		}
	}
}
fn rule(r: Rule) -> &'static str {
	match r {
		Rule::ReadOnly => tr("変更禁止", "Read only"),
		Rule::MoveOnly => tr("移動のみ", "Move only"),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn trends_use_only_nearby_measurements() {
		let records = [1, 6, 9, 30].map(|age| Record {
			path: PathBuf::new(),
			scanned_at: (40 - age) * 86_400,
			allocated_bytes: 1,
		});
		assert_eq!(baseline(&records, 40 * 86_400, 7), Some(1));
		assert_eq!(baseline(&records, 40 * 86_400, 30), Some(3));
		assert_eq!(baseline(&records[..3], 40 * 86_400, 30), None);
	}
}

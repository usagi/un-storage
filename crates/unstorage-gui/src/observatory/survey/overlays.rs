//! Workspaces, Master-Detail Inspectors, Context Menu & Dark-Scrim Modals (`overlays.rs`):
//! - `③ バスケット` (`draw_step3_basket_studio`): Before→After host drive hero gauge, honest
//!   `ExecutionReport` banner (real freed delta, VHDX shrink delta, errors, retry/history actions),
//!   and flat hairline-separated staged rows.
//! - `記録` (`draw_history_tab`): `.unsnap` Snapshot Tools bar + persistent `history.jsonl` log viewer.
//! - `設定` (`draw_settings_tab`): Persistent appearance, language, archive destination, delete default,
//!   WSL auto-shrink, and `UNPackageManager` integration.
//! - Floating Right-Click Context Menu (`draw_context_menu`) strictly gated by `evaluate_node_capabilities`.
//! - Dark-Scrim Modals: `Locations`, `ConfirmEmptyTrash`, `ConfirmCompactVhdx`, `Executing` progress card.

use super::super::i18n::{self, Msg};
use super::super::persistence::format_timestamp_compact;
use super::draw::{Palette, disk_icon, draw_button, draw_checkbox, draw_glass_surface, draw_mint_cta, fit_path_middle, text};
use super::*;
use unstorage_core::{PlannedAction, foreign_in_build};
use unstorage_scan::{VolumeBackingKind, parse_wsl_virtual_target};
use unuit_canvas::{PixelGrid, Prepared, mix_rgb};

const MCP_ROW_H: f32 = 42.;

pub(super) fn clean_human_subtitle(raw: &str) -> &str {
	let s = raw.trim();
	for prefix in [
		"見直しトレイ: ",
		"見直しトレイ:",
		"Review Tray: ",
		"自動整理候補: ",
		"外部ツール案内: ",
	] {
		if let Some(rest) = s.strip_prefix(prefix) {
			return rest.trim();
		}
	}
	s
}

pub(super) fn push_backdrop_close_hits(s: &mut State, w: f32, h: f32, box_r: Bounds, close_action: Action) {
	if box_r.y > 2. {
		s.hits.push((area(0., 0., w, box_r.y), close_action));
	}
	if box_r.bottom() + 2. < h {
		s.hits.push((area(0., box_r.bottom(), w, h - box_r.bottom()), close_action));
	}
	if box_r.x > 2. {
		s.hits.push((area(0., box_r.y, box_r.x, box_r.h), close_action));
	}
	if box_r.right() + 2. < w {
		s.hits
			.push((area(box_r.right(), box_r.y, w - box_r.right(), box_r.h), close_action));
	}
}

impl State {
	pub(super) fn draw_s0_launcher(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let inv = self.ensure_launcher().clone();
		let sys = &inv.storage;
		let top = 56.;
		let bottom_limit = h - 36.;

		let banner = area(14., top, w - 28., 66.);
		c.rect(banner, 8., p.panel, 0.);
		c.rect(banner, 8., p.edge, 1.);

		let used_phys = sys.physical_total_bytes.saturating_sub(sys.physical_free_bytes);
		let phys_line = i18n::fmt(
			Msg::S0PhysicalFmt,
			&[
				("total", &size(sys.physical_total_bytes)),
				("used", &size(used_phys)),
				("free", &size(sys.physical_free_bytes)),
				("drives", &sys.physical_drive_count.to_string()),
			],
		);
		text(c, 28., top + 9., w - 256., 15., p.ink, phys_line, 0.);

		let excluded_line = i18n::fmt(
			Msg::S0ExcludedFmt,
			&[
				("virtuals", &sys.virtual_mount_count.to_string()),
				("vhdxs", &sys.vhdx_count.to_string()),
				("vhdx_size", &size(sys.vhdx_host_allocated_bytes)),
			],
		);
		text(c, 28., top + 37., w - 256., 12., p.accent, excluded_line, 0.);

		if self.data.is_some() {
			draw_button(
				self,
				c,
				area(w - 222., top + 15., 194., 36.),
				Action::CloseOverlay,
				i18n::msg(Msg::S0ResumeBtn),
				false,
				p,
			);
		}

		let ja = i18n::is_ja();
		let caption = match (self.data.is_some(), ja) {
			(true, true) => "今の場所で",
			(true, false) => "Current scan",
			(false, true) => "目的 → 場所",
			(false, false) => "Task → place",
		};
		text(c, 24., top + 84., 130., 14., p.accent, caption, 0.);
		let step = (w - 171.) / 5.;
		let labels = if ja {
			["空きを増やす", "増えた所", "ファイル整理", "重複を探す", "環境別の内訳"]
		} else {
			["Free space", "What grew", "Organize files", "Duplicates", "By app"]
		};
		for (i, label) in labels.iter().enumerate() {
			draw_button(
				self,
				c,
				area(150. + i as f32 * step, top + 75., step - 6., 36.),
				Action::Purpose(i as u8),
				label,
				self.purpose == Some(i as u8),
				p,
			);
		}
		let body_y = top + 124.;
		let body_h = (bottom_limit - body_y - 4.).max(160.);
		let left_w = ((w - 44.) * 0.60).clamp(440., w - 320.);
		let right_x = 14. + left_w + 16.;
		let right_w = (w - right_x - 14.).max(240.);

		text(c, 20., body_y, left_w - 12., 13., p.dim, i18n::msg(Msg::S0DrivesHeading), 0.);
		text(
			c,
			right_x + 4.,
			body_y,
			right_w - 8.,
			13.,
			p.dim,
			i18n::msg(Msg::S0QuickHeading),
			0.,
		);

		let ordered = data::ordered_launcher_volumes(sys);
		let card_h = 62.;
		let max_cards = ((body_h - 28.) / (card_h + 6.)).floor().max(1.) as usize;
		let start = self.launcher_scroll.min(ordered.len().saturating_sub(max_cards));

		for (slot, (idx, vol)) in ordered.iter().enumerate().skip(start).take(max_cards).enumerate() {
			let y = body_y + 26. + slot as f32 * (card_h + 6.);
			let card = area(14., y, left_w, card_h);
			let is_vhdx = vol.backing == VolumeBackingKind::VirtualDiskFile;
			let is_virtual = vol.backing == VolumeBackingKind::CloudOrVirtualMount;
			c.rect(card, 7., p.panel, 0.);
			c.rect(area(card.x, card.bottom() - 1., card.w, 1.), 0., p.edge, 0.);
			if is_vhdx {
				c.rect(area(card.x, card.y + 8., 3., card.h - 16.), 1.5, p.accent, 0.);
			}

			let badge = match vol.backing {
				VolumeBackingKind::PhysicalLocal => i18n::msg(Msg::S0TagPhysical),
				VolumeBackingKind::SameDisk => i18n::msg(Msg::S0TagSameDisk),
				VolumeBackingKind::CloudOrVirtualMount => i18n::msg(Msg::S0TagVirtual),
				VolumeBackingKind::VirtualDiskFile => i18n::msg(Msg::S0TagVhdx),
			};
			let id_note = vol.volume_identity.as_deref().map_or_else(String::new, |id| format!(" · {id}"));
			let head = format!("[{badge}]  {}{id_note}", vol.display_name());
			text(
				c,
				card.x + 14.,
				card.y + 7.,
				card.w - 208.,
				13.5,
				if is_virtual { p.dim } else { p.ink },
				head,
				0.,
			);

			let cap_note = if is_vhdx {
				format!("Host {}", size(vol.entry.total_bytes))
			} else {
				format!(
					"{} / {}  (Free {})",
					size(vol.entry.used_bytes),
					size(vol.entry.total_bytes),
					size(vol.entry.free_bytes)
				)
			};
			text(c, card.x + 14., card.y + 33., card.w - 220., 12., p.dim, cap_note, 0.);

			let bar = area(card.x + 260., card.y + 41., (card.w - 455.).max(60.), 6.);
			if card.w > 480. && !is_vhdx {
				c.rect(bar, 3., p.bg, 0.);
				let frac = vol.entry.used_fraction();
				c.rect(
					bar.local(0., 0., bar.w * frac, bar.h),
					3.,
					if frac > 0.9 { p.rose } else { p.blue },
					0.,
				);
			}

			let btn_w = if is_vhdx { 164. } else { 146. };
			let btn_lbl = if is_vhdx {
				i18n::msg(Msg::S0VhdxAction)
			} else {
				i18n::msg(Msg::S0ScanAction)
			};
			draw_button(
				self,
				c,
				area(card.right() - btn_w - 12., card.y + 13., btn_w, 35.),
				Action::LaunchVolume(idx),
				btn_lbl,
				!is_virtual,
				p,
			);
		}

		let mut qy = body_y + 26.;
		for (q_idx, q) in inv.quick_folders.iter().take(8).enumerate() {
			let r = area(right_x + (q_idx % 2) as f32 * (right_w + 6.) / 2., qy, (right_w - 6.) / 2., 40.);
			let action = Action::LaunchQuick(q_idx);
			let hover = self.hover == Some(action);
			self.hits.push((r, action));
			c.rect(r, 7., if hover { p.sel } else { p.panel }, 0.);
			c.rect(r, 7., if hover { p.accent } else { p.edge }, 1.);
			let name = q.label.split("  (").next().unwrap_or(&q.label);
			let help = match name {
				"Downloads" | "ダウンロード" => library::tr("未整理の資料・圧縮ファイル", "Sort loose files and archives"),
				"Desktop" | "デスクトップ" => library::tr("作業ごとにまとめる", "Group by task"),
				"Pictures" | "ピクチャ" => library::tr("似た写真・撮影日", "Similar shots and dates"),
				"Videos" | "ビデオ" => library::tr("録画・長い動画", "Recordings and long videos"),
				"Documents" | "ドキュメント" => library::tr("重複を比べる", "Compare duplicates"),
				"Music" | "ミュージック" => library::tr("同じ内容を探す", "Find identical tracks"),
				"projects" | "プロジェクト" => library::tr("開発環境の内訳", "Development tools"),
				_ => library::tr("使用量を確認", "Inspect usage"),
			};
			text(c, r.x + 9., r.y + 3., r.w - 18., 13., p.ink, name, 0.);
			let line = if hover {
				fit_path_middle(c, &q.path.to_string_lossy(), 11., r.w - 18.)
			} else {
				help.to_owned()
			};
			text(c, r.x + 9., r.y + 21., r.w - 18., 11., p.dim, line, 0.);
			if q_idx % 2 == 1 || q_idx + 1 == inv.quick_folders.len() {
				qy += 43.;
			}
		}
		draw_button(
			self,
			c,
			area(right_x, qy + 4., right_w, 36.),
			Action::Scan,
			i18n::msg(Msg::S0CustomBtn),
			false,
			p,
		);
		draw_button(
			self,
			c,
			area(right_x, qy + 46., right_w, 36.),
			Action::Load,
			i18n::msg(Msg::S0OpenSnapBtn),
			false,
			p,
		);
	}

	pub(super) fn draw_active_modal(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		match self.modal {
			ModalKind::Locations => {
				let box_r = area(8., 52., w - 16., h - 60.);
				push_backdrop_close_hits(self, w, h, box_r, Action::CloseOverlay);
				c.rect(box_r, 12., p.bg, 0.);
				c.rect(box_r, 12., p.edge, 1.5);
				self.draw_s0_launcher(c, w, h, p);
			}
			ModalKind::ConfirmEmptyTrash => self.draw_confirm_empty_recycle_bin(c, w, h, p),
			ModalKind::ConfirmCompactVhdx(id) => self.draw_confirm_compact_vhdx(c, w, h, id, p),
			ModalKind::ConfirmRelease(index) => self.draw_confirm_release(c, w, h, index, p),
			ModalKind::SpacePlan => self.draw_space_plan(c, w, h, p),
			ModalKind::ConfirmRelief => self.draw_confirm_relief(c, w, h, p),
			ModalKind::None => {}
		}
	}

	/// **Step 3 (`③ バスケット`)** — Host Drive Before→After Gauge, Honest `ExecutionReport` Banner,
	/// and Flat Hairline-Separated Staged Items.
	pub(super) fn draw_step3_basket_studio(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, offset: usize, direct_delete: bool, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		self.hits.retain(|(b, _)| b.bottom() <= 51.);

		let panel = area(12., 54., w - 24., h - 88.);
		let tier = self.visual_tier;
		let eff_theme = self.effective_theme();
		draw_glass_surface(c, panel, [if tier >= 3 { 12. } else { 8. }; 4], tier, false, eff_theme, p);

		let plan = if self.is_busy_executing() {
			self.cached_plan
				.clone()
				.unwrap_or_else(|| unstorage_core::plan::ValidatedCleanupPlan {
					root_path: d.t.root_path.clone(),
					scanned_at_unix_secs: d.t.scanned_at_unix_secs,
					items: Vec::new(),
					executable_immediate_freed_bytes: 0,
					executable_trash_bytes: 0,
					blocked_item_count: 0,
					missing_item_count: 0,
					unconfirmed_mcp_proposal_count: 0,
				})
		} else {
			let Some(pl) = self.ensure_validated_plan() else {
				return;
			};
			pl
		};

		let ready_bytes = plan.executable_immediate_freed_bytes.saturating_add(plan.executable_trash_bytes);
		let ready_count = plan.items.iter().filter(|i| i.is_executable()).count();
		let (vol_total, free_now) = self.effective_volume_info(&d);

		let target = self.free_goal.filter(|_| vol_total > 0);
		let details = if plan.items.is_empty() { 0. } else { 22. };
		let extra = details + if target.is_some() { 22. } else { 0. };
		let hero = area(panel.x + 14., panel.y + 12., panel.w - 28., 78. + extra);
		let hero_radii = if tier >= 3 { [6., 24., 6., 6.] } else { [8.; 4] };
		draw_glass_surface(c, hero, hero_radii, tier, true, eff_theme, p);
		if tier >= 2 && ready_bytes > 0 {
			let aura_a = if eff_theme == Theme::MidnightSun { 0.10 } else { 0.16 };
			let _ = c.clipped(hero, |cv| {
				cv.radial_gradient(hero.x + 140., hero.y + 38., 250., 76., p.mint, aura_a, p.panel, 0.);
			});
		}

		let title = i18n::fmt(
			Msg::ConfirmTitleFmt,
			&[("n", &plan.items.len().to_string()), ("size", &size(ready_bytes))],
		);
		text(c, hero.x + 16., hero.y + 7., hero.w - 96., 14., p.ink, title, 0.);

		let estimate = recovery::Estimate::executable(&plan);
		let (gain, later) = estimate.gains(direct_delete);
		if vol_total > 0 && self.job.is_none() {
			draw_button(
				self,
				c,
				area(hero.right() - 168., hero.y + 24., 154., 28.),
				Action::EditGoal,
				i18n::msg(Msg::GoalEdit),
				target.is_some(),
				p,
			);
		}
		if let Some(goal) = target {
			let line = recovery::goal_line(goal, free_now, (gain, later));
			if self.job.is_none() {
				draw_button(
					self,
					c,
					area(hero.right() - 168., hero.y + 55., 154., 24.),
					Action::Space(planner::Command::Open),
					library::tr("整理案を比較", "Compare plans"),
					true,
					p,
				);
			}
			text(
				c,
				hero.x + 16.,
				hero.y + 52.,
				hero.w - 194.,
				12.,
				if free_now >= goal { p.mint } else { p.accent },
				line,
				0.,
			);
		}
		if !plan.items.is_empty() {
			let timing = estimate.label(direct_delete);
			let mut demand = 0u64;
			let mut download = 0;
			for item in plan.items.iter().filter(|i| i.is_executable()) {
				if matches!(item.action, PlannedAction::MoveToArchive { .. }) {
					demand = demand.saturating_add(d.t.logical_bytes[item.node.0 as usize].max(item.projected_bytes));
				} else if d
					.insights
					.iter()
					.any(|h| h.guidance(&d.t) == unstorage_core::discovery::Guidance::Download && h.target_nodes.contains(&item.node))
				{
					download += 1;
				}
			}
			let line = format!(
				"{} {}    ·    {} {}    ·    {} {}",
				library::tr("退避先の必要量（目安）", "Archive estimate"),
				size(demand),
				library::tr("再取得候補", "Possible downloads"),
				download,
				library::tr("実行対象外", "Skipped"),
				plan.items.len() - ready_count
			);
			text(c, hero.x + 16., hero.y + hero.h - 44., hero.w - 32., 12., p.ink, line, 0.);
			text(c, hero.x + 16., hero.y + 30., hero.w - 196., 13.5, p.mint, timing, 0.);
		}
		if vol_total > 0 {
			let after = free_now.saturating_add(gain).min(vol_total);
			let released = after.saturating_add(later).min(vol_total);
			let timeline = i18n::fmt(
				Msg::FreeTimeline,
				&[("free", &size(free_now)), ("after", &size(after)), ("later", &size(released))],
			);
			text(c, hero.x + 360., hero.y + 8., hero.w - 376., 12., p.ink, timeline, 1.);
			let grid = PixelGrid::new(c.geometry().2);
			let raw_gauge = area(hero.x + 16., hero.y + 56. + extra, hero.w - 32., 12.);
			let gauge = grid.map_or(raw_gauge, |g| g.snap(raw_gauge));
			c.rect(gauge, 6., p.bg, 0.);
			let vtot = vol_total.max(1) as f32;
			let used_now = vol_total.saturating_sub(free_now);
			let used_after = used_now.saturating_sub(gain);
			let w_used = gauge.w * (used_after as f32 / vtot).clamp(0., 1.);
			let w_gain = gauge.w * (gain.min(used_now) as f32 / vtot).clamp(0., 1.);
			let used_r_raw = area(gauge.x, gauge.y, w_used, gauge.h);
			let used_r = grid.map_or(used_r_raw, |g| g.snap(used_r_raw));
			if used_r.w > 0.5 {
				let radii = if w_gain > 0.5 { [6., 0., 0., 6.] } else { [6.; 4] };
				if tier <= 1 {
					c.rect_radii_alpha(used_r, radii, p.blue, 1., 0.);
				} else {
					c.rect_radii_gradient(used_r, radii, mix_rgb(p.blue, p.bg, 0.14), p.blue, 0., 1.);
				}
			}
			if w_gain > 0.5 {
				let gx = if used_r.w > 0.5 { used_r.right() } else { gauge.x };
				let gain_r_raw = area(gx, gauge.y, w_gain.max(6.).min(gauge.right() - gx), gauge.h);
				let gain_r = grid.map_or(gain_r_raw, |g| g.snap(gain_r_raw));
				let radii = if used_r.w > 0.5 { [0., 6., 6., 0.] } else { [6.; 4] };
				if tier <= 1 {
					c.rect_radii_alpha(gain_r, radii, p.mint, 1., 0.);
				} else {
					c.glow_radii(
						gain_r,
						radii,
						if tier >= 3 { 5. } else { 3. },
						p.mint,
						if eff_theme == Theme::MidnightSun { 0.16 } else { 0.28 },
					);
					c.rect_radii_gradient(gain_r, radii, p.mint, mix_rgb(p.mint, 0x00ff_ffff, 0.22), 0., 1.);
				}
			}
		}

		let mut cur_y = hero.bottom() + 10.;

		// ── Honest ExecutionReport Banner (shown after any run until dismissed!) ──
		if let Some(rep) = self.last_report.clone() {
			let has_fail = rep.failed_count > 0;
			let banner_col = if has_fail { p.rose } else { p.mint };
			let has_err_line = rep.first_error.is_some();
			let outcome = self
				.report_goal
				.zip(rep.free_after)
				.map(|((goal, estimate), free)| planner::outcome(goal, free, estimate, &rep));
			let banner_h = if has_err_line { 72. } else { 54. } + if outcome.is_some() { 20. } else { 0. };
			let banner = area(panel.x + 14., cur_y, panel.w - 28., banner_h);
			if tier <= 1 {
				c.rect(banner, 8., p.sel, 0.);
			} else {
				c.rect_radii_alpha(
					banner,
					[8.; 4],
					mix_rgb(p.sel, banner_col, if tier >= 3 { 0.14 } else { 0.08 }),
					if tier >= 3 { 0.88 } else { 0.96 },
					0.,
				);
			}
			c.rect(banner, 8., banner_col, 1.5);

			let gauge = match (rep.free_before, rep.free_after) {
				(Some(before), Some(after)) if vol_total >= after && after > before && banner.w > 850. => {
					let center = (banner.x + 27., banner.y + 25.);
					let angle = |n: u64| std::f32::consts::TAU * n as f32 / vol_total as f32;
					super::disc::trace(c, center, 17., 0. ..std::f32::consts::TAU, 3., p.edge);
					super::disc::trace(c, center, 17., 0. ..angle(before), 3., p.accent);
					super::disc::trace(c, center, 17., angle(before)..angle(after), 5., p.mint);
					40.
				}
				_ => 0.,
			};
			let headline = RunAmounts::from(&rep).headline(rep.ok_count, rep.failed_count);
			text(
				c,
				banner.x + 14. + gauge,
				banner.y + 6.,
				banner.w - 420. - gauge,
				13.,
				banner_col,
				headline,
				0.,
			);

			let mut deltas = Vec::new();
			if let (Some(fb), Some(fa)) = (rep.free_before, rep.free_after) {
				let measurement = i18n::fmt(Msg::ReportFreeDeltaFmt, &[("before", &size(fb)), ("after", &size(fa))]);
				deltas.push(format!("{measurement} ({})", super::draw::signed(i128::from(fa) - i128::from(fb))));
			} else {
				deltas.push(i18n::msg(Msg::NoMeasurement).to_owned());
			}
			if let (Some(vb), Some(va)) = (rep.vhdx_before, rep.vhdx_after) {
				deltas.push(i18n::fmt(Msg::ReportVhdxDeltaFmt, &[("before", &size(vb)), ("after", &size(va))]));
			}
			if !deltas.is_empty() {
				text(
					c,
					banner.x + 14. + gauge,
					banner.y + 27.,
					banner.w - 420. - gauge,
					11.5,
					p.ink,
					deltas.join("   ·   "),
					0.,
				);
			}
			if let Some(line) = outcome {
				text(c, banner.x + 14., banner.bottom() - 27., banner.w - 420., 11.5, p.ink, line, 0.);
			}
			if let Some(err) = &rep.first_error {
				text(c, banner.x + 14., banner.y + 46., banner.w - 420., 11., p.rose, err, 0.);
			}

			if self.job.is_none() {
				let btn_y = banner.y + (banner_h - 30.) * 0.5;
				let mut rx = banner.right() - 10.;
				rx -= 68.;
				draw_button(
					self,
					c,
					area(rx, btn_y, 68., 30.),
					Action::DismissReport,
					i18n::msg(Msg::ReportDismiss),
					false,
					p,
				);
				rx -= 96.;
				draw_button(
					self,
					c,
					area(rx, btn_y, 90., 30.),
					Action::ShowHistory,
					i18n::msg(Msg::ReportViewHistory),
					false,
					p,
				);
				if has_fail && !self.last_exec_errors.is_empty() {
					rx -= 116.;
					draw_button(
						self,
						c,
						area(rx, btn_y, 110., 30.),
						Action::ReviewRemaining,
						i18n::msg(Msg::ReviewLeft),
						false,
						p,
					);
				}
				if rep.held_bytes > 0 {
					rx -= 118.;
					draw_button(
						self,
						c,
						area(rx, btn_y, 112., 30.),
						Action::ShowCustody,
						i18n::msg(Msg::HdrCustody),
						false,
						p,
					);
				}
			}
			cur_y += banner_h + 8.;
		}

		// ── Calm Liberation Mode Toggle ──
		let half_w = (panel.w - 40.) * 0.5;
		let card_trash = area(panel.x + 14., cur_y, half_w, 48.);
		let card_direct = area(panel.x + 26. + half_w, cur_y, half_w, 48.);
		for (r, is_sel, act, head, desc, col) in [
			(
				card_direct,
				direct_delete,
				Action::SetDeleteMethod(true),
				i18n::msg(Msg::ConfirmModeDirectTitle),
				i18n::msg(Msg::ConfirmModeDirectDesc),
				p.rose,
			),
			(
				card_trash,
				!direct_delete,
				Action::SetDeleteMethod(false),
				i18n::msg(Msg::ConfirmModeTrashTitle),
				i18n::msg(Msg::ConfirmModeTrashDesc),
				p.accent,
			),
		] {
			if self.job.is_none() {
				self.hits.push((r, act));
			}
			c.rect(r, 7., if is_sel { p.sel } else { p.bg }, 0.);
			if is_sel {
				c.rect(area(r.x, r.y + 6., 3.5, r.h - 12.), 1.5, col, 0.);
			}
			let head_clean = format!("{}  {head}", if is_sel { '◉' } else { '○' });
			text(
				c,
				r.x + 12.,
				r.y + 5.,
				r.w - 24.,
				12.5,
				if is_sel { col } else { p.ink },
				head_clean,
				0.,
			);
			text(c, r.x + 12., r.y + 25., r.w - 24., 10.5, p.dim, desc, 0.);
		}
		cur_y += 56.;

		let has_wsl_guest_items = plan
			.items
			.iter()
			.any(|it| parse_wsl_virtual_target(&it.source_path, &plan.root_path).is_some());
		if has_wsl_guest_items {
			let wsl_bar = area(panel.x + 14., cur_y, panel.w - 28., 32.);
			c.rect(wsl_bar, 6., p.bg, 0.);
			if self.job.is_none() {
				draw_checkbox(
					self,
					c,
					area(wsl_bar.x + 4., wsl_bar.y + 2., wsl_bar.w - 8., wsl_bar.h - 4.),
					area(wsl_bar.x + 10., wsl_bar.y + 7., 18., 18.),
					Action::ToggleAutoShrinkVhdx,
					self.auto_compact_vhdx,
					false,
					p,
				);
			}
			text(
				c,
				wsl_bar.x + 36.,
				wsl_bar.y + 6.,
				wsl_bar.w - 48.,
				11.5,
				if self.auto_compact_vhdx { p.mint } else { p.ink },
				i18n::msg(Msg::BasketAutoShrinkVhdx),
				0.,
			);
			cur_y += 38.;
		}

		let has_archive_items = plan.items.iter().any(|it| matches!(it.action, PlannedAction::MoveToArchive { .. }));
		if has_archive_items {
			let arch_bar = area(panel.x + 14., cur_y, panel.w - 28., 32.);
			c.rect(arch_bar, 6., p.bg, 0.);
			let path_label = match &self.archive_dest {
				Some(dst) => i18n::fmt(Msg::D2ArchiveBarFmt, &[("path", &dst.display().to_string())]),
				None => i18n::msg(Msg::D2ArchiveNone).to_owned(),
			};
			let demand = plan
				.items
				.iter()
				.filter(|it| matches!(it.action, PlannedAction::MoveToArchive { .. }))
				.fold(0u64, |v, it| {
					v.saturating_add(d.t.logical_bytes[it.node.0 as usize].max(it.projected_bytes))
				});
			let arch_txt = planner::archive_label(&path_label, self.archive_free, demand);
			text(
				c,
				arch_bar.x + 12.,
				arch_bar.y + 6.,
				arch_bar.w - 148.,
				11.5,
				if self.archive_dest.is_some() { p.blue } else { p.rose },
				arch_txt,
				0.,
			);
			if self.job.is_none() {
				draw_button(
					self,
					c,
					area(arch_bar.right() - 132., arch_bar.y + 3., 124., 26.),
					Action::EditArchiveDest,
					i18n::msg(Msg::D2ArchiveEdit),
					false,
					p,
				);
			}
			cur_y += 38.;
		}

		let mcp_list: Vec<_> = self.basket.mcp_proposals().to_vec();
		if !mcp_list.is_empty() {
			let mcp_bytes: u64 = mcp_list.iter().map(|i| i.reclaimable_bytes).sum();
			let Some(d) = self.data.clone() else {
				return;
			};
			let room = panel.bottom() - 54. - cur_y - 26. - if plan.items.is_empty() { 78. } else { 56. };
			let rows = ((room / MCP_ROW_H).floor().max(1.) as usize).min(mcp_list.len());
			let hidden = mcp_list.len() - rows;
			let banner = area(panel.x + 14., cur_y, panel.w - 28., 26. + rows as f32 * MCP_ROW_H);
			c.rect(banner, 6., p.sel, 0.);
			let mut head = i18n::fmt(
				Msg::ConfirmMcpBannerFmt,
				&[("n", &mcp_list.len().to_string()), ("bytes", &size(mcp_bytes))],
			);
			if hidden > 0 {
				head = format!("{head}  {}", i18n::fmt(Msg::McpMoreFmt, &[("n", &hidden.to_string())]));
			}
			text(c, banner.x + 12., banner.y + 5., banner.w - 24., 11.5, p.accent, head, 0.);
			for (slot, item) in mcp_list.iter().take(rows).enumerate() {
				let y = banner.y + 26. + slot as f32 * MCP_ROW_H;
				c.rect(area(banner.x + 8., y, banner.w - 16., 1.), 0., p.edge, 0.);
				text(c, banner.x + 8., y + 5., 84., 12.5, p.accent, size(item.reclaimable_bytes), 1.);
				let avail = (banner.w - 290.).max(120.);
				let path = fit_path_middle(c, &d.path(item.node), 12., avail);
				text(c, banner.x + 100., y + 4., avail, 12., p.ink, path, 0.);
				// What the scan found comes first: the tool's own words are only a claim.
				let said: String = item
					.reason
					.chars()
					.map(|ch| if ch.is_control() { ' ' } else { ch })
					.take(160)
					.collect();
				let why = format!(
					"{}   {}",
					super::draw::evidence_text(d.t.evidence[item.node.0 as usize]),
					i18n::fmt(Msg::McpReasonFmt, &[("reason", &said)])
				);
				text(c, banner.x + 100., y + 22., avail, 10.5, p.dim, why, 0.);
				if self.job.is_none() {
					for (x, act, label, strong) in [
						(180., Action::AdoptMcp(item.node), Msg::D2Adopt, false),
						(90., Action::DismissMcp(item.node), Msg::D2Dismiss, false),
					] {
						draw_button(
							self,
							c,
							area(banner.right() - x, y + 7., 82., 28.),
							act,
							i18n::msg(label),
							strong,
							p,
						);
					}
				}
			}
			cur_y = banner.bottom() + 6.;
		}

		// ── Flat Hairline-Separated Staged Items ──
		let bottom_bar_y = panel.bottom() - 54.;
		let list_h = (bottom_bar_y - cur_y - 6.).max(44.);
		let row_h = 44.;
		let max_rows = (list_h / row_h).floor().max(1.) as usize;

		if plan.items.is_empty() {
			let empty_box = area(panel.x + 14., cur_y + 4., panel.w - 28., (list_h - 8.).max(72.));
			c.rect(empty_box, 8., p.bg, 0.);
			text(
				c,
				empty_box.x + 20.,
				empty_box.y + 18.,
				empty_box.w - 40.,
				13.,
				p.dim,
				i18n::msg(Msg::D2Empty),
				0.,
			);
			if self.job.is_none() && empty_box.h >= 94. {
				draw_button(
					self,
					c,
					area(empty_box.x + 20., empty_box.y + 52., 168., 34.),
					Action::ShowInsights,
					i18n::msg(Msg::ModeEasyClean),
					true,
					p,
				);
				draw_button(
					self,
					c,
					area(empty_box.x + 198., empty_box.y + 52., 168., 34.),
					Action::ShowDisk,
					i18n::msg(Msg::ModeDisk),
					false,
					p,
				);
			}
		} else {
			let start = offset.min(plan.items.len().saturating_sub(max_rows));
			for (slot, item) in plan.items.iter().skip(start).take(max_rows).enumerate() {
				let y = cur_y + slot as f32 * row_h;
				if y + row_h > bottom_bar_y - 2. {
					break;
				}
				let row_r = area(panel.x + 14., y, panel.w - 28., row_h);
				c.rect(area(row_r.x, row_r.bottom() - 1., row_r.w, 1.), 0., p.edge, 0.);

				let (tag_txt, tag_col) = match &item.action {
					PlannedAction::MoveToArchive { destination_root } => {
						(format!("[{} → {destination_root}]", i18n::msg(Msg::TagArchiveMove)), p.blue)
					}
					PlannedAction::CompactVhdxSlack => (format!("[{}]", i18n::msg(Msg::TagVhdxShrink)), p.mint),
					PlannedAction::RemoveOldBuilds => {
						let how = if direct_delete { Msg::TagDirectDel } else { Msg::TagHold };
						(format!("[{} · {}]", i18n::msg(Msg::TagOldBuilds), i18n::msg(how)), p.mint)
					}
					PlannedAction::MoveToTrash if direct_delete => (format!("[{}]", i18n::msg(Msg::TagDirectDel)), p.mint),
					PlannedAction::MoveToTrash if parse_wsl_virtual_target(&item.source_path, &plan.root_path).is_some() => {
						(format!("[{}]", i18n::msg(Msg::TagWslTrash)), p.accent)
					}
					PlannedAction::MoveToTrash => (format!("[{}]", i18n::msg(Msg::TagHold)), p.accent),
				};

				text(c, row_r.x + 8., row_r.y + 5., 84., 12.5, tag_col, size(item.projected_bytes), 1.);
				let path_avail = (row_r.w - 190.).max(120.);
				let clean_src = item
					.source_path
					.strip_suffix(r"\[vhdx-unreclaimed-slack]")
					.or_else(|| item.source_path.strip_suffix("/[vhdx-unreclaimed-slack]"))
					.unwrap_or(&item.source_path);
				let short_src = fit_path_middle(c, clean_src, 12., (path_avail * 0.72).max(140.));
				text(
					c,
					row_r.x + 100.,
					row_r.y + 4.,
					path_avail,
					12.,
					p.ink,
					format!("{tag_txt}   {short_src}"),
					0.,
				);

				let exec_err = self.last_exec_errors.get(&item.node).map(String::as_str);
				let (sub_note, sub_col) = if let Some(err) = exec_err {
					(err, p.rose)
				} else if let Some(issue) = item.issues.iter().find(|_| !item.is_executable()) {
					let txt = if issue.message == "Path no longer exists on disk." {
						i18n::msg(Msg::ItemAlreadyGone)
					} else {
						issue.message.as_str()
					};
					(txt, p.rose)
				} else {
					(clean_human_subtitle(&item.reason), p.dim)
				};
				text(c, row_r.x + 100., row_r.y + 23., path_avail, 10.5, sub_col, sub_note, 0.);
				if self.job.is_none() {
					draw_button(
						self,
						c,
						area(row_r.right() - 74., row_r.y + 8., 66., 26.),
						Action::Unstage(item.node),
						i18n::msg(Msg::BtnRemoveFromList),
						false,
						p,
					);
				}
			}
		}

		c.rect(area(panel.x + 14., bottom_bar_y - 2., panel.w - 28., 1.), 0., p.edge, 0.);
		if self.job.is_none() {
			draw_button(
				self,
				c,
				area(panel.x + 14., bottom_bar_y + 6., 138., 38.),
				Action::CloseOverlay,
				i18n::msg(Msg::BtnCancel),
				false,
				p,
			);
			if !plan.items.is_empty() {
				draw_button(
					self,
					c,
					area(panel.x + 158., bottom_bar_y + 6., 94., 38.),
					Action::ClearBasket,
					i18n::msg(Msg::DockBtnClear),
					false,
					p,
				);
				draw_button(
					self,
					c,
					area(panel.x + 258., bottom_bar_y + 6., 108., 38.),
					Action::ExportMarkdown,
					i18n::msg(Msg::D2ExportMd),
					false,
					p,
				);
				draw_button(
					self,
					c,
					area(panel.x + 372., bottom_bar_y + 6., 122., 38.),
					Action::ExportScript,
					i18n::msg(Msg::D2ExportScript),
					false,
					p,
				);
			}
			if ready_count > 0 && self.refresh.is_some() {
				text(
					c,
					panel.right() - 464.,
					bottom_bar_y + 16.,
					450.,
					12.,
					p.dim,
					i18n::msg(Msg::RefreshBusyWait),
					1.,
				);
			} else if ready_count > 0 {
				let one_way = |i: &unstorage_core::plan::ValidatedPlanItem| {
					matches!(i.action, PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds)
						&& (direct_delete || parse_wsl_virtual_target(&i.source_path, &plan.root_path).is_none())
				};
				let exec_msg = if !plan.items.iter().filter(|i| i.is_executable()).all(one_way) {
					Msg::BtnExecuteMixedFmt
				} else if direct_delete {
					Msg::BtnDeleteNowFmt
				} else {
					Msg::BtnExecuteNowFmt
				};
				let exec_lbl = i18n::fmt(exec_msg, &[("size", &size(ready_bytes))]);
				draw_mint_cta(
					self,
					c,
					area(panel.right() - 324., bottom_bar_y + 4., 310., 42.),
					Action::ConfirmExecClean,
					&exec_lbl,
					p,
				);
			}
		}
	}

	/// **`記録` Tab**: `.unsnap` Snapshot Tools + Persistent Master-Detail `history.jsonl` Viewer.
	/// **`預かり中` Tab**: everything held for seven days, soonest release first.
	pub(super) fn draw_custody_tab(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		self.hits.retain(|(b, _)| b.bottom() <= 51.);
		let panel = area(12., 54., w - 24., h - 88.);
		draw_glass_surface(
			c,
			panel,
			[if self.visual_tier >= 3 { 12. } else { 8. }; 4],
			self.visual_tier,
			false,
			self.effective_theme(),
			p,
		);
		let left = panel.x + 18.;
		if self.custody.is_empty() {
			text(c, left, panel.y + 14., panel.w - 36., 16., p.ink, i18n::msg(Msg::CustodyEmpty), 0.);
			text(c, left, panel.y + 42., panel.w - 36., 12.5, p.dim, i18n::msg(Msg::CustodyHow), 0.);
			return;
		}

		let title = i18n::fmt(
			Msg::CustodyTitleFmt,
			&[("n", &self.custody.len().to_string()), ("size", &size(self.custody_total_bytes()))],
		);
		text(c, left, panel.y + 14., panel.w - 220., 16., p.ink, title, 0.);
		text(c, left, panel.y + 42., panel.w - 220., 12.5, p.dim, i18n::msg(Msg::CustodyHow), 0.);
		let idle = self.job.is_none();
		if idle && self.custody.iter().any(|e| !e.kept) {
			draw_button(
				self,
				c,
				area(panel.right() - 164., panel.y + 18., 150., 32.),
				Action::AskRelease(None),
				i18n::msg(Msg::CustodyReleaseAll),
				false,
				p,
			);
		}

		let list_y = panel.y + 74.;
		let row_h = 86.;
		let visible = ((panel.bottom() - 10. - list_y) / row_h).floor().max(1.) as usize;
		let start = self.custody_offset.min(self.custody.len().saturating_sub(visible));
		self.custody_offset = start;
		c.rect(area(panel.x + 14., list_y, panel.w - 28., 1.), 0., p.edge, 0.);
		let now = super::current_unix_secs();
		let rows: Vec<_> = self
			.custody
			.iter()
			.enumerate()
			.skip(start)
			.take(visible)
			.map(|(i, e)| (i, e.original.clone(), e.bytes, (!e.kept).then(|| e.days_left(now))))
			.collect();
		for (slot, (index, original, bytes, days)) in rows.into_iter().enumerate() {
			let y = list_y + slot as f32 * row_h;
			let row = area(panel.x + 14., y, panel.w - 28., row_h);
			c.rect(area(row.x, row.bottom() - 1., row.w, 1.), 0., p.edge, 0.);
			let text_w = row.w - 520.;
			// `app / target / debug` says more than a bare `debug`.
			let names: Vec<_> = original
				.components()
				.filter(|c| matches!(c, std::path::Component::Normal(_)))
				.map(|c| c.as_os_str().to_string_lossy())
				.collect();
			let head = names[names.len().saturating_sub(3)..].join(" / ");
			text(c, row.x + 8., y + 7., text_w, 13.5, p.ink, head, 0.);
			let full = fit_path_middle(c, &original.to_string_lossy(), 11., text_w);
			text(c, row.x + 8., y + 29., text_w, 11., p.dim, full, 0.);
			text(c, row.right() - 502., y + 16., 96., 13., p.ink, size(bytes), 1.);
			let (left_txt, left_col) = match days {
				None => (i18n::msg(Msg::CustodyKept).to_owned(), p.mint),
				Some(0) => (i18n::msg(Msg::CustodyDueSoon).to_owned(), p.rose),
				Some(1) => (i18n::fmt(Msg::CustodyDaysFmt, &[("n", "1")]), p.rose),
				Some(n) => (i18n::fmt(Msg::CustodyDaysFmt, &[("n", &n.to_string())]), p.dim),
			};
			text(c, row.right() - 396., y + 17., 92., 12., left_col, left_txt, 0.);
			if !idle {
				continue;
			}
			for (x, bw, action, label) in [
				(400., 150., Action::RestoreAs(index), library::tr("別名で戻す…", "Restore as…")),
				(244., 96., Action::Postpone(index, false), library::tr("＋7日", "+7 days")),
				(
					142.,
					136.,
					Action::Postpone(index, true),
					library::tr("自動解放を停止", "Stop expiry"),
				),
			] {
				if days.is_some() || matches!(action, Action::RestoreAs(_)) {
					draw_button(self, c, area(row.right() - x, y + 47., bw, 30.), action, label, false, p);
				}
			}
			for (x, bw, action, label) in [
				(296., 104., Action::RestoreHeld(index), Msg::CustodyRestore),
				(186., 104., Action::AskRelease(Some(index)), Msg::CustodyReleaseOne),
				(76., 70., Action::RevealHeld(index), Msg::CustodyReveal),
			] {
				draw_button(self, c, area(row.right() - x, y + 11., bw, 32.), action, i18n::msg(label), false, p);
			}
		}
	}

	fn draw_confirm_release(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, index: Option<usize>, p: Palette) {
		let (what, bytes) = match index {
			Some(i) => {
				let Some(entry) = self.custody.get(i) else {
					return;
				};
				(entry.original.to_string_lossy().into_owned(), entry.bytes)
			}
			None => (
				i18n::fmt(
					Msg::CustodyAllItemsFmt,
					&[("n", &self.custody.iter().filter(|e| !e.kept).count().to_string())],
				),
				self.custody
					.iter()
					.filter(|e| !e.kept)
					.fold(0u64, |sum, e| sum.saturating_add(e.bytes)),
			),
		};
		let modal_w = (w - 80.).clamp(560., 680.);
		let modal_h = 196.;
		let box_r = area((w - modal_w) * 0.5, ((h - modal_h) * 0.5).max(20.), modal_w, modal_h);
		push_backdrop_close_hits(self, w, h, box_r, Action::CloseOverlay);
		c.rect(box_r, 12., p.panel, 0.);
		c.rect(box_r, 12., p.rose, 1.6);
		let (x, tw) = (box_r.x + 22., modal_w - 44.);
		text(c, x, box_r.y + 18., tw, 15., p.ink, i18n::msg(Msg::CustodyConfirmTitle), 0.);
		let shown = if index.is_some() {
			fit_path_middle(c, &what, 12.5, tw)
		} else {
			what
		};
		text(c, x, box_r.y + 52., tw, 12.5, p.ink, shown, 0.);
		text(c, x, box_r.y + 78., tw, 12.5, p.dim, i18n::msg(Msg::CustodyConfirmDesc), 0.);
		draw_button(
			self,
			c,
			area(box_r.right() - 400., box_r.bottom() - 56., 150., 38.),
			Action::CloseOverlay,
			i18n::msg(Msg::CustodyKeepHolding),
			false,
			p,
		);
		let confirm = i18n::fmt(Msg::CustodyConfirmBtnFmt, &[("size", &size(bytes))]);
		draw_button(
			self,
			c,
			area(box_r.right() - 242., box_r.bottom() - 56., 222., 38.),
			Action::ConfirmRelease(index),
			&confirm,
			false,
			p,
		);
	}

	pub(super) fn draw_history_tab(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		self.hits.retain(|(b, _)| b.bottom() <= 51.);
		let panel = area(12., 54., w - 24., h - 88.);
		draw_glass_surface(
			c,
			panel,
			[if self.visual_tier >= 3 { 12. } else { 8. }; 4],
			self.visual_tier,
			false,
			self.effective_theme(),
			p,
		);

		text(c, panel.x + 18., panel.y + 12., 320., 16., p.ink, i18n::msg(Msg::HistTitle), 0.);

		// Snapshot Tools strip (moved out of the global header for calm hierarchy!)
		if self.job.is_none() {
			draw_button(
				self,
				c,
				area(panel.right() - 348., panel.y + 6., 330., 32.),
				Action::Places(places::Op::Home),
				library::tr("よく使う場所・定期記録・時点比較", "Saved places · Schedule · Timeline"),
				false,
				p,
			);
		}
		let snap_y = panel.y + 44.;
		text(c, panel.x + 18., snap_y + 7., 180., 12., p.dim, i18n::msg(Msg::HistSnapSection), 0.);
		if self.job.is_none() {
			draw_button(
				self,
				c,
				area(panel.x + 196., snap_y, 188., 32.),
				Action::Load,
				i18n::msg(Msg::HistSnapOpen),
				false,
				p,
			);
			if self.data.is_some() {
				draw_button(
					self,
					c,
					area(panel.x + 392., snap_y, 188., 32.),
					Action::Save,
					i18n::msg(Msg::HistSnapSave),
					false,
					p,
				);
				draw_button(
					self,
					c,
					area(panel.x + 588., snap_y, 188., 32.),
					Action::Compare,
					i18n::msg(Msg::HistSnapDiff),
					false,
					p,
				);
			}
		}
		let keep = area(panel.x + 792., snap_y + 2., (panel.w - 806.).max(200.), 28.);
		draw_checkbox(
			self,
			c,
			keep,
			area(keep.x + 2., keep.y + 5., 18., 18.),
			Action::ToggleKeepRecords,
			self.keep_records,
			false,
			p,
		);
		let kept_bytes = super::super::records::RecordStore::for_user().map_or(0, |s| s.total_bytes());
		let keep_lbl = i18n::fmt(Msg::GrowthKeepFmt, &[("size", &size(kept_bytes))]);
		text(c, keep.x + 28., keep.y + 4., keep.w - 30., 12., p.ink, keep_lbl, 0.);
		c.rect(area(panel.x + 14., snap_y + 44., panel.w - 28., 1.), 0., p.edge, 0.);

		let body_y = snap_y + 56.;
		let body_h = (panel.bottom() - body_y - 12.).max(160.);
		let left_w = ((panel.w - 44.) * 0.56).clamp(320., 680.);
		let right_x = panel.x + 14. + left_w + 16.;
		let right_w = (panel.right() - right_x - 14.).max(240.);

		text(c, panel.x + 18., body_y, left_w, 12.5, p.dim, i18n::msg(Msg::HistLogSection), 0.);
		c.rect(area(right_x - 8., body_y, 1., body_h), 0., p.edge, 0.);

		let list_y = body_y + 24.;
		let row_h = 40.;
		let max_rows = (((panel.bottom() - 12.) - list_y) / row_h).floor().max(1.) as usize;

		if self.history_logs.is_empty() {
			text(
				c,
				panel.x + 18.,
				list_y + 12.,
				left_w - 20.,
				13.,
				p.dim,
				i18n::msg(Msg::HistEmpty),
				0.,
			);
			text(
				c,
				right_x + 4.,
				list_y + 12.,
				right_w - 8.,
				12.5,
				p.dim,
				i18n::msg(Msg::HistDetailSelect),
				0.,
			);
			return;
		}

		let start = self.history_offset.min(self.history_logs.len().saturating_sub(max_rows));
		let sel_idx = self.selected_history.filter(|&i| i < self.history_logs.len()).or(Some(0));

		for (slot, (idx, entry)) in self.history_logs.iter().enumerate().skip(start).take(max_rows).enumerate() {
			let y = list_y + slot as f32 * row_h;
			let rr = area(panel.x + 14., y, left_w, row_h);
			let is_sel = sel_idx == Some(idx);
			if is_sel || self.hover == Some(Action::SelectHistory(idx)) {
				c.rect(rr, 0., if is_sel { p.sel } else { p.bg }, 0.);
				if is_sel {
					c.rect(area(rr.x, rr.y + 6., 3., rr.h - 12.), 1.5, p.accent, 0.);
				}
			}
			c.rect(area(rr.x, rr.bottom() - 1., rr.w, 1.), 0., p.edge, 0.);
			self.hits.push((rr, Action::SelectHistory(idx)));

			let (status_lbl, status_col) = if entry.failed_count == 0 {
				(i18n::msg(Msg::HistStatusOk), p.mint)
			} else if entry.ok_count > 0 || !RunAmounts::from(entry).parts().is_empty() {
				(i18n::msg(Msg::HistStatusPartial), p.accent)
			} else {
				(i18n::msg(Msg::HistStatusFail), p.rose)
			};
			text(
				c,
				rr.x + 10.,
				rr.y + 10.,
				128.,
				11.5,
				p.dim,
				format_timestamp_compact(entry.timestamp_unix),
				0.,
			);
			text(c, rr.x + 142., rr.y + 10., 68., 11.5, status_col, status_lbl, 0.);
			text(
				c,
				rr.x + 214.,
				rr.y + 10.,
				96.,
				11.5,
				p.ink,
				format!("{} / {}", entry.ok_count, entry.failed_count),
				0.,
			);
			text(
				c,
				rr.right() - 104.,
				rr.y + 10.,
				96.,
				12.,
				p.mint,
				RunAmounts::from(entry).short(),
				1.,
			);
		}

		// Right Detail Pane
		let Some(sidx) = sel_idx else {
			return;
		};
		let entry = &self.history_logs[sidx];
		let mut dy = list_y;
		text(
			c,
			right_x + 4.,
			dy,
			right_w - 8.,
			14.,
			p.accent,
			format_timestamp_compact(entry.timestamp_unix),
			0.,
		);
		dy += 24.;
		let disp_root = fit_path_middle(c, &entry.root_path, 12., right_w - 8.);
		text(c, right_x + 4., dy, right_w - 8., 12., p.blue, disp_root, 0.);
		dy += 24.;
		text(
			c,
			right_x + 4.,
			dy,
			right_w - 8.,
			12.5,
			p.mint,
			RunAmounts::from(entry).headline(entry.ok_count, entry.failed_count),
			0.,
		);
		dy += 22.;
		if let (Some(fb), Some(fa)) = (entry.free_before, entry.free_after) {
			let line = i18n::fmt(Msg::ReportFreeDeltaFmt, &[("before", &size(fb)), ("after", &size(fa))]);
			text(c, right_x + 4., dy, right_w - 8., 12., p.ink, line, 0.);
			dy += 20.;
		}
		if let (Some(vb), Some(va)) = (entry.vhdx_before, entry.vhdx_after) {
			let line = i18n::fmt(Msg::ReportVhdxDeltaFmt, &[("before", &size(vb)), ("after", &size(va))]);
			text(c, right_x + 4., dy, right_w - 8., 12., p.ink, line, 0.);
			dy += 20.;
		}
		if let Some(err) = &entry.first_error {
			dy += 6.;
			text(c, right_x + 4., dy, right_w - 8., 11., p.dim, i18n::msg(Msg::HistDetailError), 0.);
			dy += 18.;
			if let Ok(run) = c.prepare(err, 11.5, 18., Mode::Wrap(right_w - 8.)) {
				c.text(area(right_x + 4., dy, right_w - 8., 58.), &run, p.rose, 0.);
				dy += (run.plan().lines().count().clamp(1, 3) as f32) * 18. + 8.;
			}
		}
		if !entry.sample_paths.is_empty() || entry.detail_log_path.is_some() {
			dy += 6.;
			text(
				c,
				right_x + 4.,
				dy + 2.,
				right_w - 160.,
				11.,
				p.dim,
				i18n::msg(Msg::HistDetailSamples),
				0.,
			);
			let has_detail = entry.detail_log_path.is_some();
			let samples = entry.sample_paths.clone();
			if has_detail {
				let btn_w = 148.;
				draw_button(
					self,
					c,
					area(right_x + right_w - btn_w - 4., dy - 3., btn_w, 24.),
					Action::OpenHistoryDetailLog(sidx),
					i18n::msg(Msg::HistOpenDetailLog),
					false,
					p,
				);
			}
			dy += 24.;
			for sp in &samples {
				if dy + 18. > panel.bottom() - 16. {
					break;
				}
				let fp = fit_path_middle(c, sp, 11.5, right_w - 12.);
				text(c, right_x + 8., dy, right_w - 12., 11.5, p.ink, fp, 0.);
				dy += 19.;
			}
		}
	}

	/// **`設定` Tab**: Calm borderless preferences saved automatically to `settings.json`.
	pub(super) fn draw_settings_tab(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		self.hits.retain(|(b, _)| b.bottom() <= 51.);
		let panel = area(12., 54., w - 24., h - 88.);
		draw_glass_surface(
			c,
			panel,
			[if self.visual_tier >= 3 { 12. } else { 8. }; 4],
			self.visual_tier,
			false,
			self.effective_theme(),
			p,
		);

		let col_x = panel.x + 28.;
		let col_w = (panel.w - 56.).min(840.);
		let mut y = panel.y + 12.;

		text(c, col_x, y, col_w, 17., p.ink, i18n::msg(Msg::SetTitle), 0.);
		y += 22.;
		text(c, col_x, y, col_w, 12., p.dim, i18n::msg(Msg::SetSubtitle), 0.);
		y += 20.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		let bytes = self.files.preview_bytes();
		let usage = self.local_usage.map_or_else(|| "—".to_string(), size);
		text(
			c,
			col_x + 180.,
			panel.y + 10.,
			285.,
			12.,
			p.dim,
			format!("{} {usage}", library::tr("設定・記録", "Settings & records")),
			0.,
		);

		draw_button(
			self,
			c,
			area(col_x + 470., panel.y + 8., 340., 30.),
			Action::ClearPreviews,
			&format!(
				"{} {} · {}",
				library::tr("プレビュー", "Previews"),
				size(bytes as u64),
				library::tr("ディスク 0 B · 解放", "Disk 0 B · Clear")
			),
			false,
			p,
		);
		// Theme (4 official choices: System Auto, Annular Eclipse, Midnight Sun, Lunar Eclipse)
		text(c, col_x, y, 200., 13., p.ink, i18n::msg(Msg::SetThemeHeading), 0.);
		for (slot, (theme_id, lbl)) in [
			(3_usize, i18n::msg(Msg::SetThemeSystem)),
			(0_usize, i18n::msg(Msg::SetThemeAmber)),
			(2_usize, i18n::msg(Msg::SetThemeLight)),
			(1_usize, i18n::msg(Msg::SetThemeViolet)),
		]
		.into_iter()
		.enumerate()
		{
			draw_button(
				self,
				c,
				area(col_x + 216. + slot as f32 * 136., y - 4., 128., 30.),
				Action::SetTheme(theme_id),
				lbl,
				self.theme == theme_id,
				p,
			);
		}
		y += 35.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		let card_h = (h - 660.).clamp(30., 88.);
		let card_w = (col_w - 146.) / 3.;
		text(
			c,
			col_x,
			y + (card_h - 28.) * 0.5,
			122.,
			13.,
			p.ink,
			i18n::msg(Msg::SetTierHeading),
			0.,
		);
		for (slot, (tier, name, caption)) in [
			(1, Msg::SetTierSimple, Msg::TierFlat),
			(2, Msg::SetTierMiddle, Msg::TierDial),
			(3, Msg::SetTierRich, Msg::TierGlass),
		]
		.into_iter()
		.enumerate()
		{
			let card = area(col_x + 130. + slot as f32 * (card_w + 8.), y - 4., card_w, card_h);
			let action = Action::SetVisualTier(tier);
			self.hits.push((card, action));
			let selected = self.visual_tier == tier;
			let hot = self.hover == Some(action);
			c.rect(
				card,
				8.,
				if selected {
					p.sel
				} else if hot {
					p.raised
				} else {
					p.panel
				},
				0.,
			);
			c.rect(
				card,
				8.,
				if selected || hot { p.accent } else { p.edge },
				if selected { 2. } else { 1. },
			);
			let side = card_h - 6.;
			let theme = self.effective_theme();
			self.tier_previews.show(c, area(card.x + 4., card.y + 3., side, side), theme, tier);
			let x = card.x + side + 10.;
			let mid = card.y + card.h / 2.;
			let width = card.right() - x - 4.;
			let detail = card_h >= 52. && width >= 106.;
			text(c, x, mid - if detail { 21. } else { 10. }, width, 13., p.ink, i18n::msg(name), 0.);
			if detail {
				text(c, x, mid + 2., width, 11.5, p.dim, i18n::msg(caption), 0.);
			}
		}
		y += card_h + 5.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		// Language
		text(c, col_x, y, 200., 13., p.ink, i18n::msg(Msg::SetLangHeading), 0.);
		draw_button(
			self,
			c,
			area(col_x + 216., y - 4., 160., 30.),
			Action::Lang,
			&i18n::button_label(),
			false,
			p,
		);
		text(
			c,
			col_x + 390.,
			y + 2.,
			(col_w - 390.).max(80.),
			11.5,
			p.dim,
			i18n::msg(Msg::SetLangCycleHint),
			0.,
		);
		y += 35.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		// Default Move Destination
		text(c, col_x, y, col_w, 13., p.ink, i18n::msg(Msg::SetArchiveHeading), 0.);
		y += 22.;
		let arch_str = self
			.archive_dest
			.as_ref()
			.map_or_else(|| "—".to_owned(), |d| d.display().to_string());
		let arch_disp = fit_path_middle(c, &arch_str, 12.5, (col_w - 148.).max(140.));
		text(c, col_x, y + 4., (col_w - 148.).max(140.), 12.5, p.blue, arch_disp, 0.);
		draw_button(
			self,
			c,
			area(col_x + col_w - 134., y - 2., 134., 28.),
			Action::EditArchiveDest,
			i18n::msg(Msg::D2ArchiveEdit),
			false,
			p,
		);
		y += 34.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		// Default Delete Method
		text(c, col_x, y, col_w, 13., p.ink, i18n::msg(Msg::SetDeleteDefaultHeading), 0.);
		y += 22.;
		draw_button(
			self,
			c,
			area(col_x, y, 260., 30.),
			Action::SetDeleteDefault(true),
			i18n::msg(Msg::TagDirectDel),
			self.prefer_direct_delete,
			p,
		);
		draw_button(
			self,
			c,
			area(col_x + 272., y, 260., 30.),
			Action::SetDeleteDefault(false),
			i18n::msg(Msg::TagHold),
			!self.prefer_direct_delete,
			p,
		);
		y += 37.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		// Auto-Suggestion Scope (default ON dot-dir exclusion)
		text(c, col_x, y, col_w, 13., p.ink, i18n::msg(Msg::SetDotDirHeading), 0.);
		y += 21.;
		draw_checkbox(
			self,
			c,
			area(col_x, y, col_w, 24.),
			area(col_x + 2., y + 3., 18., 18.),
			Action::ToggleExcludeDotDirs,
			self.exclude_dot_dirs,
			false,
			p,
		);
		text(c, col_x + 30., y + 3., col_w - 32., 12., p.ink, i18n::msg(Msg::SetDotDirLabel), 0.);
		y += 31.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		// Whole-drive scans from the file table
		if cfg!(windows) {
			text(c, col_x, y, col_w, 13., p.ink, i18n::msg(Msg::SetFastHeading), 0.);
			y += 21.;
			draw_checkbox(
				self,
				c,
				area(col_x, y, col_w, 24.),
				area(col_x + 2., y + 3., 18., 18.),
				Action::ToggleFastDriveScan,
				self.fast_drive_scan,
				false,
				p,
			);
			text(c, col_x + 30., y + 3., col_w - 32., 12., p.ink, i18n::msg(Msg::SetFastLabel), 0.);
			y += 31.;
			c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
			y += 10.;
		}

		// WSL Auto-Shrink
		text(c, col_x, y, col_w, 13., p.ink, i18n::msg(Msg::SetWslHeading), 0.);
		y += 21.;
		draw_checkbox(
			self,
			c,
			area(col_x, y, col_w, 24.),
			area(col_x + 2., y + 3., 18., 18.),
			Action::ToggleAutoShrinkVhdx,
			self.auto_compact_vhdx,
			false,
			p,
		);
		text(c, col_x + 30., y + 3., col_w - 32., 12., p.ink, i18n::msg(Msg::SetWslAutoLabel), 0.);
		y += 31.;
		c.rect(area(col_x, y, col_w, 1.), 0., p.edge, 0.);
		y += 10.;

		// UNPackageManager
		text(c, col_x, y, 220., 13., p.ink, i18n::msg(Msg::SetUnpmHeading), 0.);
		if self.has_unpm {
			draw_button(
				self,
				c,
				area(col_x + 240., y - 4., 230., 30.),
				Action::Unpm,
				i18n::msg(Msg::SetUnpmLaunch),
				false,
				p,
			);
		} else {
			text(c, col_x + 240., y + 2., col_w - 240., 12., p.dim, i18n::msg(Msg::SetUnpmAbsent), 0.);
		}
	}

	/// Floating Right-Click Context Menu gated strictly by `evaluate_node_capabilities`.
	pub(super) fn draw_context_menu(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let (Some(cm), Some(d)) = (self.context_menu, self.data.clone()) else {
			return;
		};
		self.hits.clear();
		let caps = self.capabilities(&d, cm.node);
		let mut items: Vec<(Action, &str, bool)> = Vec::new();
		self.files.load();
		if !d.t.is_virtual_guest_node(cm.node) {
			use unstorage_core::protection::Rule;
			let raw = d.path(cm.node);
			let path = Path::new(&raw);
			if d.protection.error().is_some() {
				items.push((
					Action::CloseContextMenu,
					library::tr("保護設定を読めません", "Protection unavailable"),
					true,
				));
			} else if let Some(rule) = d.protection.exact(path) {
				let label = match rule {
					Rule::ReadOnly => library::tr("変更禁止を解除", "Remove read-only rule"),
					Rule::MoveOnly => library::tr("移動のみを解除", "Remove move-only rule"),
				};
				items.push((Action::Protect(cm.node, None), label, true));
			} else if path.is_absolute() {
				items.push((
					Action::Protect(cm.node, Some(Rule::ReadOnly)),
					library::tr("保護 · 変更禁止", "Protect · read only"),
					false,
				));
				items.push((
					Action::Protect(cm.node, Some(Rule::MoveOnly)),
					library::tr("保護 · 移動のみ許可", "Protect · moves only"),
					false,
				));
			}
			let excluded = library::exact_exclusion(Path::new(&d.path(cm.node)), &self.files.ignored);
			items.push((
				Action::Space(planner::Command::Ignore(cm.node)),
				if excluded {
					library::tr("整理案の除外を解除", "Allow in plans")
				} else {
					library::tr("一括整理から除外", "Exclude from bulk plans")
				},
				false,
			));
		}
		if caps.can_empty_recycle_bin {
			items.push((Action::AskEmptyRecycleBin, i18n::msg(Msg::CtxEmptyBin), true));
		}
		if caps.can_compact_vhdx_now {
			items.push((Action::AskCompactVhdx(cm.node), i18n::msg(Msg::CtxCompactVhdx), true));
		}
		if caps.is_staged || caps.is_partial {
			items.push((Action::ToggleCheck(cm.node), i18n::msg(Msg::CtxRemoveBasket), false));
		} else if caps.can_stage_delete && (self.active_tab == WorkspaceTab::Explorer || self.may_check(&d, cm.node)) {
			let parts = self.has_parts_to_tidy(&d, cm.node);
			let label = if parts { Msg::ListPutPartsBtn } else { Msg::CtxAddBasket };
			items.push((Action::ToggleCheck(cm.node), i18n::msg(label), true));
			if parts && foreign_in_build(&d.t, cm.node).is_empty() {
				items.push((Action::StageWhole(cm.node), i18n::msg(Msg::CtxAddWhole), false));
			}
		}
		if caps.can_stage_archive {
			items.push((Action::StageArchive(cm.node), i18n::msg(Msg::CtxMoveDrive), false));
		}
		if d.dir(cm.node) {
			items.push((
				Action::Files(library::Cmd::Open(cm.node, library::Mode::Folder)),
				if i18n::is_ja() {
					"ここでファイル整理"
				} else {
					"Organize here"
				},
				false,
			));
		}
		if d.dir(cm.node) && d.t.first_child[cm.node.0 as usize].is_some() {
			items.push((Action::Breakdown(cm.node, false), i18n::msg(Msg::Types), false));
			items.push((Action::SearchHere(cm.node), i18n::msg(Msg::SearchHere), false));
			items.push((Action::List(Listing::FilesIn(cm.node)), i18n::msg(Msg::ScopeFiles), false));
			items.push((Action::DiscOpen(cm.node), i18n::msg(Msg::CtxOnDisc), false));
		}
		if d.is_unexpanded_vhdx(cm.node) {
			items.push((Action::Open(cm.node), i18n::msg(Msg::CtxOpenFolder), false));
		}
		if caps.can_open_in_os {
			items.push((Action::RevealNodeOs(cm.node), i18n::msg(Msg::CtxRevealOs), false));
		}
		if caps.can_copy_wsl_cmd {
			items.push((Action::CopyWslInspectCmd(cm.node), i18n::msg(Msg::CtxCopyWslCmd), false));
		}
		items.push((Action::Copy, i18n::msg(Msg::CtxCopyPath), false));

		let menu_w = 224.;
		let item_h = ((h - 26.) / items.len() as f32).clamp(20., 30.);
		let menu_h = items.len() as f32 * item_h + 10.;
		let mx = cm.x.clamp(8., (w - menu_w - 8.).max(8.));
		let my = cm.y.clamp(8., (h - menu_h - 8.).max(8.));
		let box_r = area(mx, my, menu_w, menu_h);

		// Outside click closes context menu without triggering underlying rows
		push_backdrop_close_hits(self, w, h, box_r, Action::CloseContextMenu);

		c.rect(area(mx + 2., my + 3., menu_w, menu_h), 8., 0x0005_070d, 0.);
		c.rect(box_r, 8., p.panel, 0.);
		c.rect(box_r, 8., p.edge, 1.4);

		for (i, (act, lbl, accent)) in items.into_iter().enumerate() {
			let rr = area(mx + 4., my + 5. + i as f32 * item_h, menu_w - 8., item_h);
			self.hits.push((rr, act));
			let hot = self.hover == Some(act);
			if hot {
				c.rect(rr, 5., p.sel, 0.);
			}
			text(
				c,
				rr.x + 10.,
				rr.y + 6.,
				rr.w - 20.,
				12.,
				if accent {
					p.mint
				} else if hot {
					p.accent
				} else {
					p.ink
				},
				lbl,
				0.,
			);
		}
	}

	fn draw_confirm_empty_recycle_bin(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let bin_bytes = self
			.live_recycle_bytes()
			.unwrap_or_else(|| Self::recycle_bin_node(&d).map_or(0, |(_, b)| b));

		let modal_w = (w - 80.).clamp(560., 680.);
		let modal_h = 216.;
		let mx = (w - modal_w) * 0.5;
		let my = ((h - modal_h) * 0.5).max(20.);
		let box_r = area(mx, my, modal_w, modal_h);
		push_backdrop_close_hits(self, w, h, box_r, Action::CloseOverlay);

		c.rect(box_r, 12., p.panel, 0.);
		c.rect(box_r, 12., p.mint, 1.8);

		let title = i18n::fmt(Msg::EmptyBinTitleFmt, &[("size", &size(bin_bytes))]);
		text(c, mx + 22., my + 18., modal_w - 44., 15., p.mint, title, 0.);
		text(c, mx + 22., my + 60., modal_w - 44., 12.5, p.ink, i18n::msg(Msg::EmptyBinDesc), 0.);

		draw_button(
			self,
			c,
			area(box_r.right() - 374., box_r.bottom() - 56., 108., 38.),
			Action::CloseOverlay,
			i18n::msg(Msg::EditCancel),
			false,
			p,
		);
		let confirm_lbl = i18n::fmt(Msg::EmptyBinConfirmFmt, &[("size", &size(bin_bytes))]);
		draw_mint_cta(
			self,
			c,
			area(box_r.right() - 258., box_r.bottom() - 57., 238., 40.),
			Action::ConfirmEmptyRecycleBin,
			&confirm_lbl,
			p,
		);
	}

	fn draw_confirm_compact_vhdx(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, id: Id, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let slack_bytes = d.t.allocated_bytes.get(id.0 as usize).copied().unwrap_or(0);
		let raw_p = d.path(id);
		let vhdx_disp = raw_p
			.strip_suffix(r"\[vhdx-unreclaimed-slack]")
			.or_else(|| raw_p.strip_suffix("/[vhdx-unreclaimed-slack]"))
			.unwrap_or(&raw_p);

		let modal_w = (w - 80.).clamp(580., 740.);
		let modal_h = 248.;
		let mx = (w - modal_w) * 0.5;
		let my = ((h - modal_h) * 0.5).max(20.);
		let box_r = area(mx, my, modal_w, modal_h);
		push_backdrop_close_hits(self, w, h, box_r, Action::CloseOverlay);

		c.rect(box_r, 12., p.panel, 0.);
		c.rect(box_r, 12., p.mint, 1.8);

		disk_icon(c, mx + 22., my + 20., p.accent);
		let title = i18n::fmt(Msg::VhdxModalTitleFmt, &[("size", &size(slack_bytes))]);
		text(c, mx + 48., my + 16., modal_w - 70., 14.5, p.mint, title, 0.);

		let short_vhdx = fit_path_middle(c, vhdx_disp, 12., modal_w - 44.);
		text(c, mx + 22., my + 48., modal_w - 44., 12., p.accent, short_vhdx, 0.);

		if let Ok(run) = c.prepare(i18n::msg(Msg::VhdxModalDesc), 12., 20., Mode::Wrap(modal_w - 44.)) {
			c.text(area(mx + 22., my + 78., modal_w - 44., 92.), &run, p.ink, 0.);
		}

		draw_button(
			self,
			c,
			area(mx + 22., box_r.bottom() - 56., 118., 38.),
			Action::CopyVhdxCompactCmd(id),
			i18n::msg(Msg::InspVhdxCompactCmd),
			false,
			p,
		);
		draw_button(
			self,
			c,
			area(box_r.right() - 392., box_r.bottom() - 56., 104., 38.),
			Action::CloseOverlay,
			i18n::msg(Msg::EditCancel),
			false,
			p,
		);
		let exec_lbl = i18n::fmt(Msg::VhdxModalExecFmt, &[("size", &size(slack_bytes))]);
		draw_mint_cta(
			self,
			c,
			area(box_r.right() - 280., box_r.bottom() - 57., 260., 40.),
			Action::ConfirmCompactVhdx(id),
			&exec_lbl,
			p,
		);
	}

	pub(super) fn draw_executing_progress_modal(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some(job) = &self.job else {
			return;
		};
		let done = job.m.done.load(Relaxed);
		let total = job.m.total.load(Relaxed).max(1);
		let frac = (done as f32 / total as f32).clamp(0.03, 1.0);
		let desc = job.m.description();

		let modal_w = (w - 80.).clamp(520., 660.);
		let modal_h = 204.;
		let mx = (w - modal_w) * 0.5;
		let my = ((h - modal_h) * 0.5).max(24.);
		let box_r = area(mx, my, modal_w, modal_h);

		c.rect(box_r, 12., p.panel, 0.);
		c.rect(box_r, 12., p.mint, 1.8);

		text(
			c,
			mx + 24.,
			my + 18.,
			modal_w - 48.,
			15.5,
			p.mint,
			i18n::msg(Msg::ExecModalTitle),
			0.,
		);
		text(c, mx + 24., my + 52., modal_w - 48., 12.5, p.ink, desc, 0.);
		text(
			c,
			mx + 24.,
			my + 78.,
			modal_w - 48.,
			11.5,
			p.dim,
			i18n::msg(if self.closing { Msg::ClosingAfterItem } else { Msg::ExecModalSub }),
			0.,
		);

		let bar = area(mx + 24., my + 114., modal_w - 48., 14.);
		c.rect(bar, 7., p.bg, 0.);
		c.rect(area(bar.x, bar.y, (bar.w * frac).max(10.), bar.h), 7., p.mint, 0.);
		c.rect(bar, 7., p.edge, 1.);

		draw_button(
			self,
			c,
			area(box_r.right() - 128., box_r.bottom() - 52., 104., 36.),
			Action::Cancel,
			i18n::msg(Msg::EditCancel),
			false,
			p,
		);
	}
}

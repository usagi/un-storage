//! Workspaces, Master-Detail Inspectors, Context Menu & Dark-Scrim Modals (`overlays.rs`):
//! - `① おすすめ` (`draw_step1_suggestions`): 3-column Master-Detail view with zero-modal
//!   Rust `target/` 3-level stacked inclusion picker and inline scrollable `Downloads`/folder contents.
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
use super::draw::{
	Palette, disk_icon, draw_button, draw_checkbox, draw_four_point_star, draw_glass_surface, draw_mint_cta, fit_path_middle, text,
};
use super::*;
use unstorage_core::{InsightKind, PlannedAction, TrustTier, analyze_rust_target_trim};
use unstorage_scan::{SteamPlayState, VolumeBackingKind, parse_wsl_virtual_target};
use unuit_canvas::{PixelGrid, Prepared, mix_rgb};

#[derive(Clone, Copy)]
enum SmartRow {
	Insight(usize),
	Steam(usize),
}

fn clean_human_title(active_cat: usize, raw: &str) -> String {
	let mut s = raw.trim();
	if active_cat == 4 {
		for prefix in [
			"Downloads に置かれたままの",
			"Downloads に散らばった",
			"Downloads 内の",
			"Downloads folder ",
		] {
			if let Some(rest) = s.strip_prefix(prefix) {
				s = rest.trim();
				break;
			}
		}
	}
	s.to_owned()
}

const MCP_ROW_H: f32 = 42.;

fn clean_human_subtitle(raw: &str) -> &str {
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

		let body_y = top + 76.;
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
				VolumeBackingKind::CloudOrVirtualMount => i18n::msg(Msg::S0TagVirtual),
				VolumeBackingKind::VirtualDiskFile => i18n::msg(Msg::S0TagVhdx),
			};
			let id_note = vol.volume_identity.as_deref().map_or_else(String::new, |id| format!(" · {id}"));
			let head = format!("[{badge}]  {}{id_note}", vol.entry.display_name);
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
		for (q_idx, q) in inv.quick_folders.iter().take(4).enumerate() {
			draw_button(
				self,
				c,
				area(right_x, qy, right_w, 36.),
				Action::LaunchQuick(q_idx),
				&q.label,
				false,
				p,
			);
			qy += 43.;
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
			ModalKind::ConfirmRelief => self.draw_confirm_relief(c, w, h, p),
			ModalKind::None => {}
		}
	}

	/// **Step 1 (`① おすすめ`) — Calm 3-Column Master-Detail Studio**:
	/// - Left Rail: 7 flat borderless categories with active accent strip.
	/// - Center List: Equal-height `40px` flat hairline-separated rows (selecting ≠ deciding!).
	/// - Right Inspector: Always-visible detail pane with zero-modal Rust `target/` 3-level picker
	///   and zero-modal scrollable `Downloads`/folder contents checklist.
	pub(super) fn draw_step1_suggestions(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let active_cat = self.insights_tab.min(CATEGORY_COUNT - 1);
		let offset = self.insights_offset;
		self.hits.retain(|(b, _)| b.bottom() <= 51. || b.y >= h - 95.);

		let panel = area(12., 54., w - 24., h - 152.);
		let tier = self.visual_tier;
		let eff_theme = self.effective_theme();
		draw_glass_surface(c, panel, [if tier >= 3 { 12. } else { 8. }; 4], tier, false, eff_theme, p);

		let now = if d.t.scanned_at_unix_secs > 0 {
			d.t.scanned_at_unix_secs
		} else {
			current_unix_secs()
		};

		let mut cat_totals = [(0_u64, 0_usize, 0_u64); CATEGORY_COUNT];
		let mut safe_unstaged_bytes = 0_u64;
		let mut safe_unstaged_count = 0_usize;
		let mut safe_any_exists = false;

		for ins in &d.insights {
			let ci = insight_category_index(ins);
			let targets = Self::insight_effective_targets(&d, ins);
			let all_cleaned = !targets.is_empty() && targets.iter().all(|&n| self.is_node_cleaned(n));
			let recycle_empty = ins.kind == InsightKind::SystemRecycleBin && self.live_recycle_bytes().is_some_and(|b| b < (16 << 20));
			if all_cleaned || recycle_empty {
				continue;
			}
			let eff_bytes = if ins.kind == InsightKind::SystemRecycleBin {
				self.live_recycle_bytes().unwrap_or(ins.allocated_bytes)
			} else if ins.reclaimable_bytes > 0 {
				ins.reclaimable_bytes
			} else {
				ins.allocated_bytes
			};
			cat_totals[ci].0 = cat_totals[ci].0.saturating_add(eff_bytes);
			cat_totals[ci].1 += 1;

			let mut ins_staged_b = 0_u64;
			for &nid in &targets {
				if self.is_node_staged(nid) {
					ins_staged_b = ins_staged_b.saturating_add(d.t.allocated_bytes[nid.0 as usize]);
				} else {
					ins_staged_b = ins_staged_b.saturating_add(self.basket_branch_bytes_for(nid));
				}
			}
			cat_totals[ci].2 = cat_totals[ci].2.saturating_add(ins_staged_b);

			if ins.tier == TrustTier::DirectBasketSafe
				&& ins.kind != InsightKind::SystemRecycleBin
				&& let Some(nid) = ins.node
				&& self.capabilities(&d, nid).can_stage_delete
			{
				let (eligible_quick, quick_bytes) = if Self::is_rust_surgical(&d, nid) {
					let plan = analyze_rust_target_trim(&d.t, nid, now, 7);
					(plan.dormant_profiles_bytes > 0, plan.dormant_profiles_bytes)
				} else if ins.kind == InsightKind::RegenerableBuildOrAppCache {
					let mt = d.t.mtime_unix_secs[nid.0 as usize];
					(mt <= 0 || now.saturating_sub(mt) >= 7 * 86_400, eff_bytes)
				} else {
					(true, eff_bytes)
				};
				if eligible_quick {
					safe_any_exists = true;
					if !self.is_target_or_branch_checked(nid) {
						safe_unstaged_bytes = safe_unstaged_bytes.saturating_add(quick_bytes);
						safe_unstaged_count += 1;
					}
				}
			}
		}

		if let Some(steam_list) = &self.steam_games {
			for g in steam_list {
				if matches!(g.state, SteamPlayState::Dormant { .. }) {
					cat_totals[6].0 = cat_totals[6].0.saturating_add(g.size_on_disk_bytes);
					cat_totals[6].1 += 1;
				}
			}
		}

		let mut body_top = panel.y + 8.;
		if safe_any_exists {
			let hero = area(panel.x + 10., body_top, panel.w - 20., 40.);
			if safe_unstaged_count > 0 {
				let h_radii = if tier >= 3 { [6., 16., 6., 6.] } else { [7.; 4] };
				draw_glass_surface(c, hero, h_radii, tier, true, eff_theme, p);
				let msg_txt = i18n::fmt(
					Msg::SafeQuickHeroFmt,
					&[("size", &size(safe_unstaged_bytes)), ("n", &safe_unstaged_count.to_string())],
				);
				text(c, hero.x + 14., hero.y + 9., hero.w - 318., 12.5, p.ink, msg_txt, 0.);
				if self.job.is_none() {
					draw_mint_cta(
						self,
						c,
						area(hero.right() - 292., hero.y + 5., 280., 30.),
						Action::AddAllSafeToBasket,
						i18n::msg(Msg::SafeQuickHeroBtn),
						p,
					);
				}
			} else {
				draw_glass_surface(c, hero, [7.; 4], tier, false, eff_theme, p);
				text(
					c,
					hero.x + 14.,
					hero.y + 9.,
					hero.w - 28.,
					12.5,
					p.mint,
					i18n::msg(Msg::SafeQuickHeroDone),
					0.,
				);
			}
			body_top += 48.;
		}

		let cat_meta = [
			(Msg::Cat0Recycle, Msg::CatDesc0),
			(Msg::Cat1WinTemp, Msg::CatDesc1),
			(Msg::Cat2Drivers, Msg::CatDesc2),
			(Msg::Cat3DevCaches, Msg::CatDesc3),
			(Msg::Cat4Downloads, Msg::CatDesc4),
			(Msg::Cat5Relocate, Msg::CatDesc5),
			(Msg::Cat6SystemWsl, Msg::CatDesc6),
		];

		// ── Column Geometry (Responsive for 1080px .. 1420px+) ──
		let rail_x = panel.x + 8.;
		let rail_w = if w >= 1280. {
			244.
		} else if w >= 1160. {
			216.
		} else {
			184.
		};
		let detail_w = if w >= 1160. { (w * 0.32).clamp(320., 440.) } else { 296. };
		let detail_x = panel.right() - detail_w - 8.;
		let list_x = rail_x + rail_w + 10.;
		let list_w = (detail_x - list_x - 10.).max(260.);
		let body_h = (panel.bottom() - body_top - 8.).max(240.);

		// Vertical hairline separators between the 3 columns
		c.rect(area(rail_x + rail_w + 4., body_top, 1., body_h), 0., p.edge, 0.);
		c.rect(area(detail_x - 5., body_top, 1., body_h), 0., p.edge, 0.);

		// ── Left Category Rail (flat borderless rows, tight Gestalt proximity) ──
		let cat_gap = 4.;
		let cat_h = ((body_h - cat_gap * (CATEGORY_COUNT as f32 - 1.)) / CATEGORY_COUNT as f32).clamp(40., 54.);
		for (ci, &(title_msg, _)) in cat_meta.iter().enumerate() {
			let cy = body_top + ci as f32 * (cat_h + cat_gap);
			let cr = area(rail_x, cy, rail_w, cat_h);
			let is_active = ci == active_cat;
			let (tot_b, cnt, sel_b) = cat_totals[ci];
			let act = Action::InsightsTab(ci);
			self.hits.push((cr, act));
			let hot = self.hover == Some(act);

			if is_active || hot {
				c.rect(cr, 5., if is_active { p.sel } else { p.bg }, 0.);
			}
			if is_active || sel_b > 0 {
				c.rect(
					area(cr.x + 2., cr.y + 7., 3., cr.h - 14.),
					1.5,
					if sel_b > 0 && !is_active { p.mint } else { p.accent },
					0.,
				);
				if tier >= 2 && is_active {
					draw_four_point_star(c, cr.x + 10., cr.y + 15., 3.4, 1.0, p.star, 0.90);
				}
			}
			text(
				c,
				cr.x + if tier >= 2 && is_active { 18. } else { 11. },
				cr.y + 6.,
				cr.w - if tier >= 2 && is_active { 93. } else { 86. },
				12.,
				if cnt == 0 { p.dim } else { p.ink },
				i18n::msg(title_msg),
				0.,
			);
			text(
				c,
				cr.right() - 74.,
				cr.y + 6.,
				66.,
				12.,
				if sel_b > 0 {
					p.mint
				} else if tot_b > 0 {
					p.accent
				} else {
					p.dim
				},
				if cnt > 0 { size(tot_b) } else { "0 B".into() },
				1.,
			);
			if cat_h >= 40. {
				let sub_line = if sel_b > 0 {
					i18n::fmt(Msg::CatSelectedFmt, &[("size", &size(sel_b))])
				} else if ci == 0 && cnt == 0 {
					i18n::msg(Msg::ItemRecycleEmptyNow).to_owned()
				} else if i18n::is_ja() {
					format!("{cnt} 件")
				} else {
					format!("{cnt} item(s)")
				};
				text(
					c,
					cr.x + 11.,
					cr.y + 27.,
					cr.w - 18.,
					10.5,
					if sel_b > 0 || (ci == 0 && cnt == 0) { p.mint } else { p.dim },
					sub_line,
					0.,
				);
			}
		}

		// ── Center Insight List Header + Flat Equal-Height Rows (`40px`) ──
		let (hdr_msg, desc_msg) = cat_meta[active_cat];
		let (cat_bytes, cat_cnt, _) = cat_totals[active_cat];
		let mut hdr_right = list_x + list_w;
		if self.job.is_none() && cat_cnt > 0 {
			match active_cat {
				1 | 2 => {
					let bw = 186.;
					hdr_right -= bw;
					draw_button(
						self,
						c,
						area(hdr_right, body_top + 2., bw, 28.),
						Action::BulkSelectCategory(0),
						i18n::msg(Msg::BulkCheckCategory),
						false,
						p,
					);
					hdr_right -= 6.;
				}
				3 => {
					let bw_inc = 106.;
					hdr_right -= bw_inc;
					draw_button(
						self,
						c,
						area(hdr_right, body_top + 2., bw_inc, 28.),
						Action::BulkSelectCategory(2),
						i18n::msg(Msg::BulkCheckIncremental),
						false,
						p,
					);
					hdr_right -= 6.;
					if list_w >= 450. {
						let cold_bytes = d.ecosystem.regenerable_cold_bytes;
						let idle_lbl = i18n::fmt(Msg::BulkCheckIdle30dFmt, &[("size", &size(cold_bytes))]);
						let bw_idle = 208.;
						hdr_right -= bw_idle;
						draw_button(
							self,
							c,
							area(hdr_right, body_top + 2., bw_idle, 28.),
							Action::BulkSelectCategory(1),
							&idle_lbl,
							false,
							p,
						);
						hdr_right -= 6.;
					}
				}
				_ => {}
			}
		}
		text(
			c,
			list_x + 4.,
			body_top + 4.,
			(hdr_right - list_x - 8.).max(100.),
			13.5,
			p.ink,
			format!("{}  ·  {}", i18n::msg(hdr_msg), size(cat_bytes)),
			0.,
		);
		text(
			c,
			list_x + 4.,
			body_top + 31.,
			(list_w - 8.).max(100.),
			11.,
			p.dim,
			i18n::msg(desc_msg),
			0.,
		);
		c.rect(area(list_x, body_top + 52., list_w, 1.), 0., p.edge, 0.);

		let mut rows: Vec<SmartRow> = Vec::new();
		for (ins_idx, ins) in d.insights.iter().enumerate() {
			if insight_category_index(ins) == active_cat {
				rows.push(SmartRow::Insight(ins_idx));
			}
		}
		let dormant_steam: Vec<SteamGameAdvice> = if active_cat == 6 {
			self.ensure_steam_games()
				.iter()
				.filter(|g| matches!(g.state, SteamPlayState::Dormant { .. }))
				.cloned()
				.collect()
		} else {
			Vec::new()
		};
		for s_idx in 0..dormant_steam.len() {
			rows.push(SmartRow::Steam(s_idx));
		}

		// Ensure a valid insight is selected in the current category so the Right Inspector feels alive
		let active_ins_idx = self
			.selected_insight
			.filter(|&idx| d.insights.get(idx).is_some_and(|i| insight_category_index(i) == active_cat))
			.or_else(|| {
				rows.iter().find_map(|r| match r {
					SmartRow::Insight(i) => Some(*i),
					SmartRow::Steam(_) => None,
				})
			});

		let list_y = body_top + 54.;
		let list_bottom = panel.bottom() - 8.;
		let row_h = 40.;
		let max_vis = ((list_bottom - list_y) / row_h).floor().max(1.) as usize;

		if rows.is_empty() {
			let empty_msg = if active_cat == 0 {
				i18n::msg(Msg::ItemRecycleEmptyNow)
			} else {
				i18n::msg(Msg::CatEmpty)
			};
			text(
				c,
				list_x + 10.,
				list_y + 16.,
				list_w - 20.,
				13.,
				if active_cat == 0 { p.mint } else { p.dim },
				empty_msg,
				0.,
			);
		} else {
			let start = offset.min(rows.len().saturating_sub(max_vis));
			for (slot, row) in rows.into_iter().skip(start).take(max_vis).enumerate() {
				let y = list_y + slot as f32 * row_h;
				match row {
					SmartRow::Insight(ins_idx) => {
						let ins = &d.insights[ins_idx];
						let rr = area(list_x, y, list_w, row_h);
						let is_sel = active_ins_idx == Some(ins_idx);
						let targets = Self::insight_effective_targets(&d, ins);
						let is_recycle = ins.kind == InsightKind::SystemRecycleBin;
						let recycle_empty = is_recycle && self.live_recycle_bytes().is_some_and(|b| b < (16 << 20));
						let is_cleaned = recycle_empty || (!targets.is_empty() && targets.iter().all(|&n| self.is_node_cleaned(n)));
						let checked_cnt = targets
							.iter()
							.filter(|&&n| !self.is_node_cleaned(n) && self.is_node_staged(n))
							.count();
						let live_targets = targets.iter().filter(|&&n| !self.is_node_cleaned(n)).count();
						let is_staged = !is_cleaned && live_targets > 0 && checked_cnt == live_targets;
						let mut branch_b = 0_u64;
						if !is_cleaned {
							for &tn in &targets {
								if self.is_node_staged(tn) {
									branch_b = branch_b.saturating_add(d.t.allocated_bytes[tn.0 as usize]);
								} else {
									branch_b = branch_b.saturating_add(self.basket_branch_bytes_for(tn));
								}
							}
						}
						let is_partial = !is_staged && (checked_cnt > 0 || branch_b > 0);
						let is_vhdx_slack = ins.rule_id == "system.vhdx_slack" || ins.node.is_some_and(|n| Self::is_vhdx_slack_node(&d, n));
						let can_check = !is_cleaned
							&& !is_recycle
							&& (is_vhdx_slack || (ins.tier != TrustTier::ExternalToolHandoff && ins.reclaimable_bytes > 0))
							&& targets.iter().any(|&n| self.capabilities(&d, n).can_stage_delete);

						let hot = self.hover == Some(Action::SelectInsight(ins_idx));
						if is_sel || is_staged || is_partial {
							c.rect(rr, 0., p.sel, 0.);
							c.rect(
								area(rr.x, rr.y + 6., 3., rr.h - 12.),
								1.5,
								if is_staged || is_partial { p.mint } else { p.accent },
								0.,
							);
						} else if hot {
							c.rect(rr, 0., p.bg, 0.);
						}
						c.rect(area(rr.x, rr.bottom() - 1., rr.w, 1.), 0., p.edge, 0.);

						let mut title_x = rr.x + 12.;
						if can_check || is_staged || is_partial {
							draw_checkbox(
								self,
								c,
								area(rr.x + 4., rr.y + 6., 28., 28.),
								area(rr.x + 9., rr.y + 11., 18., 18.),
								Action::ToggleCheckInsight(ins_idx),
								is_staged,
								is_partial,
								p,
							);
							title_x = rr.x + 34.;
						}
						self.hits.push((
							area(title_x, rr.y, (rr.right() - title_x).max(40.), rr.h),
							Action::SelectInsight(ins_idx),
						));

						let disp_bytes = if is_recycle {
							self.live_recycle_bytes().unwrap_or(ins.allocated_bytes)
						} else if is_partial && branch_b > 0 {
							branch_b
						} else if ins.reclaimable_bytes > 0 {
							ins.reclaimable_bytes
						} else {
							ins.allocated_bytes
						};
						let size_lbl = if is_cleaned {
							if is_recycle {
								"0 B".to_owned()
							} else {
								i18n::msg(Msg::ItemCleanedBadge).to_owned()
							}
						} else {
							size(disp_bytes)
						};
						text(
							c,
							rr.right() - 92.,
							rr.y + 10.,
							84.,
							12.5,
							if is_cleaned {
								if is_recycle { p.mint } else { p.dim }
							} else if is_staged || is_partial {
								p.mint
							} else {
								p.accent
							},
							size_lbl,
							1.,
						);
						let title = if is_recycle && is_cleaned {
							i18n::msg(Msg::ItemRecycleEmptyNow).to_owned()
						} else {
							clean_human_title(active_cat, &ins.factual_title)
						};
						text(
							c,
							title_x,
							rr.y + 10.,
							(rr.right() - title_x - 98.).max(40.),
							12.5,
							if is_cleaned {
								if is_recycle { p.mint } else { p.dim }
							} else if is_sel {
								p.accent
							} else {
								p.ink
							},
							title,
							0.,
						);
					}
					SmartRow::Steam(s_idx) => {
						let g = &dormant_steam[s_idx];
						let rr = area(list_x, y, list_w, row_h);
						c.rect(area(rr.x, rr.bottom() - 1., rr.w, 1.), 0., p.edge, 0.);
						let days = match g.state {
							SteamPlayState::Dormant { days_since_played } => days_since_played,
							_ => 0,
						};
						if self.job.is_none() {
							draw_button(
								self,
								c,
								area(rr.right() - 92., rr.y + 6., 84., 28.),
								Action::OpenSteam,
								"Steam ↗",
								false,
								p,
							);
						}
						text(c, rr.right() - 184., rr.y + 10., 84., 12., p.accent, size(g.size_on_disk_bytes), 1.);
						text(
							c,
							rr.x + 12.,
							rr.y + 10.,
							(rr.w - 204.).max(40.),
							12.5,
							p.ink,
							format!("Steam: {} ({days}d)", g.name),
							0.,
						);
					}
				}
			}
		}

		// ── Right Detail Inspector (Always Visible — Zero-Modal Decisions!) ──
		let dx = detail_x + 8.;
		let dw = (detail_w - 16.).max(240.);
		let dy = body_top + 4.;
		let d_bottom = panel.bottom() - 12.;

		let Some(ins_idx) = active_ins_idx else {
			text(c, dx, dy + 14., dw, 12.5, p.dim, i18n::msg(Msg::DetailSelectPrompt), 0.);
			return;
		};
		let ins = d.insights[ins_idx].clone();
		let nid_opt = ins.node;
		let targets = Self::insight_effective_targets(&d, &ins);
		let is_recycle = ins.kind == InsightKind::SystemRecycleBin;
		let recycle_empty = is_recycle && self.live_recycle_bytes().is_some_and(|b| b < (16 << 20));
		let is_cleaned = recycle_empty || (!targets.is_empty() && targets.iter().all(|&n| self.is_node_cleaned(n)));
		let is_vhdx_slack = ins.rule_id == "system.vhdx_slack" || nid_opt.is_some_and(|n| Self::is_vhdx_slack_node(&d, n));
		let checked_cnt = targets
			.iter()
			.filter(|&&n| !self.is_node_cleaned(n) && self.is_node_staged(n))
			.count();
		let live_targets = targets.iter().filter(|&&n| !self.is_node_cleaned(n)).count();
		let is_staged = !is_cleaned && live_targets > 0 && checked_cnt == live_targets;
		let can_check = !is_cleaned
			&& !is_recycle
			&& (is_vhdx_slack || (ins.tier != TrustTier::ExternalToolHandoff && ins.reclaimable_bytes > 0))
			&& targets.iter().any(|&n| self.capabilities(&d, n).can_stage_delete);

		// Reserve bottom action strip inside inspector
		let cta_y = d_bottom - 76.;

		let mut cy = dy;
		let head_title = if is_recycle && is_cleaned {
			i18n::msg(Msg::ItemRecycleEmptyNow).to_owned()
		} else {
			clean_human_title(active_cat, &ins.factual_title)
		};
		if let Ok(run) = c.prepare(&head_title, 14., 21., Mode::Wrap(dw)) {
			c.text(
				area(dx, cy, dw, 42.),
				&run,
				if is_cleaned && is_recycle { p.mint } else { p.ink },
				0.,
			);
			let lines = run.plan().lines().count().clamp(1, 2);
			cy += lines as f32 * 20. + 2.;
		}
		let eff_b = if is_recycle {
			self.live_recycle_bytes().unwrap_or(ins.allocated_bytes)
		} else if ins.reclaimable_bytes > 0 {
			ins.reclaimable_bytes
		} else {
			ins.allocated_bytes
		};
		text(
			c,
			dx,
			cy,
			dw,
			16.,
			if is_cleaned {
				p.dim
			} else if is_staged {
				p.mint
			} else {
				p.accent
			},
			size(eff_b),
			0.,
		);
		cy += 24.;

		let disp_path = fit_path_middle(c, &ins.path, 11.5, dw);
		text(c, dx, cy, dw, 11.5, p.blue, disp_path, 0.);
		cy += 26.;

		text(c, dx, cy, dw, 11., p.dim, i18n::msg(Msg::DetailWhyHeading), 0.);
		cy += 18.;
		let why_txt = if is_recycle && is_cleaned {
			i18n::msg(Msg::ItemRecycleEmptyDesc)
		} else {
			clean_human_subtitle(&ins.suggested_action)
		};
		if let Ok(run) = c.prepare(why_txt, 11.5, 17., Mode::Wrap(dw)) {
			let lines = run.plan().lines().count().clamp(1, 3);
			c.text(area(dx, cy, dw, lines as f32 * 17. + 2.), &run, p.ink, 0.);
			cy += lines as f32 * 17. + 12.;
		}
		c.rect(area(dx, cy - 4., dw, 1.), 0., p.edge, 0.);

		// ── Zero-Modal Rust `target/` 3-Level Picker OR Inline Contents List ──
		let inline_avail_h = (cta_y - cy - 6.).max(0.);
		if ins.kind == InsightKind::RustTargetSurgical
			&& let Some(nid) = nid_opt
			&& self.capabilities(&d, nid).can_pick_rust_scope
			&& inline_avail_h >= 147.
		{
			text(c, dx, cy + 2., dw, 11., p.accent, i18n::msg(Msg::DetailRustLevelsHeading), 0.);
			cy += 20.;
			let plan = analyze_rust_target_trim(&d.t, nid, now, 7);
			let choice = self.rust_scope(nid, &plan);

			let old = self.old_build_bytes(nid);
			let s0 = old.unwrap_or(0);
			let s1 = plan.incremental_only_bytes.saturating_add(s0);
			let s2 = plan.intermediate_bytes.max(s1);
			let s3 = plan.full_clean_bytes.max(s2);
			let segs = [s0, s1.saturating_sub(s0), s2.saturating_sub(s1), s3.saturating_sub(s2)];
			let grid = PixelGrid::new(c.geometry().2);
			let raw_bar = area(dx, cy, dw, 16.);
			let bar = grid.map_or(raw_bar, |g| g.snap(raw_bar));
			c.rect(bar, 5., p.bg, 0.);
			let denom = s3.max(1) as f32;
			let mut active_segs = Vec::new();
			for (si, &sb) in segs.iter().enumerate() {
				if sb > 0 {
					active_segs.push((si, sb));
				}
			}
			let mut seg_bounds = Vec::with_capacity(active_segs.len());
			let mut bx = bar.x;
			let last_pos = active_segs.len().saturating_sub(1);
			for (pos, &(si, sb)) in active_segs.iter().enumerate() {
				let sw = if pos == last_pos {
					(bar.right() - bx).max(0.)
				} else {
					(bar.w * (sb as f32 / denom)).clamp(8., (bar.right() - bx).max(8.))
				};
				let seg_raw = area(bx, bar.y + 1., sw, bar.h - 2.);
				let seg_r = grid.map_or(seg_raw, |g| g.snap(seg_raw));
				seg_bounds.push((si, seg_r));
				bx = seg_r.right();
			}
			if tier >= 2
				&& let Some(&(_, last_inc)) = seg_bounds.iter().rfind(|&&(si, _)| si <= choice)
			{
				let inc_span = area(bar.x, bar.y + 1., (last_inc.right() - bar.x).max(2.), bar.h - 2.);
				c.glow_radii(
					inc_span,
					[5.; 4],
					if tier >= 3 { 5. } else { 3. },
					p.accent,
					if eff_theme == 2 { 0.14 } else { 0.24 },
				);
			}
			for (pos, &(si, seg_r)) in seg_bounds.iter().enumerate() {
				if seg_r.w <= 1. {
					continue;
				}
				if tier <= 1 {
					c.rect(
						area(seg_r.x, seg_r.y, (seg_r.w - 1.).max(1.), seg_r.h),
						3.,
						if si <= choice { p.accent } else { p.sel },
						0.,
					);
					continue;
				}
				let radii = if seg_bounds.len() == 1 {
					[5.; 4]
				} else if pos == 0 {
					[5., 0., 0., 5.]
				} else if pos == last_pos {
					[0., 5., 5., 0.]
				} else {
					[0.; 4]
				};
				if si <= choice {
					let hi = mix_rgb(p.accent, 0x00ff_ffff, 0.15);
					c.rect_radii_gradient(seg_r, radii, hi, p.accent, 0., 1.);
				} else {
					c.rect_radii_alpha(seg_r, radii, p.sel, 1., 0.);
				}
				if pos > 0 {
					c.rect(area(seg_r.x, seg_r.y, 1., seg_r.h), 0., p.bg, 0.);
				}
			}
			cy += 22.;

			let lvls = [
				(i18n::msg(Msg::P1LvlOldTitle), s0, s0 > 0),
				(i18n::msg(Msg::P1Lvl1Title), s1, s1 > 0),
				(i18n::msg(Msg::P1Lvl2Title), s2, s2 > 0),
				(i18n::msg(Msg::P1Lvl3Title), s3, true),
			];
			for (li, (lbl, cb, enabled)) in lvls.into_iter().enumerate() {
				let rr = area(dx, cy, dw, 25.);
				let active = choice == li;
				if enabled && self.job.is_none() {
					self.hits.push((rr, Action::PickInsightScope(nid, li)));
				}
				if active {
					c.rect(rr, 5., p.sel, 0.);
				}
				let dot = if active { "◉" } else { "○" };
				text(
					c,
					rr.x + 6.,
					rr.y + 4.,
					rr.w - 86.,
					11.5,
					if !enabled {
						p.dim
					} else if active {
						p.accent
					} else {
						p.ink
					},
					format!("{dot}  {lbl}"),
					0.,
				);
				text(
					c,
					rr.right() - 78.,
					rr.y + 4.,
					72.,
					11.5,
					if active { p.accent } else { p.dim },
					if li == 0 && old.is_none() {
						i18n::msg(Msg::OldBuildsSearching).to_owned()
					} else {
						size(cb)
					},
					1.,
				);
				cy += 27.;
			}
			let picked_b = match choice {
				0 => s0,
				1 => s1,
				2 => s2,
				_ => s3,
			};
			let kept_b = s3.saturating_sub(picked_b);
			let leg = i18n::fmt(Msg::P1BarLegendFmt, &[("clean", &size(picked_b)), ("kept", &size(kept_b))]);
			text(c, dx, cy + 2., dw, 10.5, p.blue, leg, 0.);
			if self.job.is_none() {
				let btn_lbl = i18n::fmt(Msg::DetailApplyScopeBtnFmt, &[("size", &size(picked_b))]);
				draw_mint_cta(self, c, area(dx, cta_y, dw, 36.), Action::ApplyInsightScope(nid), &btn_lbl, p);
			}
		} else {
			// Inline scrollable contents checklist (Downloads bundles, folders, caches)
			let children = Self::insight_inline_children(&d, &ins);
			if !children.is_empty() && inline_avail_h >= 60. {
				let hdr_c = i18n::fmt(Msg::DetailContentsHeadingFmt, &[("n", &children.len().to_string())]);
				text(c, dx, cy + 4., dw, 11., p.dim, hdr_c, 0.);
				cy += 22.;
				let c_row_h = 30.;
				let max_c = (((cta_y - cy - 4.) / c_row_h).floor() as usize).max(1);
				let start_c = self.insight_detail_scroll.min(children.len().saturating_sub(max_c));
				for child_id in children.into_iter().skip(start_c).take(max_c) {
					let j = child_id.0 as usize;
					let caps_c = self.capabilities(&d, child_id);
					let rr = area(dx, cy, dw, c_row_h);
					if caps_c.is_staged {
						c.rect(rr, 4., p.sel, 0.);
					}
					c.rect(area(rr.x, rr.bottom() - 1., rr.w, 1.), 0., p.edge, 0.);
					let mut nx = rr.x + 6.;
					if (caps_c.can_stage_delete || caps_c.is_staged) && !caps_c.is_cleaned {
						draw_checkbox(
							self,
							c,
							area(rr.x, rr.y + 2., 24., 26.),
							area(rr.x + 3., rr.y + 6., 16., 16.),
							Action::ToggleCheck(child_id),
							caps_c.is_staged,
							caps_c.is_partial,
							p,
						);
						nx = rr.x + 26.;
					}
					let r_btn_w = if caps_c.can_open_in_os && self.job.is_none() { 48. } else { 0. };
					if r_btn_w > 0. {
						draw_button(
							self,
							c,
							area(rr.right() - r_btn_w, rr.y + 4., r_btn_w, 22.),
							Action::RevealNodeOs(child_id),
							"↗",
							false,
							p,
						);
					}
					let sz_x = rr.right() - r_btn_w - 72.;
					text(
						c,
						sz_x,
						rr.y + 6.,
						68.,
						11.,
						if caps_c.is_staged { p.mint } else { p.accent },
						size(d.t.allocated_bytes[j]),
						1.,
					);
					let fn_disp = fit_path_middle(c, d.name(child_id), 11.5, (sz_x - nx - 4.).max(40.));
					text(
						c,
						nx,
						rr.y + 6.,
						(sz_x - nx - 4.).max(40.),
						11.5,
						if caps_c.is_cleaned {
							p.dim
						} else if caps_c.is_staged {
							p.mint
						} else {
							p.ink
						},
						fn_disp,
						0.,
					);
					cy += c_row_h;
				}
			}

			// Single Primary Action Button in Right Inspector
			if !is_cleaned && self.job.is_none() {
				if is_recycle {
					let lbl = i18n::fmt(Msg::BulkEmptyRecycleFmt, &[("size", &size(eff_b))]);
					draw_mint_cta(self, c, area(dx, cta_y, dw, 36.), Action::AskEmptyRecycleBin, &lbl, p);
				} else if is_vhdx_slack && let Some(nid) = nid_opt {
					let lbl = i18n::fmt(Msg::ItemCompactVhdxFmt, &[("size", &size(eff_b))]);
					draw_mint_cta(self, c, area(dx, cta_y, dw, 36.), Action::AskCompactVhdx(nid), &lbl, p);
				} else if can_check || is_staged {
					let lbl = if is_staged {
						i18n::msg(Msg::DetailRemoveBasketBtn)
					} else {
						i18n::msg(Msg::DetailAddBasketBtn)
					};
					if is_staged {
						draw_button(
							self,
							c,
							area(dx, cta_y, dw, 36.),
							Action::ToggleCheckInsight(ins_idx),
							lbl,
							false,
							p,
						);
					} else {
						draw_mint_cta(self, c, area(dx, cta_y, dw, 36.), Action::ToggleCheckInsight(ins_idx), lbl, p);
					}
				} else if ins.tier == TrustTier::ExternalToolHandoff {
					if ins.rule_id.starts_with("system.windows_") && cfg!(windows) {
						draw_button(
							self,
							c,
							area(dx, cta_y, dw, 36.),
							Action::OpenWindowsStorageSettings,
							i18n::msg(Msg::BulkWinStorageBtn),
							true,
							p,
						);
					} else if ins.rule_id == "system.hiberfil" {
						draw_button(
							self,
							c,
							area(dx, cta_y, dw, 36.),
							Action::CopyHiberfilOffCmd,
							i18n::msg(Msg::ItemHiberfilBtn),
							false,
							p,
						);
					}
				}
			}
		}

		// Quiet Secondary Row below Primary CTA
		if self.job.is_none() {
			let sec_y = cta_y + 42.;
			let mut sx = dx;
			if let Some(nid) = nid_opt {
				draw_button(
					self,
					c,
					area(sx, sec_y, 78., 30.),
					Action::JumpToNode(nid),
					i18n::msg(Msg::ItemOpenInMap),
					false,
					p,
				);
				sx += 84.;
				if is_vhdx_slack {
					draw_button(
						self,
						c,
						area(sx, sec_y, 92., 30.),
						Action::CopyVhdxCompactCmd(nid),
						i18n::msg(Msg::InspVhdxCompactCmd),
						false,
						p,
					);
				} else if ins.tier == TrustTier::HumanReviewTray && can_check {
					draw_button(
						self,
						c,
						area(sx, sec_y, 118., 30.),
						Action::StageArchiveInsight(ins_idx),
						i18n::msg(Msg::ItemMoveDriveBtn),
						false,
						p,
					);
				} else if d.t.is_virtual_guest_node(nid) {
					draw_button(
						self,
						c,
						area(sx, sec_y, 108., 30.),
						Action::CopyWslInspectCmd(nid),
						i18n::msg(Msg::InspWslCopyCmd),
						false,
						p,
					);
				}
			}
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

		let hero = area(panel.x + 14., panel.y + 12., panel.w - 28., 78.);
		let hero_radii = if tier >= 3 { [6., 24., 6., 6.] } else { [8.; 4] };
		draw_glass_surface(c, hero, hero_radii, tier, true, eff_theme, p);
		if tier >= 2 && ready_bytes > 0 {
			let aura_a = if eff_theme == 2 { 0.10 } else { 0.16 };
			let _ = c.clipped(hero, |cv| {
				cv.radial_gradient(hero.x + 140., hero.y + 38., 250., 76., p.mint, aura_a, p.panel, 0.);
			});
		}

		let title = i18n::fmt(
			Msg::ConfirmTitleFmt,
			&[("n", &plan.items.len().to_string()), ("size", &size(ready_bytes))],
		);
		text(c, hero.x + 16., hero.y + 7., hero.w - 96., 14., p.ink, title, 0.);

		if plan.items.is_empty() {
			// Nothing is planned, so there is no before and after.
		} else if vol_total > 0 {
			let gain = if direct_delete {
				ready_bytes
			} else {
				plan.executable_immediate_freed_bytes
			};
			let free_after = free_now.saturating_add(gain).min(vol_total);
			let trash_line = i18n::fmt(Msg::BasketHeroTrashFmt, &[("size", &size(plan.executable_trash_bytes))]);
			let ba_line = i18n::fmt(
				Msg::BasketHeroBeforeAfterFmt,
				&[("free", &size(free_now)), ("after", &size(free_after)), ("gain", &size(gain))],
			);
			let ba_line = if direct_delete || plan.executable_trash_bytes == 0 {
				ba_line
			} else if gain == 0 {
				trash_line
			} else {
				format!("{ba_line}   ·   {trash_line}")
			};
			text(c, hero.x + 16., hero.y + 30., hero.w - 96., 13.5, p.mint, ba_line, 0.);

			let grid = PixelGrid::new(c.geometry().2);
			let raw_gauge = area(hero.x + 16., hero.y + 56., hero.w - 32., 12.);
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
						if eff_theme == 2 { 0.16 } else { 0.28 },
					);
					c.rect_radii_gradient(gain_r, radii, p.mint, mix_rgb(p.mint, 0x00ff_ffff, 0.22), 0., 1.);
				}
			}
		} else {
			let ba_line = i18n::fmt(
				Msg::BasketHeroNoVolFmt,
				&[("gain", &size(ready_bytes)), ("n", &plan.items.len().to_string())],
			);
			text(c, hero.x + 16., hero.y + 36., hero.w - 32., 14.5, p.mint, ba_line, 0.);
		}

		let mut cur_y = hero.bottom() + 10.;

		// ── Honest ExecutionReport Banner (shown after any run until dismissed!) ──
		if let Some(rep) = self.last_report.clone() {
			let has_fail = rep.failed_count > 0;
			let banner_col = if has_fail { p.rose } else { p.mint };
			let has_err_line = rep.first_error.is_some();
			let banner_h = if has_err_line { 72. } else { 54. };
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

			let headline = if rep.ok_count > 0 && rep.held_bytes + rep.trash_bytes > 0 {
				i18n::fmt(
					Msg::ReportTrashFmt,
					&[
						("ok", &rep.ok_count.to_string()),
						("held", &size(rep.held_bytes.saturating_add(rep.trash_bytes))),
						("freed", &size(rep.freed_bytes)),
						("fail", &rep.failed_count.to_string()),
					],
				)
			} else if rep.ok_count > 0 && rep.failed_count == 0 {
				i18n::fmt(
					Msg::ReportAllOkFmt,
					&[("ok", &rep.ok_count.to_string()), ("freed", &size(rep.freed_bytes))],
				)
			} else if rep.ok_count > 0 {
				i18n::fmt(
					Msg::ReportPartialFmt,
					&[
						("ok", &rep.ok_count.to_string()),
						("freed", &size(rep.freed_bytes)),
						("fail", &rep.failed_count.to_string()),
					],
				)
			} else {
				i18n::fmt(Msg::ReportFailedFmt, &[("fail", &rep.failed_count.to_string())])
			};
			text(c, banner.x + 14., banner.y + 6., banner.w - 420., 13., banner_col, headline, 0.);

			let mut deltas = Vec::new();
			if let (Some(fb), Some(fa)) = (rep.free_before, rep.free_after) {
				deltas.push(i18n::fmt(Msg::ReportFreeDeltaFmt, &[("before", &size(fb)), ("after", &size(fa))]));
			}
			if let (Some(vb), Some(va)) = (rep.vhdx_before, rep.vhdx_after) {
				deltas.push(i18n::fmt(Msg::ReportVhdxDeltaFmt, &[("before", &size(vb)), ("after", &size(va))]));
			}
			if !deltas.is_empty() {
				text(
					c,
					banner.x + 14.,
					banner.y + 27.,
					banner.w - 420.,
					11.5,
					p.ink,
					deltas.join("   ·   "),
					0.,
				);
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
			let arch_txt = match &self.archive_dest {
				Some(dst) => i18n::fmt(Msg::D2ArchiveBarFmt, &[("path", &dst.display().to_string())]),
				None => i18n::msg(Msg::D2ArchiveNone).to_owned(),
			};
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
		if idle {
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
		let row_h = 54.;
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
				i18n::fmt(Msg::CustodyAllItemsFmt, &[("n", &self.custody.len().to_string())]),
				self.custody_total_bytes(),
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
			} else if entry.ok_count > 0 {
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
				if entry.freed_bytes == 0 && entry.held_bytes > 0 {
					i18n::fmt(Msg::HistHeldFmt, &[("size", &size(entry.held_bytes))])
				} else {
					format!("+{}", size(entry.freed_bytes))
				},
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
			format!(
				"+{}  (OK {}  /  Fail {})",
				size(entry.freed_bytes),
				entry.ok_count,
				entry.failed_count
			),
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

		// Visual Richness Tier (3 choices: Simple / Standard / Rich)
		text(c, col_x, y, 200., 13., p.ink, i18n::msg(Msg::SetTierHeading), 0.);
		for (slot, (tier_id, lbl)) in [
			(1_u8, i18n::msg(Msg::SetTierSimple)),
			(2_u8, i18n::msg(Msg::SetTierMiddle)),
			(3_u8, i18n::msg(Msg::SetTierRich)),
		]
		.into_iter()
		.enumerate()
		{
			draw_button(
				self,
				c,
				area(col_x + 216. + slot as f32 * 156., y - 4., 148., 30.),
				Action::SetVisualTier(tier_id),
				lbl,
				self.visual_tier == tier_id,
				p,
			);
		}
		y += 35.;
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
		if caps.can_empty_recycle_bin {
			items.push((Action::AskEmptyRecycleBin, i18n::msg(Msg::CtxEmptyBin), true));
		}
		if caps.can_compact_vhdx_now {
			items.push((Action::AskCompactVhdx(cm.node), i18n::msg(Msg::CtxCompactVhdx), true));
		}
		if caps.is_staged || caps.is_partial {
			items.push((Action::ToggleCheck(cm.node), i18n::msg(Msg::CtxRemoveBasket), false));
		} else if caps.can_stage_delete {
			items.push((Action::ToggleCheck(cm.node), i18n::msg(Msg::CtxAddBasket), true));
		}
		if caps.can_stage_archive {
			items.push((Action::StageArchive(cm.node), i18n::msg(Msg::CtxMoveDrive), false));
		}
		if d.dir(cm.node) || d.is_unexpanded_vhdx(cm.node) {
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
		let item_h = 30.;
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

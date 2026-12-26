//! **U.N. Storage** v1.0 Desktop Renderer (`draw.rs`):
//! - **Calm Global Header (`y = 0 .. 50`)**:
//!   Brand + Connected 3-Step Flow (`① ディスク` › `② 減らす` › `③ バスケット (+XX GiB)`)
//!   + Quiet Right Utility Group (`対象切替`, `検索`, `記録`, `設定`).
//! - **Flat, Airy Row Hierarchy**:
//!   Replaces nested rounded "wireframe cage" borders with whitespace, crisp `1px` hairline dividers,
//!   thin `3px` active/staged accent bars, and right-aligned tabular sizes.
//! - **Single-Source Capability Guards**:
//!   Checkboxes, padlock icons, and inline actions strictly read `capabilities::evaluate_node_capabilities`.
//! - **Direct Manipulation**:
//!   Draggable tree/table splitter (`Action::DragSplit`) and floating right-click context menu.

use super::super::i18n::{self, Msg};
use super::*;
use unstorage_core::{CacheTemperature, ClassificationEvidence, ReclaimCategory, friendly_display_path};
use unuit_canvas::{PixelGrid, Prepared, Rgb, mix_rgb};
use unuit_ui::Part;

pub(super) const TOP: f32 = 130.;
pub(super) const ROW: f32 = 30.;

#[derive(Clone, Copy)]
pub(super) struct Palette {
	pub bg: u32,
	pub panel: u32,
	pub raised: u32,
	pub ink: u32,
	pub dim: u32,
	pub accent: u32,
	pub on: u32,
	pub sel: u32,
	pub edge: u32,
	pub edge_hi: u32,
	pub hairline: u32,
	pub hatch: u32,
	pub star: u32,
	pub glow_a: u32,
	pub glow_b: u32,
	pub glow_c: u32,
	pub glow_strength: u8,
	pub panel_alpha: u8,
	pub gk_socket: u32,
	pub gk_top: u32,
	pub gk_bot: u32,
	pub gk_spec: u32,
	pub gk_bevel: u32,
	pub gk_tick: u32,
	pub gk_ink: u32,
	pub blue: u32,
	pub rose: u32,
	pub mint: u32,
}

impl Palette {
	pub const fn for_theme(theme: usize) -> Self {
		match theme {
			// Twilight plum
			1 => Self {
				bg: 0x0021_1831,
				panel: 0x002a_2040,
				raised: 0x0035_2950,
				ink: 0x00ff_f3de,
				dim: 0x00dd_d0e6,
				accent: 0x00ff_ce46,
				on: 0x0028_1622,
				sel: 0x0041_3264,
				edge: 0x005c_4a80,
				edge_hi: 0x00ca_b0ea,
				hairline: 0x00ea_c46d,
				hatch: 0x008b_74aa,
				star: 0x00ff_ce46,
				glow_a: 0x003b_6a9c,
				glow_b: 0x009c_4582,
				glow_c: 0x0076_5638,
				glow_strength: 72,
				panel_alpha: 194,
				gk_socket: 0x005e_2f24,
				gk_top: 0x00ff_ecb3,
				gk_bot: 0x00f4_ba58,
				gk_spec: 0x00ff_f8de,
				gk_bevel: 0x00c2_7728,
				gk_tick: 0x008a_4718,
				gk_ink: 0x0028_1622,
				blue: 0x00c3_adff,
				rose: 0x00ff_adbf,
				mint: 0x0076_ecc4,
			},
			// Pure daylight (zero purple cast)
			2 => Self {
				bg: 0x00fa_f3ea,
				panel: 0x00ff_fbf4,
				raised: 0x00f7_f2ea,
				ink: 0x0016_1b33,
				dim: 0x0053_506a,
				accent: 0x009e_5610,
				on: 0x00ff_fbf4,
				sel: 0x00f8_ebda,
				edge: 0x00d1_c3b0,
				edge_hi: 0x00ff_ffff,
				hairline: 0x00c4_8b47,
				hatch: 0x009c_a8b8,
				star: 0x009e_5610,
				glow_a: 0x00ff_d7a3,
				glow_b: 0x00bd_e0ff,
				glow_c: 0x00ff_e8c2,
				glow_strength: 86,
				panel_alpha: 200,
				gk_socket: 0x0069_3c11,
				gk_top: 0x00ff_eaa4,
				gk_bot: 0x00f2_b548,
				gk_spec: 0x00ff_f8de,
				gk_bevel: 0x007a_4a16,
				gk_tick: 0x008f_4c16,
				gk_ink: 0x0024_1409,
				blue: 0x003f_68a8,
				rose: 0x00a6_2c4d,
				mint: 0x0015_7a5e,
			},
			// Deep observatory dark
			_ => Self {
				bg: 0x000b_1020,
				panel: 0x0012_1a2e,
				raised: 0x0019_243e,
				ink: 0x00ff_f6e7,
				dim: 0x00c1_c5db,
				accent: 0x00ff_cf39,
				on: 0x001d_1216,
				sel: 0x001d_2b48,
				edge: 0x0031_4568,
				edge_hi: 0x0082_9ec9,
				hairline: 0x00d9_ad54,
				hatch: 0x0056_6b92,
				star: 0x00ff_cf39,
				glow_a: 0x0016_4d73,
				glow_b: 0x001f_3668,
				glow_c: 0x006b_4f1f,
				glow_strength: 54,
				panel_alpha: 194,
				gk_socket: 0x005e_3015,
				gk_top: 0x00ff_e8ac,
				gk_bot: 0x00f2_b54d,
				gk_spec: 0x00ff_f6d7,
				gk_bevel: 0x00b8_6d22,
				gk_tick: 0x008f_4c16,
				gk_ink: 0x001d_1216,
				blue: 0x009c_b9f2,
				rose: 0x00ff_8f8f,
				mint: 0x006e_e7c8,
			},
		}
	}
}

pub(super) fn draw_four_point_star(c: &mut Canvas<'_>, cx: f32, cy: f32, outer: f32, inner: f32, color: u32, alpha: f32) {
	let pts = [
		[cx, cy - outer],
		[cx + inner, cy - inner],
		[cx + outer, cy],
		[cx + inner, cy + inner],
		[cx, cy + outer],
		[cx - inner, cy + inner],
		[cx - outer, cy],
		[cx - inner, cy - inner],
	];
	c.polygon_alpha(&pts, color, alpha);
}

pub(super) fn paint_atmosphere_layer(c: &mut Canvas<'_>, w: f32, h: f32, tier: u8, p: Palette) {
	c.fill_bg(p.bg);
	if tier <= 1 {
		return;
	}
	let base_a = f32::from(p.glow_strength) / 255.;
	if tier == 2 {
		let a = base_a * 0.62;
		c.radial_gradient(w * 0.16, h * 0.18, w * 0.54, h * 0.50, p.glow_a, a, p.bg, 0.);
		c.radial_gradient(w * 0.86, h * 0.80, w * 0.52, h * 0.48, p.glow_b, a * 0.90, p.bg, 0.);
		return;
	}
	// Tier 3: seamless 3-point radial scatter with wide overlapping ellipses
	c.radial_gradient(w * 0.14, h * 0.16, w * 0.62, h * 0.56, p.glow_a, base_a * 1.15, p.bg, 0.);
	c.radial_gradient(w * 0.88, h * 0.22, w * 0.58, h * 0.52, p.glow_b, base_a * 1.05, p.bg, 0.);
	c.radial_gradient(w * 0.62, h * 0.88, w * 0.60, h * 0.54, p.glow_c, base_a * 0.95, p.bg, 0.);
}

pub(super) fn draw_glass_surface(c: &mut Canvas<'_>, r: Bounds, radii: [f32; 4], tier: u8, hero: bool, theme: usize, p: Palette) {
	if tier <= 1 {
		c.rect(r, radii[0], p.panel, 0.);
		c.rect(r, radii[0], p.edge, 1.);
		return;
	}
	let alpha = if tier == 2 { 0.94 } else { f32::from(p.panel_alpha) / 255. };
	c.rect_radii_alpha(r, radii, p.panel, alpha, 0.);
	// Only apply per-pixel 135-deg sheen gradient on focal Hero/Dock cards to keep giant container panels fast on CPU.
	if hero && tier >= 3 {
		let sheen_a = if theme == 2 { 0.16 } else { 0.085 };
		c.rect_radii_gradient(r, radii, p.edge_hi, p.panel, 135., sheen_a);
	}
	c.rect_radii_alpha(r, radii, p.edge, if tier >= 3 { 0.92 } else { 0.85 }, 1.);
	let spec_w = (r.w - radii[0] - radii[1] - 4.).max(8.);
	c.rect_radii_alpha(
		area(r.x + radii[0] + 2., r.y + 1., spec_w, 1.),
		[0.; 4],
		p.edge_hi,
		if tier >= 3 { 0.44 } else { 0.26 },
		0.,
	);
	if hero && tier >= 3 {
		// Left-top gold registration bar
		let bar_h = (r.h - 14.).clamp(14., 30.);
		c.rect_radii_alpha(area(r.x, r.y + 7., 3.5, bar_h), [2., 0., 0., 2.], p.hairline, 0.95, 0.);
		// Top-right rim 110-deg diagonal hatch & subtle double orbit ring + 4-point star
		let corner = area((r.right() - 78.).max(r.x), r.y + 1., 76., (r.h - 2.).min(34.));
		let _ = c.clipped(corner, |cv| {
			for i in 0..5 {
				let x0 = corner.right() - 12. - i as f32 * 8.;
				cv.line(x0, corner.y - 2., x0 - 9., corner.y + 24., 1., p.hatch, 0.30);
			}
			let cx = corner.right() - 18.;
			let cy = corner.y + 12.;
			cv.circle(cx, cy, 13., p.hairline, 0.20, 1.);
			cv.circle(cx, cy, 20., p.edge_hi, 0.16, 1.);
			draw_four_point_star(cv, cx - 10., cy - 4., 5.2, 1.5, p.star, 0.68);
		});
	}
}

pub(super) fn draw_scrim(c: &mut Canvas<'_>, w: f32, h: f32, theme: usize) {
	let px = [if theme == 2 { 0x001b_142e_u32 } else { 0x0006_0914_u32 }];
	if let Ok(rgb) = Rgb::new(&px, 1, 1, 1) {
		let _ = c.blit(rgb, area(0., 0., w, h), 174);
	}
}

pub(super) fn evidence_text(ev: ClassificationEvidence) -> &'static str {
	if i18n::is_ja() { ev.explanation_ja() } else { ev.explanation() }
}

pub(super) fn fit_path_middle(c: &mut Canvas<'_>, raw_path: &str, pt: f32, max_w: f32) -> String {
	let friendly = friendly_display_path(raw_path);
	if max_w <= 48. {
		return friendly;
	}
	let fits = |s: &str, canvas: &mut Canvas<'_>| -> bool {
		canvas
			.prepare(s, pt, pt + 8., Mode::Natural)
			.ok()
			.and_then(|r| Some(r.plan().lines().next()?.width() <= max_w))
			.unwrap_or(true)
	};
	if fits(&friendly, c) {
		return friendly;
	}
	let chars: Vec<char> = friendly.chars().collect();
	let n = chars.len();
	if n <= 12 {
		return friendly;
	}
	let sep_pos = chars
		.iter()
		.enumerate()
		.take(28.min(n / 2))
		.rfind(|&(_, &ch)| ch == '\\' || ch == '/' || ch == ']')
		.map_or(8.min(n / 3), |(idx, &ch)| if ch == ']' { (idx + 2).min(n / 2) } else { idx + 1 });
	let head: String = chars[..sep_pos.clamp(4, 26)].iter().collect();
	let max_tail = n.saturating_sub(head.chars().count() + 1);
	let mut lo = 4_usize.min(max_tail);
	let mut hi = max_tail;
	let mut best = format!("{head}…");
	while lo <= hi {
		let mid = usize::midpoint(lo, hi);
		let tail: String = chars[n - mid..].iter().collect();
		let cand = format!("{head}…{tail}");
		if fits(&cand, c) {
			best = cand;
			lo = mid + 1;
		} else {
			if mid == 0 {
				break;
			}
			hi = mid - 1;
		}
	}
	best
}

#[allow(clippy::too_many_arguments)]
pub(super) fn text(c: &mut Canvas<'_>, x: f32, y: f32, w: f32, pt: f32, color: u32, s: impl AsRef<str>, align: f32) {
	if w <= 2. {
		return;
	}
	if let Ok(r) = c.prepare(s.as_ref(), pt, pt + 8., Mode::End(w)) {
		let dx = if align > 0. {
			r.plan().lines().next().map_or(0., |l| (w - l.width()).max(0.) * align)
		} else {
			0.
		};
		c.text(area(x + dx, y, (w - dx).max(1.), pt + 8.), &r, color, 0.);
	}
}

pub(super) fn share(v: u64, total: u64) -> String {
	if total == 0 || v == 0 {
		"0%".into()
	} else {
		let p = v as f64 * 100. / total as f64;
		if p < 0.1 { "<0.1%".into() } else { format!("{p:.1}%") }
	}
}

pub(super) fn signed(v: i128) -> String {
	match v.cmp(&0) {
		std::cmp::Ordering::Greater => format!("+{}", size(v.unsigned_abs() as u64)),
		std::cmp::Ordering::Less => format!("-{}", size(v.unsigned_abs() as u64)),
		std::cmp::Ordering::Equal => "±0 B".into(),
	}
}

pub(super) fn folder(c: &mut Canvas<'_>, x: f32, y: f32, color: u32) {
	c.rect(area(x, y + 3., 18., 12.), 3., color, 0.);
	c.rect(area(x + 1., y + 1., 8., 4.), 2., color, 0.);
}

pub(super) fn disk_icon(c: &mut Canvas<'_>, x: f32, y: f32, color: u32) {
	c.rect(area(x, y + 1., 19., 14.), 4., color, 1.5);
	c.rect(area(x + 4., y + 6., 4., 4.), 2., color, 0.);
	c.rect(area(x + 10., y + 7., 6., 2.), 1., color, 0.);
}

pub(super) fn lock_icon(c: &mut Canvas<'_>, x: f32, y: f32, color: u32) {
	c.rect(area(x + 3., y + 1., 8., 7.), 3.5, color, 1.4);
	c.rect(area(x + 1., y + 6., 12., 9.), 2.5, color, 0.);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_checkbox(
	s: &mut State,
	c: &mut Canvas<'_>,
	hit_r: Bounds,
	box_r: Bounds,
	action: Action,
	checked: bool,
	partial: bool,
	p: Palette,
) {
	s.hits.push((hit_r, action));
	let hot = s.hover == Some(action);
	if checked {
		c.rect(box_r, 4., p.mint, 0.);
		if hot {
			c.rect(box_r, 4., p.ink, 1.4);
		}
		text(c, box_r.x, box_r.y - 2., box_r.w, box_r.h * 0.72, p.on, "✓", 0.5);
	} else if partial {
		c.rect(box_r, 4., p.accent, 0.);
		text(c, box_r.x, box_r.y - 2., box_r.w, box_r.h * 0.72, p.on, "−", 0.5);
	} else {
		c.rect(box_r, 4., if hot { p.sel } else { p.bg }, 0.);
		c.rect(box_r, 4., if hot { p.accent } else { p.dim }, if hot { 1.8 } else { 1.3 });
	}
}

pub(super) fn age_with_temp(now: i64, then: i64, is_cache: bool) -> String {
	if then <= 0 {
		return "—".into();
	}
	let days = now.saturating_sub(then) / 86400;
	if days < 0 {
		return i18n::msg(Msg::AgeAfterScan).into();
	}
	if !is_cache {
		return if days == 0 {
			"<24h".into()
		} else if i18n::is_ja() {
			format!("{days} 日前")
		} else {
			format!("{days}d ago")
		};
	}
	match CacheTemperature::classify(now, then, 7, 30) {
		CacheTemperature::WarmActive if days == 0 => i18n::msg(Msg::AgeUnder24h).into(),
		CacheTemperature::WarmActive => i18n::fmt(Msg::AgeDaysWarmFmt, &[("d", &days.to_string())]),
		CacheTemperature::CoolIdle => i18n::fmt(Msg::AgeDaysCoolFmt, &[("d", &days.to_string())]),
		CacheTemperature::ColdDormant => i18n::fmt(Msg::AgeDaysColdFmt, &[("d", &days.to_string())]),
		CacheTemperature::UnknownAge => "—".into(),
	}
}

pub(super) fn draw_button(s: &mut State, c: &mut Canvas<'_>, r: Bounds, a: Action, label: &str, primary: bool, p: Palette) {
	s.hits.push((r, a));
	let hot = s.hover == Some(a);
	let down = hot && s.press == Some(a);
	let draw_r = if down { r.local(0., 1., r.w, r.h - 1.) } else { r };
	let radius = if a == Action::Find { 14. } else { 7. };
	if down {
		c.rect(draw_r, radius, p.blue, 0.);
	} else if primary {
		// Flat R8/R7 selection fill (never mimics the tactile Gold Key CTA pill)
		c.rect(draw_r, radius, p.accent, 0.);
		if s.visual_tier >= 2 {
			c.rect_radii_alpha(
				area(draw_r.x + 2., draw_r.y + 1., (draw_r.w - 4.).max(1.), 1.),
				[radius * 0.4, radius * 0.4, 0., 0.],
				0x00ff_ffff,
				if s.effective_theme() == 2 { 0.24 } else { 0.34 },
				0.,
			);
		}
	} else if s.visual_tier >= 3 {
		let bg = if hot { p.sel } else { p.raised };
		c.rect_radii_alpha(draw_r, [radius; 4], bg, if hot { 0.96 } else { 0.80 }, 0.);
	} else {
		c.rect(draw_r, radius, if hot { p.sel } else { p.panel }, 0.);
	}
	c.rect(
		draw_r,
		radius,
		if hot || primary { p.accent } else { p.edge },
		if hot && !primary { 1.3 } else { 1. },
	);
	text(
		c,
		draw_r.x + 5.,
		draw_r.y + (draw_r.h - 21.) * 0.5,
		(draw_r.w - 10.).max(10.),
		12.5,
		if down || primary { p.on } else { p.ink },
		label,
		0.5,
	);
}

/// Quiet borderless utility button for the secondary header group & inline inspector links.
pub(super) fn draw_quiet_button(s: &mut State, c: &mut Canvas<'_>, r: Bounds, a: Action, label: &str, active: bool, p: Palette) {
	s.hits.push((r, a));
	let hot = s.hover == Some(a);
	let down = hot && s.press == Some(a);
	let draw_r = if down { r.local(0., 1., r.w, r.h - 1.) } else { r };
	if active || hot || down {
		c.rect(draw_r, 6., if active { p.sel } else { p.bg }, 0.);
		if active {
			c.rect(
				area(draw_r.x + 8., draw_r.bottom() - 2., (draw_r.w - 16.).max(8.), 2.),
				1.,
				p.accent,
				0.,
			);
		}
	}
	text(
		c,
		draw_r.x + 4.,
		draw_r.y + (draw_r.h - 20.) * 0.5,
		(draw_r.w - 8.).max(10.),
		12.5,
		if active || hot { p.accent } else { p.dim },
		label,
		0.5,
	);
}

/// Header step. The current one is marked by fill and outline: gold is reserved for the single next action on screen.
pub(super) fn draw_step_button(s: &mut State, c: &mut Canvas<'_>, r: Bounds, a: Action, label: &str, active: bool, p: Palette) {
	if !active {
		draw_button(s, c, r, a, label, false, p);
		return;
	}
	s.hits.push((r, a));
	c.rect(r, 7., p.sel, 0.);
	c.rect(r, 7., p.ink, 1.3);
	text(c, r.x + 5., r.y + (r.h - 21.) * 0.5, (r.w - 10.).max(10.), 12.5, p.ink, label, 0.5);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_basket_step_pill(
	s: &mut State,
	c: &mut Canvas<'_>,
	r: Bounds,
	a: Action,
	label: &str,
	active: bool,
	has_items: bool,
	p: Palette,
) {
	if active {
		draw_step_button(s, c, r, a, label, true, p);
		return;
	}
	if !has_items {
		draw_quiet_button(s, c, r, a, label, false, p);
		return;
	}
	s.hits.push((r, a));
	let hot = s.hover == Some(a);
	if s.visual_tier <= 1 {
		c.rect(r, 7., if hot { p.sel } else { p.panel }, 0.);
		c.rect(r, 7., p.mint, 1.4);
	} else {
		let rad = if s.visual_tier >= 3 { r.h * 0.5 } else { 8. };
		c.rect_radii_alpha(r, [rad; 4], p.panel, if s.visual_tier >= 3 { 0.80 } else { 0.94 }, 0.);
		c.rect_radii_alpha(r, [rad; 4], p.mint, 0.88, 1.2);
		c.circle(r.x + 11., r.y + r.h * 0.5, 3.2, p.mint, 1., 0.);
	}
	let tx = if s.visual_tier >= 2 { r.x + 16. } else { r.x + 6. };
	let tw = if s.visual_tier >= 2 { r.w - 22. } else { r.w - 12. };
	text(c, tx, r.y + (r.h - 21.) * 0.5, tw.max(10.), 12.5, p.mint, label, 0.5);
}

pub(super) fn draw_mint_cta(s: &mut State, c: &mut Canvas<'_>, r: Bounds, a: Action, label: &str, p: Palette) {
	s.hits.push((r, a));
	let hot = s.hover == Some(a);
	let down = hot && s.press == Some(a);
	let draw_r = if down { r.local(0., 2., r.w, (r.h - 2.).max(8.)) } else { r };
	if s.visual_tier <= 1 {
		c.rect(draw_r, 7., if down { p.sel } else { p.accent }, 0.);
		c.rect(draw_r, 7., if hot { p.ink } else { p.accent }, 1.2);
		text(
			c,
			draw_r.x + 8.,
			draw_r.y + (draw_r.h - 22.) * 0.5,
			(draw_r.w - 16.).max(10.),
			13.,
			p.on,
			label,
			0.5,
		);
		return;
	}
	if s.visual_tier == 2 {
		// Tier 2: beveled warm gold gradient button
		let rad = 8.;
		c.rect_radii_gradient(
			draw_r,
			[rad; 4],
			if down { p.gk_bot } else { p.gk_top },
			if down { p.gk_bevel } else { p.gk_bot },
			90.,
			1.,
		);
		c.rect_radii_alpha(
			area(draw_r.x + 4., draw_r.y + 1., (draw_r.w - 8.).max(2.), 1.5),
			[3., 3., 0., 0.],
			p.gk_spec,
			0.65,
			0.,
		);
		c.rect_radii_alpha(draw_r, [rad; 4], p.gk_bevel, 1., 1.2);
	} else {
		// Tier 3: full-pill tactile warm Gold Key with recessed socket & side micro-ticks
		let rad = draw_r.h * 0.5;
		if !down {
			let socket = area(r.x, r.y + 2.5, r.w, r.h);
			c.glow_radii(
				r,
				[rad; 4],
				if hot { 6. } else { 3.5 },
				p.gk_bot,
				if s.effective_theme() == 2 { 0.14 } else { 0.24 },
			);
			c.rect_radii_alpha(socket, [rad; 4], p.gk_socket, 0.95, 0.);
		}
		c.rect_radii_gradient(
			draw_r,
			[rad; 4],
			if down { p.gk_bot } else { p.gk_top },
			if down { p.gk_bevel } else { p.gk_bot },
			90.,
			1.,
		);
		c.rect_radii_alpha(
			area(draw_r.x + rad * 0.7, draw_r.y + 1.5, (draw_r.w - rad * 1.4).max(2.), 2.),
			[2.; 4],
			p.gk_spec,
			0.75,
			0.,
		);
		c.rect_radii_alpha(draw_r, [rad; 4], p.gk_bevel, 1., 1.2);
		if draw_r.w >= 140. {
			for side_x in [draw_r.x + 12., draw_r.right() - 16.] {
				for k in 0..2 {
					let tx = side_x + k as f32 * 3.;
					c.line(tx, draw_r.y + draw_r.h * 0.30, tx, draw_r.y + draw_r.h * 0.70, 1., p.gk_tick, 0.45);
				}
			}
		}
	}
	if hot {
		let rad = if s.visual_tier >= 3 { draw_r.h * 0.5 } else { 8. };
		c.rect_radii_alpha(draw_r, [rad; 4], p.gk_spec, 0.9, 1.5);
	}
	text(
		c,
		draw_r.x + 12.,
		draw_r.y + (draw_r.h - 22.) * 0.5,
		(draw_r.w - 24.).max(10.),
		13.,
		p.gk_ink,
		label,
		0.5,
	);
}

fn draw_brand_icon(c: &mut Canvas<'_>, r: Bounds, theme: usize, tier: u8, p: Palette) {
	if tier >= 2 {
		c.glow_radii(
			r,
			[7.; 4],
			if tier >= 3 { 5. } else { 3.5 },
			p.hairline,
			if theme == 2 { 0.16 } else { 0.24 },
		);
	}
	let _ = c.blit_rgba(APP_ICON_64_RGBA, 64, 64, r, 255);
}

/// Width of the background scan's part of the status strip.
const REFRESH_W: f32 = 420.;
const HURRY_W: f32 = 176.;

impl State {
	/// The edited line, scrolled so that the caret stays in view.
	fn draw_typed_text(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette) {
		let shown = self.input.display().text.to_string();
		let Ok(run) = c.prepare(&shown, 14., 22., Mode::Natural) else {
			return;
		};
		let Ok(line) = self.input.layout(run.plan(), (r.w - 1.).max(10.)) else {
			return;
		};
		line.paint(true, true, |part| match part {
			Part::Selection(at) => c.rect(area(r.x + at.start, r.y, at.end - at.start, r.h), 2., p.sel, 0.),
			Part::Text { scroll } => c.text(r, &run, p.ink, scroll),
			Part::Underline(at) => c.rect(area(r.x + at.start, r.bottom() - 1., at.end - at.start, 1.), 0., p.accent, 0.),
			Part::Caret(x) => c.rect(area(r.x + x, r.y + 2., 1., r.h - 4.), 0., p.accent, 0.),
		});
		self.ime_spot = Some(area(r.x + line.anchor, r.y, 1., r.h));
	}

	fn refresh_width(&self) -> f32 {
		REFRESH_W + if self.can_hurry() { HURRY_W + 6. } else { 0. }
	}

	/// The scan running beside the open view, or its result waiting to be shown.
	fn draw_refresh_status(&mut self, c: &mut Canvas<'_>, w: f32, y: f32, p: Palette) {
		let width = self.refresh_width();
		let r = area(w - width - 12., y, width, 24.);
		let (line, act, label, color) = if let Some(job) = &self.refresh {
			let scan = &job.m.scan;
			let waiting = [Some(job), self.hurry.as_ref()]
				.into_iter()
				.flatten()
				.any(|j| j.m.scan.stage() == unstorage_scan::ScanStage::WaitingForApproval);
			let line = if waiting {
				i18n::msg(Msg::ScanWaitingApproval).to_owned()
			} else if job.m.phase.load(Relaxed) == 0 && !scan.assembling.load(Relaxed) {
				let n = super::disc::grouped(scan.entries.load(Relaxed));
				i18n::fmt(Msg::RefreshProgressFmt, &[("root", &job.label), ("n", &n)])
			} else {
				i18n::msg(Msg::RefreshFinishing).to_owned()
			};
			(line, Action::StopRefresh, Msg::RefreshStop, p.blue)
		} else if self.fresh.is_some() && self.job.is_none() {
			(i18n::msg(Msg::RefreshReady).to_owned(), Action::ShowFresh, Msg::RefreshShow, p.mint)
		} else {
			return;
		};
		let button = if matches!(act, Action::ShowFresh) { 150. } else { 64. };
		let mut line_w = r.w - button - 12.;
		if self.can_hurry() {
			line_w -= HURRY_W + 6.;
			let at = area(r.right() - button - HURRY_W - 6., y, HURRY_W, 24.);
			draw_quiet_button(self, c, at, Action::HurryRefresh, i18n::msg(Msg::RefreshHurry), false, p);
		}
		text(c, r.x, y + 2., line_w, 12., color, line, 1.);
		draw_quiet_button(self, c, area(r.right() - button, y, button, 24.), act, i18n::msg(label), false, p);
	}

	pub(super) fn draw(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, dpi: f32) {
		use Action::{
			AskCompactVhdx, AskEmptyRecycleBin, Back, Cancel, ClearBasket, Close, Compare, Copy, CopyVhdxCompactCmd, CopyWslInspectCmd,
			DragSplit, EditArchiveDest, Find, Fold, Go, Load, Missing, Open, Reset, RevealOs, Row, Save, Scan, ShowBasket, ShowCustody,
			ShowDisk, ShowHistory, ShowInsights, ShowLocations, ShowSettings, Sort, StageArchive, Submit, Toggle, ToggleCheck, Track, Up,
			View,
		};
		let eff_theme = self.effective_theme();
		let p = Palette::for_theme(eff_theme);
		let tier = self.visual_tier;
		self.hits.clear();
		self.ime_spot = None;
		self.tracks = [None, None];
		if tier >= 2 && self.cache_atmosphere {
			let (pw, ph, scale) = c.geometry();
			let key = (pw, ph, eff_theme, tier);
			if self.atmo_key != key || self.atmo_cache.len() != pw * ph {
				self.atmo_cache.resize(pw * ph, p.bg);
				let mut empty_fonts = Fonts::empty();
				if let Ok(mut bg_c) = Canvas::new(&mut self.atmo_cache, pw, scale, &mut empty_fonts) {
					paint_atmosphere_layer(&mut bg_c, w, h, tier, p);
				}
				self.atmo_key = key;
			}
			if let Ok(rgb) = Rgb::new(&self.atmo_cache, pw, ph, pw) {
				c.blit_pixels(rgb, [0, 0]);
			}
		} else {
			paint_atmosphere_layer(c, w, h, tier, p);
		}

		let executing_cleanup = self.is_busy_executing();

		// ── Calm Global Top Bar (`y = 0 .. 50`): 3-Step Track + 4 Quiet Right Utilities ──
		if tier <= 1 {
			c.rect(area(0., 0., w, 49.), 0., p.panel, 0.);
			c.rect(area(0., 49., w, 1.), 0., p.edge, 0.);
		} else {
			let alpha = if tier == 2 { 0.94 } else { 0.78 };
			c.rect_radii_alpha(area(0., 0., w, 49.), [0.; 4], p.panel, alpha, 0.);
			c.rect_radii_alpha(area(0., 49., w, 1.), [0.; 4], p.hairline, if tier >= 3 { 0.85 } else { 0.45 }, 0.);
		}
		draw_brand_icon(c, area(10., 11., 28., 28.), eff_theme, tier, p);
		text(c, 44., 12., 94., 15., p.ink, "U.N. Storage", 0.);

		if let Some(job) = &self.job {
			let msg = if job.label.is_empty() {
				job.m.description()
			} else {
				format!("{}   ·   {}", job.label, job.m.description())
			};
			text(c, 148., 14., w - 260., 13.5, p.accent, msg, 0.);
			draw_button(self, c, area(w - 98., 9., 84., 32.), Cancel, i18n::msg(Msg::EditCancel), false, p);
		} else if let Some(edit) = self.editing {
			let (go_lbl, hint) = match edit {
				Scan => (i18n::msg(Msg::EditScanBtn), i18n::msg(Msg::EditScanHint)),
				Find => (i18n::msg(Msg::EditFindBtn), i18n::msg(Msg::EditFindHint)),
				Save => (i18n::msg(Msg::EditSaveBtn), i18n::msg(Msg::EditSaveHint)),
				Compare => (i18n::msg(Msg::EditDiffBtn), i18n::msg(Msg::EditDiffHint)),
				EditArchiveDest => (i18n::msg(Msg::EditArchiveBtn), i18n::msg(Msg::EditArchiveHint)),
				_ => (i18n::msg(Msg::EditLoadBtn), i18n::msg(Msg::EditLoadHint)),
			};
			let box_r = area(148., 8., w - 328., 34.);
			c.rect(box_r, 7., p.bg, 0.);
			c.rect(box_r, 7., p.accent, 1.5);
			let inner = box_r.inset(8., 5.);
			if self.input.value().is_empty() && !self.input.composing() {
				text(c, inner.x + 2., inner.y + 1., inner.w - 4., 13.5, p.dim, hint, 0.);
				c.rect(area(inner.x, inner.y + 2., 1., inner.h - 4.), 0., p.accent, 0.);
				self.ime_spot = Some(area(inner.x, inner.y, 1., inner.h));
			} else {
				self.draw_typed_text(c, inner, p);
			}
			draw_button(self, c, area(w - 172., 8., 76., 34.), Submit, go_lbl, true, p);
			draw_button(self, c, area(w - 90., 8., 76., 34.), Close, i18n::msg(Msg::EditCancel), false, p);
		} else {
			// Quiet Right Utility Group (`[対象切替 ▾]`, `[検索]`, `[記録]`, `[設定]`)
			let mut rx = w - 12.;
			let set_w = 56.;
			rx -= set_w;
			draw_quiet_button(
				self,
				c,
				area(rx, 9., set_w, 32.),
				ShowSettings,
				i18n::msg(Msg::HdrSettings),
				self.active_tab == WorkspaceTab::Settings && self.modal == ModalKind::None,
				p,
			);
			rx -= 60.;
			draw_quiet_button(
				self,
				c,
				area(rx, 9., 56., 32.),
				ShowHistory,
				i18n::msg(Msg::HdrHistory),
				self.active_tab == WorkspaceTab::History && self.modal == ModalKind::None,
				p,
			);
			rx -= 104.;
			let custody_lbl = if self.custody.is_empty() {
				i18n::msg(Msg::HdrCustody).to_owned()
			} else {
				format!("{} ({})", i18n::msg(Msg::HdrCustody), self.custody.len())
			};
			draw_quiet_button(
				self,
				c,
				area(rx, 9., 100., 32.),
				ShowCustody,
				&custody_lbl,
				self.active_tab == WorkspaceTab::Custody && self.modal == ModalKind::None,
				p,
			);
			if self.data.is_some() {
				rx -= 60.;
				draw_quiet_button(self, c, area(rx, 9., 56., 32.), Find, i18n::msg(Msg::HdrSearch), false, p);
			}
			let target_lbl = self
				.data
				.as_ref()
				.map_or_else(|| i18n::msg(Msg::HdrLocations).to_owned(), |d| Self::effective_target_label(d));
			let loc_w = if w >= 1180. {
				c.prepare(&target_lbl, 12.5, 20., Mode::End(148.))
					.ok()
					.and_then(|r| Some(r.plan().lines().next()?.width()))
					.unwrap_or(72.)
					.clamp(78., 156.)
					+ 16.
			} else {
				92.
			};
			rx -= loc_w + 6.;
			draw_quiet_button(
				self,
				c,
				area(rx, 9., loc_w, 32.),
				ShowLocations,
				&target_lbl,
				self.modal == ModalKind::Locations,
				p,
			);

			if let Some(d) = &self.data {
				// Connected 3-Step Flow Track (`① ディスク` › `② 減らす (N)` › `③ バスケット (+XX GiB)`)
				let uncleaned_ins = d
					.insights
					.iter()
					.filter(|i| !i.node.is_some_and(|n| self.is_node_cleaned(n)))
					.count();
				let step1_lbl = if uncleaned_ins > 0 {
					i18n::fmt(Msg::ModeEasyCleanFmt, &[("n", &uncleaned_ins.to_string())])
				} else {
					i18n::msg(Msg::ModeEasyClean).to_owned()
				};
				let has_basket = !self.basket_exact.is_empty();
				let step3_lbl = if has_basket {
					i18n::fmt(Msg::ModeBasketFmt, &[("gain", &size(self.staged_total_bytes))])
				} else {
					i18n::msg(Msg::ModeBasketEmpty).to_owned()
				};

				let step1_w: f32 = if w >= 1180. { 142. } else { 126. };
				let step2_w: f32 = if w >= 1180. { 126. } else { 112. };
				let step3_w: f32 = if w >= 1180. { 216. } else { 174. };
				let track_x = 144.;
				let track_w = (step1_w + step2_w + step3_w + 34.).min((rx - track_x - 10.).max(320.));
				let s1_w = step1_w.min(track_w * 0.31);
				let s2_w = step2_w.min(track_w * 0.27);
				let s3_w = (track_w - s1_w - s2_w - 30.).max(130.);
				c.rect(area(track_x, 7., track_w, 36.), 8., p.bg, 0.);

				let no_modal = self.modal == ModalKind::None;
				// The list is a detail view of the disc, so both light up the first step.
				let looking = matches!(self.active_tab, WorkspaceTab::Disk | WorkspaceTab::Explorer);
				draw_step_button(
					self,
					c,
					area(track_x + 3., 9., s2_w, 32.),
					ShowDisk,
					i18n::msg(Msg::ModeDisk),
					no_modal && looking,
					p,
				);
				let sx1 = track_x + 3. + s2_w;
				text(c, sx1, 13., 12., 13., p.dim, "›", 0.5);
				draw_step_button(
					self,
					c,
					area(sx1 + 12., 9., s1_w, 32.),
					ShowInsights,
					&step1_lbl,
					no_modal && self.active_tab == WorkspaceTab::Suggestions,
					p,
				);
				let sx2 = sx1 + 12. + s1_w;
				text(c, sx2, 13., 12., 13., p.dim, "›", 0.5);
				draw_basket_step_pill(
					self,
					c,
					area(sx2 + 12., 9., s3_w, 32.),
					ShowBasket,
					&step3_lbl,
					no_modal && self.active_tab == WorkspaceTab::Basket,
					has_basket,
					p,
				);
			} else {
				draw_button(self, c, area(148., 9., 84., 32.), Load, i18n::msg(Msg::HdrOpen), false, p);
			}
		}

		// Handle launcher / Settings / History when no scan data is loaded yet
		let status_y = h - 28.;
		let data = self.data.clone();
		let Some(d) = &data else {
			c.rect(area(0., status_y - 2., w, 30.), 0., p.panel, 0.);
			c.rect(area(0., status_y - 2., w, 1.), 0., p.edge, 0.);
			let msg = if self.notice.is_empty() {
				i18n::msg(Msg::S0DropNote)
			} else {
				&self.notice
			};
			text(
				c,
				16.,
				status_y + 2.,
				w - 32.,
				12.,
				if self.notice.is_empty() { p.dim } else { p.accent },
				msg,
				0.,
			);
			match self.active_tab {
				WorkspaceTab::Custody if matches!(self.modal, ModalKind::None | ModalKind::ConfirmRelease(_)) => {
					self.draw_custody_tab(c, w, h, p);
					self.draw_active_modal(c, w, h, p);
				}
				WorkspaceTab::History if self.modal == ModalKind::None => self.draw_history_tab(c, w, h, p),
				WorkspaceTab::Settings if self.modal == ModalKind::None => self.draw_settings_tab(c, w, h, p),
				_ => self.draw_s0_launcher(c, w, h, p),
			}
			return;
		};

		let t = &d.t;
		let total = t.allocated_bytes[0];
		let footer = h - 94.;

		// ── Bottom Status Strip (`y = h - 28 .. h`) ──
		if tier <= 1 {
			c.rect(area(0., status_y - 2., w, 30.), 0., p.panel, 0.);
		} else {
			c.rect_radii_alpha(
				area(0., status_y - 2., w, 30.),
				[0.; 4],
				p.panel,
				if tier >= 3 { 0.80 } else { 0.94 },
				0.,
			);
		}
		c.rect(area(0., status_y - 2., w, 1.), 0., p.edge, 0.);
		let status_msg = if !self.notice.is_empty() {
			self.notice.as_str()
		} else if matches!(self.active_tab, WorkspaceTab::Custody) {
			""
		} else if self.active_tab == WorkspaceTab::Disk {
			i18n::msg(Msg::FooterHintDisc)
		} else if self.missing {
			i18n::msg(Msg::FooterHintMissing)
		} else if !self.query.is_empty() {
			i18n::msg(Msg::FooterHintSearch)
		} else {
			i18n::msg(Msg::FooterHintMain)
		};
		text(
			c,
			18.,
			status_y + 2.,
			w - 36.
				- if self.refresh.is_some() || self.fresh.is_some() {
					self.refresh_width()
				} else {
					0.
				},
			12.,
			if self.notice.is_empty() { p.dim } else { p.accent },
			status_msg,
			0.,
		);

		match self.active_tab {
			WorkspaceTab::Basket => self.draw_step3_basket_studio(c, w, h, self.basket_offset, self.prefer_direct_delete, p),
			WorkspaceTab::Disk => self.draw_disc_tab(c, w, h, p),
			WorkspaceTab::Custody => self.draw_custody_tab(c, w, h, p),
			WorkspaceTab::History => self.draw_history_tab(c, w, h, p),
			WorkspaceTab::Settings => self.draw_settings_tab(c, w, h, p),
			WorkspaceTab::Suggestions | WorkspaceTab::Explorer => {
				// ── Persistent Bottom Basket Recovery Dock (`y = footer .. footer + 62`) ──
				let basket_count = self.basket_exact.len();
				let gain = self.staged_total_bytes;
				let (vol_total, free_now) = self.effective_volume_info(d);
				let dock_r = area(12., footer, w - 24., 62.);
				if basket_count > 0 {
					let dock_radii = if tier >= 3 { [6., 18., 6., 6.] } else { [8.; 4] };
					draw_glass_surface(c, dock_r, dock_radii, tier, true, eff_theme, p);
					let info_w = (w - 404.).max(220.);
					let head = i18n::fmt(Msg::DockSelectedHeadFmt, &[("n", &basket_count.to_string()), ("gain", &size(gain))]);
					text(c, 24., footer + 7., info_w, 13.5, p.mint, head, 0.);

					if vol_total > 0 {
						let free_after = free_now.saturating_add(gain).min(vol_total);
						let sub = i18n::fmt(
							Msg::DockSelectedSubVolFmt,
							&[("free", &size(free_now)), ("after", &size(free_after))],
						);
						text(c, 24., footer + 33., (info_w * 0.65).max(200.), 12., p.ink, sub, 0.);

						let bar_x = 24. + (info_w * 0.66).clamp(260., 420.);
						let bar_w = (info_w - (bar_x - 24.) - 12.).max(0.);
						if bar_w >= 72. {
							let grid = PixelGrid::new(dpi);
							let raw_bar = area(bar_x, footer + 40., bar_w, 8.);
							let bar = grid.map_or(raw_bar, |g| g.snap(raw_bar));
							c.rect(bar, 4., p.bg, 0.);
							let vtot = vol_total.max(1) as f32;
							let used_now = vol_total.saturating_sub(free_now);
							let used_after = used_now.saturating_sub(gain);
							let w_used = bar.w * (used_after as f32 / vtot).clamp(0., 1.);
							let w_gain = bar.w * (gain.min(used_now) as f32 / vtot).clamp(0., 1.);
							let used_r_raw = area(bar.x, bar.y, w_used, bar.h);
							let used_r = grid.map_or(used_r_raw, |g| g.snap(used_r_raw));
							if used_r.w > 0.5 {
								let radii = if w_gain > 0.5 { [4., 0., 0., 4.] } else { [4.; 4] };
								if tier <= 1 {
									c.rect_radii_alpha(used_r, radii, p.blue, 1., 0.);
								} else {
									c.rect_radii_gradient(used_r, radii, mix_rgb(p.blue, p.bg, 0.14), p.blue, 0., 1.);
								}
							}
							if w_gain > 0.5 {
								let gx = if used_r.w > 0.5 { used_r.right() } else { bar.x };
								let gain_r_raw = area(gx, bar.y, w_gain.max(4.).min(bar.right() - gx), bar.h);
								let gain_r = grid.map_or(gain_r_raw, |g| g.snap(gain_r_raw));
								let radii = if used_r.w > 0.5 { [0., 4., 4., 0.] } else { [4.; 4] };
								if tier <= 1 {
									c.rect_radii_alpha(gain_r, radii, p.mint, 1., 0.);
								} else {
									c.glow_radii(
										gain_r,
										radii,
										if tier >= 3 { 4.5 } else { 3. },
										p.mint,
										if eff_theme == 2 { 0.16 } else { 0.28 },
									);
									c.rect_radii_gradient(gain_r, radii, p.mint, mix_rgb(p.mint, 0x00ff_ffff, 0.22), 0., 1.);
								}
							}
						}
					} else {
						let sub = i18n::fmt(Msg::DockSelectedSubNoVolFmt, &[("total", &size(total))]);
						text(c, 24., footer + 33., info_w, 12., p.dim, sub, 0.);
					}

					if self.job.is_none() {
						draw_button(
							self,
							c,
							area(w - 384., footer + 11., 94., 40.),
							ClearBasket,
							i18n::msg(Msg::DockBtnClear),
							false,
							p,
						);
						let del_lbl = i18n::fmt(Msg::DockBtnDeleteFmt, &[("gain", &size(gain))]);
						draw_mint_cta(self, c, area(w - 282., footer + 9., 258., 44.), ShowBasket, &del_lbl, p);
					}
				} else if self.active_tab == WorkspaceTab::Suggestions {
					draw_glass_surface(c, dock_r, [8.; 4], tier, false, eff_theme, p);
					let guide = if vol_total > 0 {
						i18n::fmt(Msg::DockIdleGuideFmt, &[("free", &size(free_now)), ("total", &size(vol_total))])
					} else {
						i18n::msg(Msg::InspEmpty).to_owned()
					};
					text(c, 24., footer + 12., w - 210., 12.5, p.ink, guide, 0.);
					if vol_total > 0 {
						let bar = area(24., footer + 42., (w - 230.).clamp(200., 560.), 7.);
						c.rect(bar, 3.5, p.bg, 0.);
						let used_now = vol_total.saturating_sub(free_now);
						let frac = (used_now as f32 / vol_total.max(1) as f32).clamp(0., 1.);
						c.rect(
							area(bar.x, bar.y, bar.w * frac, bar.h),
							3.5,
							if frac > 0.92 { p.rose } else { p.blue },
							0.,
						);
					}
					let mcp_n = self.basket.mcp_proposals().len();
					if mcp_n > 0 && self.job.is_none() {
						let lbl = format!("MCP ({mcp_n})");
						draw_button(self, c, area(w - 170., footer + 12., 144., 38.), ShowBasket, &lbl, true, p);
					}
				} else {
					// Explorer Dock with 0 items in Basket: capability-gated actions for selected node
					draw_glass_surface(c, dock_r, [8.; 4], tier, false, eff_theme, p);
					if self.missing {
						text(c, 24., footer + 8., w - 48., 13.5, p.ink, i18n::msg(Msg::VanishedExplain1), 0.);
						text(c, 24., footer + 34., w - 48., 12., p.dim, i18n::msg(Msg::VanishedExplain2), 0.);
					} else if let Some(n) = self.selected {
						let i = n.0 as usize;
						let v = t.allocated_bytes[i];
						let parent = t.parent[i];
						let caps = self.capabilities(d, n);
						let is_vhdx_slack = Self::is_vhdx_slack_node(d, n);
						let is_wsl_guest = !is_vhdx_slack && t.is_virtual_guest_node(n);

						let path_w = (w - 590.).max(160.);
						let disp_path = fit_path_middle(c, &d.path(n), 13.5, path_w);
						text(c, 24., footer + 6., path_w, 13.5, p.ink, disp_path, 0.);

						if self.job.is_none() {
							if d.dir(n) {
								draw_button(
									self,
									c,
									area(w - 564., footer + 6., 88., 28.),
									Open(n),
									i18n::msg(Msg::InspOpen),
									false,
									p,
								);
							} else if d.is_unexpanded_vhdx(n) {
								draw_button(
									self,
									c,
									area(w - 564., footer + 6., 88., 28.),
									Open(n),
									i18n::msg(Msg::InspInspectVhdx),
									true,
									p,
								);
							}
							if caps.can_open_in_os {
								draw_button(
									self,
									c,
									area(w - 470., footer + 6., 84., 28.),
									RevealOs,
									i18n::msg(Msg::InspRevealOs),
									false,
									p,
								);
							} else if caps.can_copy_wsl_cmd {
								draw_button(
									self,
									c,
									area(w - 470., footer + 6., 84., 28.),
									CopyWslInspectCmd(n),
									i18n::msg(Msg::InspWslCopyCmd),
									false,
									p,
								);
							}
							draw_button(
								self,
								c,
								area(w - 380., footer + 6., 76., 28.),
								Copy,
								i18n::msg(Msg::InspCopyPath),
								false,
								p,
							);

							if caps.can_empty_recycle_bin {
								let lbl = i18n::fmt(Msg::BulkEmptyRecycleFmt, &[("size", &size(v))]);
								draw_mint_cta(self, c, area(w - 298., footer + 5., 274., 30.), AskEmptyRecycleBin, &lbl, p);
							} else if caps.can_compact_vhdx_now {
								draw_button(
									self,
									c,
									area(w - 318., footer + 6., 82., 28.),
									CopyVhdxCompactCmd(n),
									i18n::msg(Msg::InspVhdxCompactCmd),
									false,
									p,
								);
								let shrink_lbl = i18n::fmt(Msg::ItemCompactVhdxFmt, &[("size", &size(v))]);
								draw_mint_cta(self, c, area(w - 230., footer + 5., 206., 30.), AskCompactVhdx(n), &shrink_lbl, p);
							} else if caps.can_stage_delete {
								if caps.can_stage_archive {
									draw_button(
										self,
										c,
										area(w - 298., footer + 6., 126., 28.),
										StageArchive(n),
										i18n::msg(Msg::InspMoveDrive),
										false,
										p,
									);
								}
								draw_mint_cta(
									self,
									c,
									area(w - 166., footer + 5., 142., 30.),
									ToggleCheck(n),
									i18n::msg(Msg::InspDeleteNow),
									p,
								);
							} else {
								c.rect(area(w - 154., footer + 6., 130., 28.), 6., p.bg, 0.);
								let badge = if caps.is_cleaned {
									i18n::msg(Msg::ItemCleanedBadge)
								} else {
									i18n::msg(Msg::InspLocked)
								};
								text(c, w - 152., footer + 10., 126., 12., p.dim, badge, 0.5);
							}
						}

						let pct = share(v, total);
						let parent_pct = if parent.is_some() {
							share(v, t.allocated_bytes[parent.0 as usize])
						} else {
							"100%".into()
						};
						let state_lbl = if caps.is_cleaned {
							i18n::msg(Msg::ItemCleanedBadge)
						} else if t.flags[i].contains(Flags::ACCESS_DENIED) {
							i18n::msg(Msg::StateUnreadable)
						} else if t.flags[i].contains(Flags::IS_SYMLINK_OR_JUNCTION) {
							i18n::msg(Msg::StateLink)
						} else if t.flags[i].contains(Flags::IS_CLOUD_PLACEHOLDER) {
							i18n::msg(Msg::StateCloud)
						} else if is_vhdx_slack {
							i18n::msg(Msg::StateVhdxSlack)
						} else if is_wsl_guest {
							i18n::msg(Msg::StateWslGuest)
						} else if d.hidden[i] {
							i18n::msg(Msg::StateHidden)
						} else {
							match t.category[i] {
								ReclaimCategory::ProtectedSystemOrVcs => i18n::msg(Msg::StateProtected),
								ReclaimCategory::RegenerableCache => i18n::msg(Msg::StateCache),
								ReclaimCategory::VirtualDiskSlack => i18n::msg(Msg::StateVhdxSlack),
								ReclaimCategory::ColdArchiveCandidate => i18n::msg(Msg::StateCold),
								ReclaimCategory::RegularContent => i18n::msg(Msg::StateRegular),
							}
						};
						let basis_txt = if is_vhdx_slack {
							i18n::msg(Msg::InspVhdxSlackExplain)
						} else if is_wsl_guest {
							i18n::msg(Msg::InspWslGuestExplain)
						} else {
							evidence_text(t.evidence[i])
						};
						let metrics_line = i18n::fmt(
							Msg::InspMetricsFmt,
							&[
								("state", state_lbl),
								("alloc", &size(v)),
								("p_pct", &parent_pct),
								("r_pct", &pct),
								("items", &t.descendant_count[i].to_string()),
								("basis", basis_txt),
							],
						);
						text(c, 24., footer + 37., w - 48., 12., p.accent, metrics_line, 0.);
					} else {
						text(c, 24., footer + 19., w - 48., 13., p.dim, i18n::msg(Msg::InspEmpty), 0.);
					}
				}

				if self.active_tab == WorkspaceTab::Suggestions {
					self.draw_step1_suggestions(c, w, h, p);
				} else {
					// ── Step 2: Map & Folder Explorer (`y = 54 .. footer - 4`) ──
					draw_glass_surface(c, area(12., 54., w - 24., 34.), [7.; 4], tier, false, eff_theme, p);
					let left = (w * self.split_ratio).clamp(216., (w * 0.44).max(260.));
					self.split = left;

					if !self.history.is_empty() {
						draw_button(self, c, area(16., 57., 62., 28.), Back, i18n::msg(Msg::NavBack), false, p);
					}
					draw_button(self, c, area(82., 57., 56., 28.), Reset, i18n::msg(Msg::NavRoot), false, p);
					if self.root != Id(0) || !self.query.is_empty() || self.missing {
						let up_lbl = if self.missing || !self.query.is_empty() {
							i18n::msg(Msg::NavClear)
						} else {
							i18n::msg(Msg::NavUp)
						};
						draw_button(self, c, area(142., 57., 64., 28.), Up, up_lbl, false, p);
					}

					let crumb_start = if d.vanished.is_empty() {
						216.
					} else {
						let miss_lbl = if self.missing {
							i18n::msg(Msg::NavCurrentList)
						} else {
							i18n::msg(Msg::NavMissingOnly)
						};
						draw_button(self, c, area(212., 57., 106., 28.), Missing, miss_lbl, self.missing, p);
						328.
					};

					let right_stats_w = 276.;
					let crumb_avail = (w - crumb_start - right_stats_w - 28.).max(120.);

					if self.missing || !self.query.is_empty() {
						let label = if self.missing {
							i18n::msg(Msg::NavVanishedPath).to_owned()
						} else {
							i18n::fmt(Msg::NavSearchFmt, &[("q", &self.query)])
						};
						text(c, crumb_start, 61., crumb_avail, 13.5, p.ink, label, 0.);
					} else {
						let mut chain = Vec::new();
						let mut cur = self.root;
						while cur.is_some() {
							let seg_label = if cur == Id(0) && !t.root_path.is_empty() {
								friendly_display_path(&t.root_path)
							} else if d.name(cur) == "[rootfs]" {
								if let Some((badge, _)) = split_virtual_guest_path(&d.path(cur)) {
									format!("{badge} /")
								} else {
									"[WSL2] /".to_owned()
								}
							} else {
								d.name(cur).to_owned()
							};
							chain.push((cur, seg_label));
							if d.name(cur) == "[rootfs]" {
								break;
							}
							cur = t.parent[cur.0 as usize];
						}

						let mut crumbs = Vec::new();
						let mut rem = crumb_avail;
						for &(cid, ref raw_lbl) in &chain {
							let is_cur = cid == self.root;
							let max_seg_w = if is_cur { (rem - 18.).max(90.) } else { 152. };
							let disp = fit_path_middle(c, raw_lbl, 13., max_seg_w - 16.);
							let measured = c
								.prepare(&disp, 13., 22., Mode::End(max_seg_w))
								.ok()
								.and_then(|r| Some(r.plan().lines().next()?.width()))
								.unwrap_or(70.);
							let pill_w = (measured + 16.).clamp(40., max_seg_w);
							if pill_w + 15. > rem && !crumbs.is_empty() {
								break;
							}
							crumbs.push((cid, disp, pill_w));
							rem -= pill_w + 15.;
							if rem < 54. {
								break;
							}
						}

						let mut x = crumb_start;
						if crumbs.len() < chain.len() {
							text(c, x, 62., 18., 13., p.dim, "…", 0.5);
							x += 18.;
						}
						for (cid, disp, width) in crumbs.into_iter().rev() {
							if cid == self.root {
								text(c, x + 4., 61., width, 13.5, p.accent, disp, 0.);
							} else {
								draw_button(self, c, area(x, 57., width, 28.), Go(cid), &disp, false, p);
								text(c, x + width, 60., 15., 14., p.blue, "›", 0.5);
							}
							x += width + 15.;
						}
					}

					let cur_alloc = t.allocated_bytes[self.root.0 as usize];
					let stats_txt = if d.earlier.is_some() {
						i18n::fmt(
							Msg::NavDiffFmt,
							&[("delta", &signed(d.delta(self.root))), ("gone", &d.vanished.len().to_string())],
						)
					} else {
						i18n::fmt(
							Msg::NavCompactStatsFmt,
							&[
								("alloc", &size(cur_alloc)),
								("rows", &(if self.missing { d.vanished.len() } else { self.rows.len() }).to_string()),
								("total", &t.len().to_string()),
							],
						)
					};
					text(c, w - right_stats_w - 22., 62., right_stats_w, 12., p.dim, stats_txt, 1.);

					let available = !self.missing && self.query.is_empty();
					let show = available && !self.atlas.folded;
					let fusion = show && self.view == super::View::Fusion;
					let bars = show && matches!(self.view, super::View::Bars | super::View::Fusion) || self.atlas.folded;
					let reserve = if fusion {
						(h * 0.31).clamp(156., 266.)
					} else if show {
						(h * 0.34).clamp(164., 284.)
					} else {
						0.
					};
					let old_page = self.page;
					self.tree_page = (((footer - 4. - TOP - reserve) / ROW) as usize).max(1);
					self.page = if show && self.view == super::View::Bars {
						((footer - 4. - TOP) / ROW) as usize
					} else {
						self.tree_page
					};
					let list_bottom = TOP + self.tree_page as f32 * ROW;
					if show {
						let region = area(0., list_bottom + 3., w, footer - 4. - list_bottom - 3.);
						self.atlas.paint(
							c,
							region,
							left,
							dpi,
							eff_theme,
							self.visual_tier,
							self.view,
							d,
							self.root,
							self.selected,
							self.hover,
							self.press,
							free_now,
							self.staged_total_bytes,
							&self.basket_exact,
							&self.basket_branch_bytes,
							&mut self.hits,
						);
					}
					if available {
						let width = (left - 28.) / 3.;
						for (i, (a, label, is_active)) in [
							(
								View(super::View::Fusion),
								i18n::msg(Msg::ViewFusion),
								show && self.view == super::View::Fusion,
							),
							(
								View(super::View::Layers),
								i18n::msg(Msg::ViewLayers),
								show && self.view != super::View::Fusion,
							),
							(Fold, i18n::msg(Msg::ViewList), !show),
						]
						.into_iter()
						.enumerate()
						{
							let r = area(12. + width * i as f32, 95., width - 4., 28.);
							self.hits.push((r, a));
							c.rect(
								r,
								6.,
								if is_active {
									p.accent
								} else if self.hover == Some(a) {
									p.sel
								} else {
									p.panel
								},
								0.,
							);
							text(c, r.x, r.y + 4., r.w, 12., if is_active { p.on } else { p.ink }, label, 0.5);
						}
					} else {
						text(c, 22., 98., left - 38., 12.5, p.dim, i18n::msg(Msg::TreeExpandHint), 0.);
					}

					if self.sync_page
						|| (old_page > self.page
							&& self.selected.is_some_and(|id| {
								self.rows
									.iter()
									.position(|&n| n == id)
									.is_some_and(|i| (self.offset[1] + self.page..self.offset[1] + old_page).contains(&i))
							})) {
						self.reveal();
						self.sync_page = false;
					} else {
						self.clamp();
					}

					let right = w - 28.;
					let span = right - left;
					let compare = d.earlier.is_some();
					let metrics = if compare { 292. } else { 196. };
					let ratio = if bars { (span - metrics - 250.).clamp(0., 184.) } else { 0. };
					let cols: &[(f32, f32, Option<usize>, &str)] = if compare {
						&[
							(right - 292., 96., Some(1), i18n::msg(Msg::ColAllocated)),
							(right - 192., 96., Some(5), i18n::msg(Msg::ColDelta)),
							(right - 92., 84., Some(4), i18n::msg(Msg::ColAge)),
						]
					} else {
						&[
							(right - 196., 98., Some(1), i18n::msg(Msg::ColAllocated)),
							(right - 92., 86., Some(4), i18n::msg(Msg::ColAge)),
						]
					};
					let name_end = cols[0].0 - ratio - 12.;
					let name_w = (name_end - left).max(96.);

					if self.missing {
						text(c, left + 10., 98., span - 20., 13., p.dim, i18n::msg(Msg::ColVanishedHdr), 0.);
					} else {
						let mut headers = vec![(left + 10., name_w - 14., Some(0), i18n::msg(Msg::ColName), 0.)];
						if ratio > 0. {
							headers.push((name_end + 4., ratio - 8., None, i18n::msg(Msg::ColLocalShare), 1.));
						}
						for &(x, width, col, label) in cols {
							headers.push((x, width, col, label, 1.));
						}
						for (x, width, col, label, align) in headers {
							if let Some(i) = col {
								let r = area(x - 4., 93., width + 8., 30.);
								self.hits.push((r, Sort(i)));
								if self.hover == Some(Sort(i)) {
									c.rect(r, 5., p.panel, 0.);
								}
								let active = self.sort == i;
								let arrow = if !active {
									""
								} else if self.desc {
									" ↓"
								} else {
									" ↑"
								};
								text(
									c,
									x,
									98.,
									width,
									12.,
									if active { p.accent } else { p.dim },
									format!("{label}{arrow}"),
									align,
								);
							} else {
								text(c, x, 98., width, 12., p.dim, label, align);
							}
						}
					}

					c.rect(area(12., TOP - 3., right - 12., 1.), 0., p.edge, 0.);

					// Draggable vertical splitter between Folder Tree and Right Table
					let split_hit = area(left - 9., 93., 7., list_bottom - 93.);
					self.hits.push((split_hit, DragSplit));
					let splitter_active = self.dragging_split || self.hover == Some(DragSplit);
					c.rect(
						area(left - 6., 93., if splitter_active { 2. } else { 1. }, list_bottom - 93.),
						0.,
						if splitter_active { p.accent } else { p.edge },
						0.,
					);

					let linked = match self.hover {
						Some(Action::Tile(n)) => Some(n),
						_ => None,
					};

					// ── Left Folder Tree (flat borderless rows + subtle left accent bar) ──
					for (i, &(n, depth)) in self.tree.iter().skip(self.offset[0]).take(self.tree_page).enumerate() {
						let y = TOP + i as f32 * ROW;
						let pad = 16. + (depth as f32 * 14.).min(left - 156.);
						let caps = self.capabilities(d, n);
						let is_archive = matches!(self.staged_action_for(n), Some(PlannedAction::MoveToArchive { .. }));
						let branch_staged_bytes = if caps.is_staged || caps.is_cleaned {
							0
						} else {
							self.basket_branch_bytes_for(n)
						};
						let row_rect = area(12., y, left - 31., ROW - 1.);
						if caps.is_staged {
							c.rect(row_rect, 4., p.sel, 0.);
							c.rect(area(12., y + 4., 3., ROW - 9.), 1.5, p.mint, 0.);
						} else if n == self.root || self.hover == Some(Go(n)) || self.hover == Some(Row(n)) || linked == Some(n) {
							c.rect(row_rect, 4., if n == self.root { p.sel } else { p.panel }, 0.);
							if n == self.root {
								c.rect(area(12., y + 4., 3., ROW - 9.), 1.5, p.accent, 0.);
							}
						}

						let open = self.expanded.contains(&n);
						if depth > 0 {
							c.rect(area(pad - 3., y, 1., ROW * 0.5), 0., p.edge, 0.);
							c.rect(area(pad - 3., y + ROW * 0.5, 7., 1.), 0., p.edge, 0.);
						}
						let toggle = area(pad, y, 24., ROW);
						if d.branches[n.0 as usize] {
							self.hits.push((toggle, Toggle(n)));
							text(
								c,
								pad,
								y + 1.,
								24.,
								16.,
								if self.hover == Some(Toggle(n)) { p.accent } else { p.dim },
								if open { "−" } else { "+" },
								0.5,
							);
						}
						self.hits.push((area(pad + 24., y, (left - pad - 43.).max(16.), ROW), Go(n)));
						let folder_col = if caps.is_cleaned {
							p.dim
						} else if caps.is_staged {
							p.mint
						} else if branch_staged_bytes > 0 || n == self.root {
							p.accent
						} else {
							p.blue
						};
						folder(c, pad + 26., y + 7., folder_col);

						let right_badge = if caps.is_cleaned {
							Some((i18n::msg(Msg::ItemCleanedBadge).to_owned(), p.dim))
						} else if is_archive {
							Some((i18n::msg(Msg::BadgeMoveChecked).to_owned(), p.mint))
						} else if caps.is_staged {
							Some((i18n::msg(Msg::BadgeChecked).to_owned(), p.mint))
						} else if branch_staged_bytes > 0 {
							Some((format!("● −{}", size(branch_staged_bytes)), p.accent))
						} else {
							None
						};
						let badge_w = if right_badge.is_some() { 76. } else { 0. };

						let raw_tree_name = if n == Id(0) && !t.root_path.is_empty() {
							friendly_display_path(&t.root_path)
						} else {
							d.name(n).to_owned()
						};
						let name_col = if caps.is_cleaned {
							p.dim
						} else if caps.is_staged {
							p.mint
						} else if branch_staged_bytes > 0 {
							p.accent
						} else {
							p.ink
						};
						text(
							c,
							pad + 50.,
							y + 4.,
							(left - pad - 74. - badge_w).max(28.),
							13.,
							name_col,
							raw_tree_name,
							0.,
						);
						if let Some((b_txt, b_col)) = right_badge {
							text(c, left - 22. - badge_w, y + 5., badge_w, 11., b_col, b_txt, 1.);
						}
					}

					// ── Flat Hairline-Separated Right Table ──
					if self.missing {
						for (i, (parent, name, bytes)) in d.vanished.iter().skip(self.offset[1]).take(self.page).enumerate() {
							let y = TOP + i as f32 * ROW;
							let a = Go(*parent);
							if self.hover == Some(a) {
								c.rect(area(left, y, span, ROW - 1.), 0., p.panel, 0.);
							}
							c.rect(area(left, y + ROW - 1., span, 1.), 0., p.edge, 0.);
							self.hits.push((area(left, y, span, ROW), a));
							let where_ = if *parent == Id(0) {
								friendly_display_path(&t.root_path)
							} else {
								fit_path_middle(c, &d.path(*parent), 13., span - 240.)
							};
							text(c, left + 12., y + 4., span - 140., 13., p.ink, format!("{name}   ‹   {where_}"), 0.);
							text(c, right - 122., y + 4., 114., 13., p.rose, format!("-{}", size(*bytes)), 1.);
						}
					} else {
						let denom = t.allocated_bytes[self.root.0 as usize].max(1);
						let visible_rows: Vec<Id> = self.rows.iter().skip(self.offset[1]).take(self.page).copied().collect();
						for (i, n) in visible_rows.into_iter().enumerate() {
							let j = n.0 as usize;
							let y = TOP + i as f32 * ROW;
							let v = t.allocated_bytes[j];
							let dir = d.dir(n);
							let expandable = dir || d.is_unexpanded_vhdx(n);
							let is_vhdx_slack = Self::is_vhdx_slack_node(d, n);
							let caps = self.capabilities(d, n);
							let staged_archive = matches!(self.staged_action_for(n), Some(PlannedAction::MoveToArchive { .. }));
							let branch_staged = if caps.is_staged || caps.is_cleaned {
								0
							} else {
								self.basket_branch_bytes_for(n)
							};
							let show_cb = (caps.can_stage_delete || caps.is_staged || caps.is_partial) && !caps.is_cleaned;

							let a = Row(n);
							let active = Some(n) == self.selected;
							let hot = self.hover == Some(a)
								|| self.hover == Some(Go(n))
								|| self.hover == Some(Open(n))
								|| self.hover == Some(ToggleCheck(n))
								|| self.hover == Some(AskCompactVhdx(n))
								|| linked == Some(n);

							if caps.is_staged || caps.is_partial {
								c.rect(area(left, y, span, ROW - 1.), 0., p.sel, 0.);
								c.rect(area(left, y + 3., 3., ROW - 7.), 1.5, p.mint, 0.);
							} else if active || hot {
								c.rect(area(left, y, span, ROW - 1.), 0., if active { p.sel } else { p.panel }, 0.);
								if active {
									c.rect(area(left, y + 4., 3., ROW - 8.), 1.5, p.accent, 0.);
								}
							}
							c.rect(area(left, y + ROW - 1., span, 1.), 0., p.edge, 0.);

							if show_cb {
								draw_checkbox(
									self,
									c,
									area(left + 3., y + 2., 25., ROW - 4.),
									area(left + 6., y + 6., 18., 18.),
									ToggleCheck(n),
									caps.is_staged,
									caps.is_partial,
									p,
								);
							} else if !caps.is_cleaned && caps.is_protected {
								lock_icon(c, left + 8., y + 7., p.dim);
							}

							let row_hit_x = if show_cb { left + 30. } else { left };
							let open_slot = if expandable { 30. } else { 0. };
							let inline_action: Option<(f32, Action, &str, bool)> =
								if !caps.is_cleaned && self.job.is_none() && (active || hot) && name_w >= 216. {
									if caps.can_compact_vhdx_now {
										Some((92., AskCompactVhdx(n), i18n::msg(Msg::ItemCompactVhdxShort), true))
									} else if caps.can_stage_delete && !caps.is_staged && !caps.is_partial {
										Some((88., ToggleCheck(n), i18n::msg(Msg::ItemAddBasket), false))
									} else {
										None
									}
								} else {
									None
								};
							let inline_slot = inline_action.map_or(0., |(w_btn, _, _, _)| w_btn + 4.);

							if open_slot > 0. || inline_slot > 0. {
								let left_part_w = (left + name_w - open_slot - inline_slot - 2. - row_hit_x).max(28.);
								self.hits.push((area(row_hit_x, y, left_part_w, ROW), a));
								self.hits.push((area(left + name_w, y, span - name_w, ROW), a));
							} else {
								self.hits.push((area(row_hit_x, y, right - row_hit_x, ROW), a));
							}

							if let Some((w_btn, act_btn, lbl_btn, is_mint)) = inline_action {
								let btn_r = area(left + name_w - open_slot - w_btn - 2., y + 2., w_btn, ROW - 4.);
								if is_mint {
									draw_mint_cta(self, c, btn_r, act_btn, lbl_btn, p);
								} else {
									draw_button(self, c, btn_r, act_btn, lbl_btn, false, p);
								}
							}

							if expandable {
								let r = area(left + name_w - 30., y + 1., 28., ROW - 2.);
								self.hits.push((r, Open(n)));
								let over = self.hover == Some(Open(n));
								c.rect(r, 6., if over { p.accent } else { p.panel }, 0.);
								text(c, r.x, r.y - 1., r.w, 18., if over { p.on } else { p.blue }, "›", 0.5);
							}

							let mark = if caps.is_cleaned {
								p.dim
							} else if t.flags[j].contains(Flags::ACCESS_DENIED) {
								p.rose
							} else if caps.is_staged || caps.is_partial {
								p.mint
							} else if active || branch_staged > 0 {
								p.accent
							} else {
								p.blue
							};
							if dir {
								folder(c, left + 32., y + 7., mark);
							} else if d.is_unexpanded_vhdx(n) || is_vhdx_slack {
								disk_icon(c, left + 32., y + 7., p.accent);
							} else {
								c.rect(area(left + 35., y + 6., 12., 16.), 2., mark, 1.);
							}

							let base_name = if self.query.is_empty() {
								if is_vhdx_slack {
									format!("{}  (ext4.vhdx)", i18n::msg(Msg::StateVhdxSlack))
								} else {
									d.name(n).to_owned()
								}
							} else {
								fit_path_middle(c, &d.path(n), 13., (name_w - 64. - open_slot - inline_slot).max(60.))
							};
							let row_name = if caps.is_cleaned {
								format!("[{}] {base_name}", i18n::msg(Msg::ItemCleanedBadge))
							} else if staged_archive {
								format!("[{}] {base_name}", i18n::msg(Msg::BadgeMoveChecked))
							} else if caps.is_staged {
								format!("[{}] {base_name}", i18n::msg(Msg::BadgeChecked))
							} else if branch_staged > 0 {
								format!("{base_name}   (● −{})", size(branch_staged))
							} else {
								base_name
							};
							let row_txt_col = if caps.is_cleaned {
								p.dim
							} else if caps.is_staged || caps.is_partial {
								p.mint
							} else if hot || branch_staged > 0 {
								p.accent
							} else {
								p.ink
							};
							text(
								c,
								left + 56.,
								y + 4.,
								(name_w - 60. - open_slot - inline_slot).max(28.),
								13.,
								row_txt_col,
								row_name,
								0.,
							);

							if ratio > 0. {
								let frac = (v as f32 / denom as f32).min(1.);
								let track = area(name_end + 8., y + 11., (ratio - 64.).max(20.), 7.);
								c.rect(track, 3.5, p.panel, 0.);
								if frac > 0. {
									let bar_col = if caps.is_staged {
										p.mint
									} else if active {
										p.accent
									} else {
										p.blue
									};
									c.rect(track.local(0., 0., (track.w * frac).max(3.), 7.), 3.5, bar_col, 0.);
								}
								text(
									c,
									name_end + ratio - 52.,
									y + 4.,
									48.,
									11.5,
									if active { p.accent } else { p.dim },
									share(v, denom),
									1.,
								);
							}

							let is_cache = t.category[j] == ReclaimCategory::RegenerableCache;
							let age_str = age_with_temp(t.scanned_at_unix_secs, t.mtime_unix_secs[j], is_cache);
							if compare {
								let dv = d.delta(n);
								let dcol = match dv.cmp(&0) {
									std::cmp::Ordering::Greater => p.rose,
									std::cmp::Ordering::Less => p.mint,
									std::cmp::Ordering::Equal => p.dim,
								};
								text(c, right - 292., y + 4., 96., 13., p.ink, size(v), 1.);
								text(c, right - 192., y + 4., 96., 13., dcol, signed(dv), 1.);
								text(c, right - 92., y + 4., 84., 12., p.dim, age_str, 1.);
							} else {
								text(c, right - 196., y + 4., 98., 13., p.ink, size(v), 1.);
								text(c, right - 92., y + 4., 86., 12., p.dim, age_str, 1.);
							}
						}
					}

					for (k, x_bar, len) in [(0_usize, left - 15., self.tree_page), (1_usize, w - 16., self.page)] {
						let count = self.count(k);
						if count > len {
							let h_bar = len as f32 * ROW;
							let r = area(x_bar, TOP, 8., h_bar);
							c.rect(r, 4., p.panel, 0.);
							let thumb = (h_bar * len as f32 / count as f32).clamp(22., h_bar);
							let top = TOP + (h_bar - thumb) * self.offset[k] as f32 / (count - len) as f32;
							c.rect(area(x_bar, top, 8., thumb), 4., p.blue, 0.);
							self.tracks[k] = Some((r, thumb));
							self.hits.push((r, Track(k)));
						}
					}
				}
			}
		}

		// After the tabs, because each of them starts by discarding what can be clicked below the top bar.
		self.draw_refresh_status(c, w, status_y, p);

		// ── Floating Right-Click Context Menu ──
		if self.context_menu.is_some() && !executing_cleanup && self.modal == ModalKind::None {
			self.draw_context_menu(c, w, h, p);
		}

		// ── Dark-Scrim Modals & Live Execution Lockout Progress Card ──
		if executing_cleanup {
			self.hits.clear();
			self.tracks = [None, None];
			draw_scrim(c, w, h, eff_theme);
			self.draw_executing_progress_modal(c, w, h, p);
		} else if self.modal != ModalKind::None {
			self.hits.clear();
			self.tracks = [None, None];
			draw_scrim(c, w, h, eff_theme);
			self.draw_active_modal(c, w, h, p);
		}
	}
}

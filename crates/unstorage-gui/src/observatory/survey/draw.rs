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
//!   Floating right-click context menu.

use super::super::i18n::{self, Msg};
use super::*;
use unstorage_core::{CacheTemperature, ClassificationEvidence, friendly_display_path};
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
	pub const fn for_theme(theme: Theme) -> Self {
		let surface = theme.base();
		let sky = theme.atmosphere();
		let craft = theme.craft();
		let key = theme.gold_key();
		// Storage uses these colors for occupied space, warnings and reclaimable space.
		let (blue, rose, mint) = match theme {
			Theme::AnnularEclipse => (0x009c_b9f2, 0x00ff_8f8f, 0x006e_e7c8),
			Theme::LunarEclipse => (0x00c3_adff, 0x00ff_adbf, 0x0076_ecc4),
			Theme::MidnightSun => (0x003f_68a8, 0x00a6_2c4d, 0x0015_7a5e),
		};
		Self {
			bg: sky.base,
			panel: craft.panel,
			raised: craft.panel_raised,
			ink: surface.text,
			dim: surface.secondary,
			accent: craft.selection_bar,
			on: match theme {
				Theme::MidnightSun => craft.panel,
				Theme::AnnularEclipse | Theme::LunarEclipse => key.ink,
			},
			sel: craft.selection_fill,
			edge: craft.edge,
			edge_hi: craft.edge_highlight,
			hairline: sky.header_hairline,
			hatch: sky.hatch,
			star: sky.star,
			glow_a: sky.glow_a,
			glow_b: sky.glow_b,
			glow_c: sky.glow_c,
			glow_strength: sky.glow_strength,
			panel_alpha: craft.panel_alpha,
			gk_socket: key.socket,
			gk_top: key.face_top,
			gk_bot: key.face_bottom,
			gk_spec: key.specular,
			gk_bevel: key.bevel,
			gk_tick: key.tick,
			gk_ink: key.ink,
			blue,
			rose,
			mint,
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
	for (x, y, r) in [
		(0.10, 0.24, 4.),
		(0.14, 0.29, 2.),
		(0.77, 0.12, 5.),
		(0.80, 0.105, 2.),
		(0.63, 0.85, 3.),
	] {
		draw_four_point_star(c, w * x, h * y, r, r * 0.26, p.star, 0.55);
	}
	c.radial_gradient(w * 0.14, h * 0.16, w * 0.62, h * 0.56, p.glow_a, base_a * 1.15, p.bg, 0.);
	c.radial_gradient(w * 0.88, h * 0.22, w * 0.58, h * 0.52, p.glow_b, base_a * 1.05, p.bg, 0.);
	c.radial_gradient(w * 0.62, h * 0.88, w * 0.60, h * 0.54, p.glow_c, base_a * 0.95, p.bg, 0.);
}

pub(super) fn draw_glass_surface(c: &mut Canvas<'_>, r: Bounds, radii: [f32; 4], tier: u8, hero: bool, theme: Theme, p: Palette) {
	if tier <= 1 {
		c.rect(r, radii[0], p.panel, 0.);
		c.rect(r, radii[0], p.edge, 1.);
		return;
	}
	let alpha = if tier == 2 { 0.94 } else { f32::from(p.panel_alpha) / 255. };
	c.rect_radii_alpha(r, radii, p.panel, alpha, 0.);
	// Only apply per-pixel 135-deg sheen gradient on focal Hero/Dock cards to keep giant container panels fast on CPU.
	if hero && tier >= 3 {
		let sheen_a = if theme == Theme::MidnightSun { 0.16 } else { 0.085 };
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

pub(super) fn draw_scrim(c: &mut Canvas<'_>, w: f32, h: f32, theme: Theme) {
	let px = [if theme == Theme::MidnightSun {
		0x001b_142e_u32
	} else {
		0x0006_0914_u32
	}];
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
				if s.effective_theme() == Theme::MidnightSun { 0.24 } else { 0.34 },
				0.,
			);
		}
	} else if s.visual_tier >= 3 {
		let bg = if hot { p.sel } else { p.raised };
		c.rect_radii_alpha(draw_r, [radius; 4], bg, if hot { 0.96 } else { 0.80 }, 0.);
		if draw_r.w > radius * 2. {
			c.line(
				draw_r.x + radius,
				draw_r.y + 1.,
				draw_r.right() - radius,
				draw_r.y + 1.,
				1.,
				p.edge_hi,
				0.6,
			);
		}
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
				if s.effective_theme() == Theme::MidnightSun { 0.14 } else { 0.24 },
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

fn draw_brand_icon(c: &mut Canvas<'_>, r: Bounds, theme: Theme, tier: u8, p: Palette) {
	if tier >= 2 {
		c.glow_radii(
			r,
			[7.; 4],
			if tier >= 3 { 5. } else { 3.5 },
			p.hairline,
			if theme == Theme::MidnightSun { 0.16 } else { 0.24 },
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
			Cancel, ClearBasket, Close, Compare, EditArchiveDest, Find, Load, Save, Scan, ShowBasket, ShowCustody, ShowDisk, ShowHistory,
			ShowInsights, ShowLocations, ShowSettings, Submit,
		};
		let eff_theme = self.effective_theme();
		let p = Palette::for_theme(eff_theme);
		let tier = self.visual_tier;
		self.atlas.ring = None;
		self.hits.clear();
		self.ime_spot = None;
		self.track = None;
		if tier >= 2 && self.cache_atmosphere {
			let (pw, ph, scale) = c.geometry();
			let key = (pw, ph, eff_theme, tier, scale.to_bits());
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
				Action::Files(super::library::Cmd::Zip) => (
					super::library::tr("照合", "Compare"),
					super::library::tr(
						"このフォルダーと照合する ZIP の絶対パス（展開・書き込みなし）",
						"Absolute ZIP path to compare with this folder without extracting files",
					),
				),
				Action::Files(super::library::Cmd::Reference) => {
					if i18n::is_ja() {
						("内容を照合", "残すフォルダーの絶対パス（配下の同サイズのファイルを読みます）")
					} else {
						("Compare", "Absolute folder path to keep. Reads same-size files recursively.")
					}
				}
				Action::Files(super::library::Cmd::Bench(_)) => (
					super::library::tr("変更", "Set folder"),
					super::library::tr("既存フォルダーの絶対パス", "Full path of existing folder"),
				),
				Action::Files(super::library::Cmd::SaveRoutine(_)) => (
					super::library::tr("保存", "Save"),
					super::library::tr("このフォルダーで繰り返し使う条件の名前", "Name this rule for the current folder"),
				),
				Action::Files(super::library::Cmd::Named) => {
					if i18n::is_ja() {
						("プレビュー", "サブフォルダー名 | *.pdf")
					} else {
						("Preview", "Subfolder | *.pdf")
					}
				}
				Find => (i18n::msg(Msg::EditFindBtn), i18n::msg(Msg::EditFindHint)),
				Save => (i18n::msg(Msg::EditSaveBtn), i18n::msg(Msg::EditSaveHint)),
				Compare => (i18n::msg(Msg::EditDiffBtn), i18n::msg(Msg::EditDiffHint)),
				Action::Commands => (
					library::tr("実行", "Run"),
					library::tr("操作を検索 · Ctrl+K", "Find a command · Ctrl+K"),
				),
				Action::RestoreAs(_) => (
					library::tr("ここに戻す", "Restore here"),
					library::tr("同一ドライブの絶対パス（名前を含む）", "Full path including name on the same drive"),
				),
				Action::EditGoal => (i18n::msg(Msg::GoalApply), i18n::msg(Msg::GoalHint)),
				EditArchiveDest | Action::StageArchive(_) | Action::StageArchiveInsight(_) => {
					(i18n::msg(Msg::EditArchiveBtn), i18n::msg(Msg::EditArchiveHint))
				}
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
				let width = if w >= 1180. { 116. } else { 96. };
				let root = Id(0);
				draw_step_button(
					self,
					c,
					area(144., 9., width, 32.),
					Action::Files(library::Cmd::Open(root, library::Mode::Folder)),
					if i18n::is_ja() { "ファイル整理" } else { "Organize" },
					self.browsing(),
					p,
				);
				let track_x = 150. + width;
				let track_w = (step1_w + step2_w + step3_w + 34.).min((rx - track_x - 10.).max(320.));
				let s1_w = step1_w.min(track_w * 0.31);
				let s2_w = step2_w.min(track_w * 0.27);
				let s3_w = (track_w - s1_w - s2_w - 30.).max(130.);
				c.rect(area(track_x, 7., track_w, 36.), 8., p.bg, 0.);

				let no_modal = self.modal == ModalKind::None;
				// The list is a detail view of the disc, so both light up the first step.
				let looking = !self.browsing() && matches!(self.active_tab, WorkspaceTab::Disk | WorkspaceTab::Explorer);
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

		if self.editing == Some(Action::Commands) {
			self.draw_commands(c, w, h, p);
			return;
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
		} else if self.browsing() {
			if self.files.preview() {
				if i18n::is_ja() {
					"行をクリックして対象を切替　·　Esc で一覧へ"
				} else {
					"Click rows to include or skip · Esc returns to the folder"
				}
			} else if i18n::is_ja() {
				"Shift＋見出しで複数列を並べ替え　·　Ctrl+F で検索　·　F5 で再走査"
			} else {
				"Shift-click headers to sort by multiple columns · Ctrl+F to find · F5 to rescan"
			}
		} else if self.active_tab == WorkspaceTab::Disk {
			i18n::msg(Msg::FooterHintDisc)
		} else if self.active_tab == WorkspaceTab::Explorer {
			i18n::msg(match self.listing {
				Listing::Folders | Listing::Files | Listing::FilesIn(_) | Listing::Remaining => Msg::FooterHintList,
				Listing::Groups => Msg::GroupFooter,
				Listing::Library | Listing::Search => Msg::FooterHintSearch,
				Listing::Gone => Msg::FooterHintMissing,
			})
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
			WorkspaceTab::Basket => self.draw_step3_basket_studio(c, w, h, self.basket_offset, self.deletes_directly(), p),
			WorkspaceTab::Disk => self.draw_disc_tab(c, w, h, p),
			WorkspaceTab::Custody => self.draw_custody_tab(c, w, h, p),
			WorkspaceTab::History => self.draw_history_tab(c, w, h, p),
			WorkspaceTab::Settings => self.draw_settings_tab(c, w, h, p),
			WorkspaceTab::Suggestions | WorkspaceTab::Explorer => {
				// ── Persistent Bottom Basket Recovery Dock (`y = footer .. footer + 62`) ──
				let basket_count = self.basket_exact.len();
				let (gain, _) = self.estimate.gains(self.deletes_directly());
				let (vol_total, free_now) = self.effective_volume_info(d);
				let dock_r = area(12., footer, w - 24., 62.);
				if basket_count > 0 {
					let dock_radii = if tier >= 3 { [6., 18., 6., 6.] } else { [8.; 4] };
					draw_glass_surface(c, dock_r, dock_radii, tier, true, eff_theme, p);
					let info_w = (w - 404.).max(220.);
					let head = i18n::fmt(
						Msg::DockSelectedHeadFmt,
						&[("n", &basket_count.to_string()), ("gain", &size(self.staged_total_bytes))],
					);
					text(c, 24., footer + 7., info_w, 13.5, p.mint, head, 0.);

					let label = self.estimate.label(self.deletes_directly());
					let bar_x = 24. + (info_w * 0.80).min(620.);
					text(c, 24., footer + 33., bar_x - 34., 12., p.ink, label, 0.);
					if vol_total > 0 {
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
										if eff_theme == Theme::MidnightSun { 0.16 } else { 0.28 },
									);
									c.rect_radii_gradient(gain_r, radii, p.mint, mix_rgb(p.mint, 0x00ff_ffff, 0.22), 0., 1.);
								}
							}
						}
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
						draw_mint_cta(
							self,
							c,
							area(w - 282., footer + 9., 258., 44.),
							ShowBasket,
							i18n::msg(Msg::ToBasketBtn),
							p,
						);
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
				}

				if self.active_tab == WorkspaceTab::Suggestions {
					self.draw_tidy_tab(c, w, h, p);
				} else {
					self.draw_list_tab(c, w, footer, p);
				}
			}
		}

		// After the tabs, because each of them starts by discarding what can be clicked below the top bar.
		self.draw_refresh_status(c, w, status_y, p);

		if matches!(
			self.editing,
			Some(Action::RestoreAs(_) | Action::EditGoal | EditArchiveDest | Action::StageArchive(_) | Action::StageArchiveInsight(_))
		) {
			self.hits.retain(|(_, a)| matches!(a, Submit | Close));
			self.track = None;
		}
		if self.editing == Some(Find) {
			self.hits.retain(|(_, a)| matches!(a, Submit | Close));
			self.track = None;
			c.rect(area(0., 50., w, 76.), 0., p.panel, 0.);
			let mut x = 18.;
			for (preset, label, width) in [
				("ext:zip,7z,rar,tar,gz", i18n::msg(Msg::FilterTypes), 120.),
				("ext:mp4,mkv,mov,webm,avi", i18n::msg(Msg::FilterVideo), 96.),
				("min:1GiB", "≥ 1 GiB", 104.),
				("max:100MiB", "≤ 100 MiB", 112.),
				("before:", i18n::msg(Msg::FilterOlder), 148.),
				("since:", i18n::msg(Msg::FilterRecent), 148.),
			] {
				draw_button(self, c, area(x, 58., width, 30.), Action::FilterPreset(preset), label, false, p);
				x += width + 10.;
			}
			draw_button(
				self,
				c,
				area(x, 58., 140., 30.),
				Action::Across,
				library::tr("全記録を検索", "All records"),
				false,
				p,
			);
			if let Some(d) = &self.data
				&& self.find_scope != breakdown::Scope::default()
			{
				let caption = fit_path_middle(c, &format!("{}   {}", self.finder.label, self.find_scope.label(d)), 12., w - 230.);
				text(c, 18., 94., w - 230., 12., p.accent, caption, 0.);
				draw_button(
					self,
					c,
					area(w - 184., 90., 166., 28.),
					Action::SearchAll,
					i18n::msg(Msg::ScopeEntireScan),
					false,
					p,
				);
			} else {
				text(
					c,
					18.,
					94.,
					w - 36.,
					12.,
					p.ink,
					if self.finder.label.is_empty() {
						i18n::msg(Msg::FilterHint).to_owned()
					} else {
						format!("{}     and:…   not:…   kana:…   ||   ext:…", self.finder.label)
					},
					0.,
				);
			}
			if let Some((_, hits, start)) = &self.finder.records {
				let blocked = self.blocks_record_switch();
				let y = 126.;
				c.rect(area(0., y, w, 248.), 0., p.panel, 0.);
				let label = if blocked {
					library::tr(
						"切替前にバスケットと更新を確認してください",
						"Resolve Basket and refresh before switching",
					)
				} else {
					library::tr("場所ごとの最新記録 · ファイルのみ", "Latest record per location · files only")
				};
				text(c, 18., y, w - 210., 13., p.ink, format!("{label}  ({})", hits.len()), 0.);
				self.hits.retain(|(b, _)| b.y < y);
				for (i, item) in hits.iter().enumerate().skip(*start).take(6) {
					let b = area(18., y + 33. + (i - *start) as f32 * 34., w - 36., 31.);
					if !blocked && item.available {
						self.hits.push((b, Action::RecordHit(i)));
					}
					c.rect(
						b,
						5.,
						if self.hover == Some(Action::RecordHit(i)) {
							p.sel
						} else {
							p.raised
						},
						0.,
					);
					let line = fit_path_middle(c, &item.label, 13., b.w - 18.);
					text(
						c,
						26.,
						b.y + 6.,
						b.w - 18.,
						13.,
						if item.available { p.ink } else { p.rose },
						line,
						0.,
					);
				}
				let prev = *start > 0;
				let next = *start + 6 < hits.len();
				if prev {
					draw_button(self, c, area(w - 164., y, 66., 27.), Action::RecordPage(false), "←", false, p);
				}
				if next {
					draw_button(self, c, area(w - 88., y, 66., 27.), Action::RecordPage(true), "→", false, p);
				}
			}
		}

		// ── Floating Right-Click Context Menu ──
		if self.context_menu.is_some() && !executing_cleanup && self.modal == ModalKind::None {
			self.draw_context_menu(c, w, h, p);
		}

		// ── Dark-Scrim Modals & Live Execution Lockout Progress Card ──
		if executing_cleanup {
			self.hits.clear();
			self.track = None;
			draw_scrim(c, w, h, eff_theme);
			self.draw_executing_progress_modal(c, w, h, p);
		} else if self.modal != ModalKind::None {
			self.hits.clear();
			self.track = None;
			draw_scrim(c, w, h, eff_theme);
			self.draw_active_modal(c, w, h, p);
		}
	}
}

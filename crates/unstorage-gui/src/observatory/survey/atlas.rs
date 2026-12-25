//! A proportional, four-generation view with `JA/EN` localization.
//! Layout is independent of sorting, scroll position, and theme switching.

use super::super::i18n::{self, Msg};
use super::draw::{share, text};
use super::*;
use unuit_canvas::{PixelGrid, Rgb, mix_rgb};

#[derive(Default)]
pub(super) struct Atlas {
	pub folded: bool,
	root: Option<Id>,
	bands: Vec<Band>,
	preview: Option<Id>,
	leaders: Vec<Id>,
	sky: Vec<u32>,
	key: (usize, usize, usize),
}

struct Band {
	node: Id,
	level: usize,
	x: f64,
	width: f64,
}

pub(super) fn place(leaders: &[Id], sizes: &[u64], i: usize) -> usize {
	let v = sizes[leaders[i].0 as usize];
	1 + leaders[..i].partition_point(|n| sizes[n.0 as usize] > v)
}

pub(super) fn invalidate(atlas: &mut Atlas) {
	atlas.root = None;
	atlas.preview = None;
}

fn rank_badge(c: &mut Canvas<'_>, x: f32, y: f32, rank: usize, ink: u32, dark: u32) {
	let (metal, shadow) = match rank {
		1 => (0x00ff_d45f, 0x0093_5716),
		2 => (0x00e1_edff, 0x0053_6c92),
		3 => (0x00ff_af77, 0x0090_482d),
		_ => {
			let lbl = i18n::fmt(Msg::AtlasRankFmt, &[("r", &rank.to_string())]);
			text(c, x, y + 1., 28., 13., ink, lbl, 0.5);
			return;
		}
	};
	for (i, dx) in [5., 15.].into_iter().enumerate() {
		for j in 0..7 {
			let drift = (j as f32) * if i == 0 { -0.38 } else { 0.38 };
			c.rect(area(x + dx + drift, y + 18. + j as f32, 7., 1.1), 0., metal, 0.);
		}
	}
	c.circle(x + 13.5, y + 11.5, 11.5, shadow, 1., 0.);
	c.circle(x + 13.5, y + 10.5, 11.5, metal, 1., 0.);
	c.circle(x + 13.5, y + 10.5, 9.2, blend(metal, shadow, 0.52), 1., 1.1);
	c.rect_radii_alpha(area(x + 8., y + 1.5, 11., 1.8), [1.; 4], 0x00ff_f9f2, 0.85, 0.);
	text(c, x + 2., y - 1., 23., 13., dark, rank.to_string(), 0.5);
}

fn blend(a: u32, b: u32, k: f32) -> u32 {
	let f = (k.clamp(0., 1.) * 256.) as u32;
	let pair = 0xff_00_ff;
	let g = 0xff_00;
	((((a & pair) * (256 - f) + (b & pair) * f) >> 8) & pair) | ((((a & g) * (256 - f) + (b & g) * f) >> 8) & g)
}

fn hash(n: usize) -> usize {
	let mut a = (n as u32).wrapping_mul(0x9e37_79b1);
	a = (a ^ (a >> 16)).wrapping_mul(0x85eb_ca77);
	(a ^ (a >> 13)) as usize
}

fn ridge(x: f32, points: &[f32]) -> f32 {
	let t = x * (points.len() - 1) as f32;
	let i = (t as usize).min(points.len() - 2);
	points[i] + (points[i + 1] - points[i]) * (t - i as f32)
}

fn landscape(w: usize, h: usize, theme: usize) -> Vec<u32> {
	let [zenith, sky, line, sun, far, hill, near, ground] = match theme {
		1 => [
			0x002b_235b,
			0x0069_50a8,
			0x00ff_9db7,
			0x00ff_e0c9,
			0x00a4_75c4,
			0x0064_499b,
			0x0042_3177,
			0x0021_1a3c,
		],
		2 => [
			0x00dc_c9ff,
			0x00fa_e7fa,
			0x00ff_c1a2,
			0x00ff_ffef,
			0x00ce_a8e1,
			0x00b3_95d6,
			0x008e_78bf,
			0x0051_467f,
		],
		_ => [
			0x0014_1d3b,
			0x0036_4483,
			0x00ff_ae65,
			0x00ff_d766,
			0x0080_6793,
			0x0041_4980,
			0x0021_3158,
			0x0010_1627,
		],
	};
	let mut pixels = vec![0; w * h];
	let r = h as f32 * 0.173;
	for i in 0..w {
		let x = i as f32 / w as f32;
		let u = (x - 0.77) * w as f32;
		let rough = ((hash(i * 7) % 7) as f32 - 3.) * 0.0014;
		let peaks = ridge(
			x,
			&[
				0.8, 0.76, 0.78, 0.69, 0.74, 0.65, 0.71, 0.62, 0.55, 0.6, 0.51, 0.595, 0.565, 0.635, 0.585, 0.51, 0.53, 0.38,
			],
		) + rough;
		let middle = ridge(
			x,
			&[0.85, 0.89, 0.8, 0.76, 0.82, 0.7, 0.74, 0.68, 0.73, 0.675, 0.69, 0.62, 0.57, 0.49],
		) + rough;
		let slope = ridge(x, &[0.87, 0.81, 0.8, 0.86, 0.85, 0.81, 0.79, 0.76, 0.77, 0.71, 0.69, 0.63]) + rough;
		let block = (x * 57.) as usize;
		let skyline = 0.946 - (hash(block) % 13) as f32 * 0.008 - if block == 40 { 0.125 } else { 0. };
		for j in 0..h {
			let y = j as f32 / h as f32;
			let v = (y - 0.4) * h as f32;
			let dist = (u * u + v * v).sqrt();
			let mut color = blend(zenith, sky, y * 1.6);
			color = blend(color, line, (1. - (y - 0.635).abs() * 3.1).max(0.) * x.min(0.95));
			color = blend(color, sun, 0.36 * (1. - dist / (r * 2.5)).max(0.).powi(2));
			if dist < r + 1. {
				color = blend(color, blend(sun, 0x00ff_fff0, 0.32 - v / r * 0.25), (r + 1. - dist).min(1.));
				if theme != 2 {
					let shade = ((u - r * 0.21).powi(2) + (v + r * 0.19).powi(2)).sqrt();
					color = blend(color, blend(zenith, sky, 0.32 + y * 0.5), r * 0.92 - shade);
				}
			}
			if y > peaks {
				color = blend(far, line, 0.42 * (1. - (y - peaks) * 9.).max(0.));
			}
			if y > middle {
				color = blend(hill, far, 0.7 * (y - middle) * 5.);
			}
			if y > slope {
				color = near;
			}
			if y > skyline {
				color = ground;
				if (x * 57.).fract() > 0.25
					&& (x * 114.).fract() > 0.45
					&& (y * 46.).fract() > 0.55
					&& hash(block * 51 + (y * 46.) as usize) % 7 < 2
				{
					color = blend(ground, sun, 0.84);
				}
			}
			pixels[j * w + i] = color;
		}
	}
	for i in 1..74 {
		let x = hash(i) % w;
		let y = hash(i + 100) % (h / 2).max(1);
		if x < w / 2 || ((x as f32 / w as f32 - 0.77).abs() < 0.11 && y > h / 5) {
			continue;
		}
		let a = y * w + x;
		pixels[a] = blend(pixels[a], 0x00ff_ffff, 0.74);
	}
	pixels
}

impl Atlas {
	fn branch(&mut self, d: &Data, parent: Id, level: usize, start: f64, width: f64) {
		let total = d.t.allocated_bytes[parent.0 as usize];
		if total == 0 || level == 4 || d.hidden[parent.0 as usize] {
			return;
		}
		let mut children: Vec<_> =
			d.t.children_of(parent)
				.filter_map(|n| {
					let v = d.t.allocated_bytes[n.0 as usize];
					let span = width * v as f64 / total as f64;
					(span >= 0.005).then_some((n, span))
				})
				.collect();
		children.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.0.cmp(&b.0.0)));
		let mut x = start;
		for (n, span) in children {
			self.bands.push(Band {
				node: n,
				level,
				x,
				width: span,
			});
			if d.dir(n) {
				self.branch(d, n, level + 1, x, span);
			}
			x += span;
		}
	}

	#[allow(clippy::too_many_arguments)]
	pub fn paint(
		&mut self,
		c: &mut Canvas<'_>,
		b: Bounds,
		split: f32,
		dpi: f32,
		theme: usize,
		tier: u8,
		view: View,
		d: &Data,
		root: Id,
		selected: Option<Id>,
		hover: Option<Action>,
		press: Option<Action>,
		effective_free: u64,
		staged_total: u64,
		basket_exact: &HashMap<Id, PlannedAction>,
		basket_branch: &HashMap<Id, u64>,
		hits: &mut Vec<(Bounds, Action)>,
	) {
		let [ink, dim, accent, dark, base] = match theme {
			1 => [0x00ff_f3de, 0x00dd_d0e6, 0x00ff_ce46, 0x0028_1622, 0x0035_2950],
			2 => [0x0016_1b33, 0x0053_506a, 0x009e_5610, 0x0024_1409, 0x00ed_e3d5],
			_ => [0x00ff_f6e7, 0x00c1_c5db, 0x00ff_cf39, 0x0016_1a33, 0x0019_243e],
		};
		let mint = if theme == 2 { 0x0015_7a5e } else { 0x006e_e7c8 };
		let colors = match theme {
			1 => [0x00ff_c5d8, 0x00de_b5ff, 0x00b4_b2ff, 0x00a1_c7f6],
			2 => [0x00f3_c697, 0x00b8_d7f2, 0x00e9_d2a2, 0x00c6_dcc5],
			_ => [0x00ff_cf61, 0x00ff_b38e, 0x00a6_c6ec, 0x007e_c8c8],
		};
		let fusion = view == View::Fusion;
		let sky_end = if fusion { (b.w * 0.20).clamp(248., split) } else { split };
		let card = area(16., b.y + 4., sky_end - 34., b.h - 12.);
		let x = (card.x.max(0.) * dpi).round() as usize;
		let y = (card.y.max(0.) * dpi).round() as usize;
		let r = (card.right().max(0.) * dpi).round() as usize;
		let t = (card.bottom().max(0.) * dpi).round() as usize;
		let (w, h) = (r.saturating_sub(x), t.saturating_sub(y));
		if w > 0 && h > 0 {
			if self.key != (w, h, theme) {
				self.sky = landscape(w, h, theme);
				self.key = (w, h, theme);
			}
			if let (Ok(rgb), Ok(x), Ok(y)) = (Rgb::new(&self.sky, w, h, w), i32::try_from(x), i32::try_from(y)) {
				c.blit_pixels(rgb, [x, y]);
				if tier >= 2 {
					c.rect_radii_alpha(card, [0.; 4], 0x00ff_ffff, if theme == 2 { 0.35 } else { 0.16 }, 1.);
				}
			}
		}
		for (u, v, s) in [(0.59, 0.27, 18.), (0.92, 0.12, 13.), (0.49, 0.13, 10.)] {
			text(
				c,
				card.x + card.w * u,
				card.y + card.h * v,
				22.,
				s,
				if theme == 2 { accent } else { ink },
				"✦",
				0.,
			);
		}
		let tree = &d.t;
		let free = effective_free;
		let show_free = tree.volume_total_bytes > 0;
		text(
			c,
			card.x + 14.,
			card.y + 9.,
			card.w * 0.68,
			13.,
			ink,
			if show_free {
				i18n::msg(Msg::AtlasFreeTitle)
			} else {
				i18n::msg(Msg::AtlasTotalTitle)
			},
			0.,
		);
		text(
			c,
			card.x + 13.,
			card.y + 32.,
			card.w * 0.72,
			if sky_end < 320. { 22. } else { 26. },
			ink,
			size(if show_free { free } else { tree.allocated_bytes[0] }),
			0.,
		);
		text(
			c,
			card.x + 14.,
			card.y + 66.,
			card.w * 0.84,
			12.5,
			if show_free && staged_total > 0 { mint } else { ink },
			if show_free && staged_total > 0 {
				let after = free.saturating_add(staged_total).min(tree.volume_total_bytes);
				i18n::fmt(Msg::AtlasAfterFmt, &[("after", &size(after)), ("gain", &size(staged_total))])
			} else if show_free {
				i18n::fmt(Msg::AtlasShareFmt, &[("pct", &share(free, tree.volume_total_bytes))])
			} else {
				i18n::fmt(Msg::AtlasItemsFmt, &[("n", &tree.len().to_string())])
			},
			0.,
		);
		if show_free {
			let grid = PixelGrid::new(dpi);
			let raw_track = card.local(15., 94., card.w * 0.50, 6.);
			let track = grid.map_or(raw_track, |g| g.snap(raw_track));
			c.rect(track, 3., if theme == 2 { 0x00ba_a6d4 } else { 0x0032_3055 }, 0.);
			let f = (free as f32 / tree.volume_total_bytes as f32).min(1.);
			let w_now = track.w * f;
			let now_r_raw = track.local(0., 0., w_now, track.h);
			let now_r = grid.map_or(now_r_raw, |g| g.snap(now_r_raw));
			if now_r.w > 0.5 {
				let radii = if staged_total > 0 { [3., 0., 0., 3.] } else { [3.; 4] };
				if tier <= 1 {
					c.rect_radii_alpha(now_r, radii, accent, 1., 0.);
				} else {
					c.rect_radii_gradient(now_r, radii, accent, mix_rgb(accent, 0x00ff_ffff, 0.18), 0., 1.);
				}
			}
			if staged_total > 0 {
				let g = (staged_total as f32 / tree.volume_total_bytes as f32).min(1. - f);
				if g > 0. {
					let gx = if now_r.w > 0.5 { now_r.right() } else { track.x };
					let gain_r_raw = area(gx, track.y, (track.w * g).max(4.).min(track.right() - gx), track.h);
					let gain_r = grid.map_or(gain_r_raw, |g| g.snap(gain_r_raw));
					let radii = if now_r.w > 0.5 { [0., 3., 3., 0.] } else { [3.; 4] };
					if tier <= 1 {
						c.rect_radii_alpha(gain_r, radii, mint, 1., 0.);
					} else {
						c.glow_radii(gain_r, radii, 3.5, mint, if theme == 2 { 0.18 } else { 0.30 });
						c.rect_radii_gradient(gain_r, radii, mint, mix_rgb(mint, 0x00ff_ffff, 0.22), 0., 1.);
					}
				}
			}
		}
		if view == View::Bars {
			return;
		}
		let lens = fusion || view == View::Lens;
		if lens {
			let preview_root = selected.unwrap_or(root);
			if self.preview != Some(preview_root) {
				self.preview = Some(preview_root);
				self.leaders.clear();
				if d.dir(preview_root) {
					for id in tree.children_of(preview_root) {
						let v = tree.allocated_bytes[id.0 as usize];
						if v == 0 {
							continue;
						}
						let i = self.leaders.partition_point(|n| tree.allocated_bytes[n.0 as usize] >= v);
						if i < 6 {
							self.leaders.insert(i, id);
							self.leaders.truncate(6);
						}
					}
				}
			}
		}
		let split = if fusion {
			let divider = (b.w * 0.49).max(sky_end + 275.);
			self.chart(
				c,
				area(0., b.y, divider + 10., b.h),
				sky_end,
				dpi,
				tier,
				d,
				root,
				selected,
				hover,
				press,
				basket_exact,
				basket_branch,
				hits,
				colors,
				[ink, dim, accent, dark, base],
				mint,
				true,
			);
			divider
		} else {
			split
		};

		let target_root = if lens { selected.unwrap_or(root) } else { root };
		if lens && !d.dir(target_root) {
			let i = target_root.0 as usize;
			let v = tree.allocated_bytes[i];
			let p = tree.parent[i].0 as usize;
			text(
				c,
				split + 10.,
				b.y + 9.,
				b.w - split - 48.,
				17.,
				accent,
				i18n::fmt(Msg::AtlasFileFmt, &[("name", d.name(target_root))]),
				0.,
			);
			for (j, (label, den)) in [
				(i18n::msg(Msg::AtlasInParent), tree.allocated_bytes[p]),
				(i18n::msg(Msg::AtlasInRoot), tree.allocated_bytes[0]),
			]
			.into_iter()
			.enumerate()
			{
				let y = b.y + 51. + j as f32 * 39.;
				text(c, split + 10., y, 170., 14., ink, format!("{label}   {}", share(v, den)), 0.);
				let r = area(split + 174., y + 4., b.w - split - 210., 14.);
				c.rect(r, 5., base, 0.);
				c.rect(
					r.local(0., 0., r.w * (v as f32 / den.max(1) as f32).min(1.), r.h),
					5.,
					colors[j],
					0.,
				);
			}
			return;
		}
		if lens {
			let caption = if let Some(Action::Tile(id)) = hover
				&& self.leaders.contains(&id)
			{
				format!(
					"{}   ›   {}    ·    {}",
					d.name(target_root),
					d.name(id),
					if d.dir(id) || d.is_unexpanded_vhdx(id) {
						i18n::msg(Msg::AtlasOpen)
					} else {
						i18n::msg(Msg::AtlasLocate)
					}
				)
			} else if self.leaders.is_empty() {
				i18n::fmt(Msg::AtlasNoChildren, &[("name", d.name(target_root))])
			} else {
				i18n::fmt(
					Msg::AtlasTopFmt,
					&[("name", d.name(target_root)), ("n", &self.leaders.len().to_string())],
				)
			};
			text(c, split + 4., b.y + 1., b.w - split - 30., 14., ink, caption, 0.);
			let cols = if self.leaders.len() == 4 {
				2
			} else {
				self.leaders.len().clamp(1, 3)
			};
			let rows = self.leaders.len().div_ceil(cols).max(1);
			let cw = (b.w - split - 18.) / cols as f32;
			let ch = (b.h - 35.) / rows as f32;
			let den = tree.allocated_bytes[target_root.0 as usize];
			for (i, &id) in self.leaders.iter().enumerate() {
				let v = tree.allocated_bytes[id.0 as usize];
				let key = Action::Tile(id);
				let hot = hover == Some(key);
				let cell = area(split + (i % cols) as f32 * cw, b.y + 31. + (i / cols) as f32 * ch, cw - 6., ch - 5.);
				hits.push((cell, key));
				let is_staged = basket_exact.contains_key(&id);
				let has_staged_child = !is_staged && basket_branch.get(&id).copied().unwrap_or(0) > 0;
				let color = colors[i % cols];
				let wash = if is_staged {
					blend(base, mint, if hot { 0.42 } else { 0.24 })
				} else {
					blend(base, color, if hot { 0.39 } else { 0.14 })
				};
				if tier <= 1 {
					c.rect(cell, 9., wash, 0.);
				} else {
					if hot {
						c.glow_radii(cell, [9.; 4], 4., accent, if theme == 2 { 0.14 } else { 0.22 });
					} else if is_staged {
						c.glow_radii(cell, [9.; 4], 3.5, mint, if theme == 2 { 0.14 } else { 0.22 });
					}
					c.rect_radii_alpha(cell, [9.; 4], wash, if tier >= 3 { 0.80 } else { 0.94 }, 0.);
					if tier >= 3 {
						c.rect_radii_alpha(
							area(cell.x + 10., cell.y + 1., (cell.w - 20.).max(4.), 1.),
							[0.; 4],
							0x00ff_ffff,
							if theme == 2 { 0.55 } else { 0.26 },
							0.,
						);
					}
				}
				if hot {
					c.rect(cell, 9., accent, if press == hover { 3. } else { 1.5 });
				} else if is_staged || has_staged_child {
					c.rect(cell, 9., mint, if is_staged { 2. } else { 1.2 });
				}
				let y = cell.y + (cell.h - 54.) * 0.5;
				let rank = place(&self.leaders, &tree.allocated_bytes, i);
				rank_badge(c, cell.x + 7., y + 1., rank, ink, dark);
				let title = if is_staged || has_staged_child {
					format!("● {}", d.name(id))
				} else {
					d.name(id).to_owned()
				};
				text(c, cell.x + 38., y, cell.w - 60., 14., if is_staged { mint } else { ink }, title, 0.);
				text(
					c,
					cell.right() - 26.,
					y - 3.,
					22.,
					18.,
					ink,
					if d.dir(id) || d.is_unexpanded_vhdx(id) { "›" } else { "↗" },
					0.5,
				);
				text(c, cell.x + 11., y + 25., cell.w - 89., 13., ink, size(v), 0.);
				text(c, cell.right() - 79., y + 25., 68., 13., ink, share(v, den), 1.);
				let rail = area(cell.x + 10., cell.bottom() - 8., cell.w - 20., 4.);
				c.rect(rail, 2., base, 0.);
				c.rect(
					rail.local(0., 0., rail.w * (v as f32 / den.max(1) as f32).min(1.), 4.),
					2.,
					if theme == 2 { accent } else { color },
					0.,
				);
			}
			return;
		}
		self.chart(
			c,
			b,
			split,
			dpi,
			tier,
			d,
			root,
			selected,
			hover,
			press,
			basket_exact,
			basket_branch,
			hits,
			colors,
			[ink, dim, accent, dark, base],
			mint,
			false,
		);
	}

	#[allow(clippy::too_many_arguments)]
	fn chart(
		&mut self,
		c: &mut Canvas<'_>,
		b: Bounds,
		split: f32,
		dpi: f32,
		tier: u8,
		d: &Data,
		root: Id,
		selected: Option<Id>,
		hover: Option<Action>,
		press: Option<Action>,
		basket_exact: &HashMap<Id, PlannedAction>,
		basket_branch: &HashMap<Id, u64>,
		hits: &mut Vec<(Bounds, Action)>,
		colors: [u32; 4],
		palette: [u32; 5],
		mint: u32,
		compact: bool,
	) {
		let [ink, dim, accent, dark, base] = palette;
		let tree = &d.t;
		if self.root != Some(root) {
			self.root = Some(root);
			self.bands.clear();
			self.branch(d, root, 0, 0., 1.);
		}
		let hover_id = match hover {
			Some(Action::Tile(n) | Action::Open(n) | Action::Go(n) | Action::Row(n)) => Some(n),
			_ => None,
		};
		let caption = if let Some(Action::Tile(n)) = hover {
			let v = tree.allocated_bytes[n.0 as usize];
			format!(
				"{}   ·   {}  ({})   ›   {}",
				d.name(n),
				size(v),
				share(v, tree.allocated_bytes[root.0 as usize]),
				if d.dir(n) || d.is_unexpanded_vhdx(n) {
					i18n::msg(Msg::AtlasOpen)
				} else {
					i18n::msg(Msg::AtlasLocate)
				}
			)
		} else if let Some(Action::Row(n) | Action::Open(n)) = hover {
			format!(
				"{}   ·   {}  ({})",
				d.name(n),
				size(tree.allocated_bytes[n.0 as usize]),
				share(tree.allocated_bytes[n.0 as usize], tree.allocated_bytes[root.0 as usize]),
			)
		} else {
			i18n::fmt(Msg::AtlasSubtreeFmt, &[("name", d.name(root))])
		};
		text(
			c,
			split + 4.,
			b.y + 1.,
			b.w - split - 30.,
			14.,
			if matches!(hover, Some(Action::Tile(_))) { accent } else { dim },
			caption,
			0.,
		);
		let chart = area(split, b.y + 31., b.w - split - 24., b.h - 40.);
		let levels = self.bands.iter().map(|b| b.level + 1).max().unwrap_or(1);
		let step = chart.h / levels as f32;
		for level in 0..levels {
			let yy = chart.y + step * level as f32;
			c.rect(area(chart.x, yy, chart.w, step - 3.), 5., base, 0.);
		}
		if self.bands.is_empty() {
			text(
				c,
				split + 16.,
				chart.y,
				chart.w - 32.,
				14.,
				ink,
				i18n::fmt(Msg::AtlasNoChildren, &[("name", d.name(root))]),
				0.,
			);
		}
		let grid = PixelGrid::new(dpi);
		for band in &self.bands {
			let n = band.node;
			let v = tree.allocated_bytes[n.0 as usize];
			let mut hot = hover_id == Some(n);
			if let Some(Action::Tile(mut id)) = hover {
				for _ in 0..4 {
					if id == root || !id.is_some() {
						break;
					}
					if id == n {
						hot = true;
						break;
					}
					id = tree.parent[id.0 as usize];
				}
			}
			let active = selected == Some(n);
			let raw_cell = area(
				chart.x + chart.w * band.x as f32,
				chart.y + step * band.level as f32,
				(chart.w * band.width as f32 - 2.).max(1.),
				step - 3.,
			);
			let cell = grid.map_or(raw_cell, |g| g.snap(raw_cell));
			let is_staged = basket_exact.contains_key(&n);
			let has_staged_child = !is_staged && basket_branch.get(&n).copied().unwrap_or(0) > 0;
			let fill = if is_staged { mint } else { colors[band.level] };
			let fill = if hot {
				blend(fill, 0x00ff_ffff, if press == hover { 0.08 } else { 0.46 })
			} else if active {
				blend(fill, 0x00ff_ffff, 0.18)
			} else {
				fill
			};
			let radius = (cell.w * 0.22).min(5.);
			if tier >= 2 && cell.w >= 4. && cell.h >= 4. {
				c.rect_radii_gradient(
					cell,
					[radius; 4],
					mix_rgb(fill, 0x00ff_ffff, 0.12),
					mix_rgb(fill, dark, 0.06),
					90.,
					1.,
				);
			} else {
				c.rect(cell, radius, fill, 0.);
			}
			if hot || (active && cell.w <= 62.) {
				c.rect(cell, radius, dark, 2.);
			} else if has_staged_child && cell.w >= 14. {
				c.rect(cell, radius, mint, 1.6);
			}
			if cell.w > 0. {
				hits.push((cell, Action::Tile(n)));
			}
			let band_title = if is_staged || has_staged_child {
				format!("● {}", d.name(n))
			} else {
				d.name(n).to_owned()
			};
			if compact
				&& band.level == 1
				&& cell.w >= 29.
				&& let Some(i) = self.leaders.iter().position(|&id| id == n)
			{
				let rank = place(&self.leaders, &tree.allocated_bytes, i);
				let yy = cell.y + (cell.h - 22.) * 0.5;
				let r_lbl = i18n::fmt(Msg::AtlasRankFmt, &[("r", &rank.to_string())]);
				text(c, cell.x + 1., yy, 30., 13., dark, r_lbl, 0.5);
				if cell.w > 85. {
					text(c, cell.x + 33., yy, cell.w - 37., 13., dark, band_title, 0.);
				}
				continue;
			}
			if cell.w > 62. || (cell.w > 36. && d.name(n).chars().count() <= 3) {
				let x = cell.x + 8.;
				let y = cell.y + (cell.h - 22.) / 2.;
				if active {
					c.rect(area(cell.x + 4., cell.y + 4., 3., cell.h - 8.), 1., dark, 0.);
				}
				let cap = if cell.w > 245. { 95. } else { 0. };
				let dx = if cell.w > 87. && d.dir(n) {
					text(c, x + 1., y - 1., 17., 15., dark, "›", 0.);
					15.
				} else {
					0.
				};
				text(c, x + dx, y, cell.w - 16. - cap - dx, 13., dark, band_title, 0.);
				if cap > 0. {
					text(c, cell.right() - 101., y, 91., 13., dark, size(v), 1.);
				}
			}
		}
	}
}

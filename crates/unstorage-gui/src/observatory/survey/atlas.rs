//! Area-proportional views. Keep a bounded set of individual rectangles and account for every remaining byte.
use super::*;
use draw::{Palette, draw_step_button, fit_path_middle, text};
use library::tr;
use unuit_canvas::mix_rgb;

#[derive(Default)]
pub(super) struct Atlas {
	pub map: bool,
	pub results: bool,
	pub ring: Option<(f32, f32, f32)>,
	pub layer: Vec<[u8; 4]>,
	pub ring_key: Option<(usize, Theme, Option<Id>, Option<Action>)>,
	pub color: u8,
	pub depth: u8,
	children: std::collections::HashMap<Id, Vec<Tile>>,
	pub width: f32,
	pub drag_offset: Option<f32>,
	pub full: bool,
	pub key: Option<(usize, Id, bool)>,
	pub items: Vec<Tile>,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Tile {
	pub id: Option<Id>,
	pub weight: u64,
	count: usize,
}
pub(super) fn largest(ids: impl Iterator<Item = Id>, weight: impl Fn(Id) -> u64) -> Vec<Tile> {
	let mut heap = std::collections::BinaryHeap::<std::cmp::Reverse<(u64, u32)>>::new();
	let mut small = 0u64;
	let mut count = 0;
	for id in ids {
		let v = weight(id);
		if v == 0 {
			continue;
		}
		if heap.len() == 384 && heap.peek().is_some_and(|top| top.0 >= (v, id.0)) {
			small = small.saturating_add(v);
			count += 1;
			continue;
		}
		heap.push(std::cmp::Reverse((v, id.0)));
		if heap.len() > 384 {
			let std::cmp::Reverse((bytes, _)) = heap.pop().unwrap();
			small = small.saturating_add(bytes);
			count += 1;
		}
	}
	let mut items: Vec<_> = heap
		.into_sorted_vec()
		.into_iter()
		.map(|std::cmp::Reverse((weight, n))| Tile {
			id: Some(Id(n)),
			weight,
			count: 1,
		})
		.collect();
	if count > 0 {
		items.push(Tile {
			id: None,
			weight: small,
			count,
		});
	}
	items
}
fn layout(items: &[Tile], r: Bounds, visit: &mut impl FnMut(Tile, Bounds)) {
	if items.is_empty() || r.w < 1. || r.h < 1. {
		return;
	}
	if items.len() == 1 {
		visit(items[0], r);
		return;
	}
	let total = items.iter().map(|t| t.weight as f64).sum::<f64>();
	if r.w < 14. || r.h < 12. {
		visit(
			Tile {
				id: None,
				weight: total as u64,
				count: items.iter().map(|v| v.count).sum(),
			},
			r,
		);
		return;
	}
	let mut acc = items[0].weight as f64;
	let mut mid = 1;
	while mid < items.len() - 1 && acc + items[mid].weight as f64 / 2. < total / 2. {
		acc += items[mid].weight as f64;
		mid += 1;
	}
	let ratio = (acc / total) as f32;
	let (a, b) = if r.w >= r.h {
		let split = ratio * r.w;
		(area(r.x, r.y, split, r.h), area(r.x + split, r.y, r.w - split, r.h))
	} else {
		let split = ratio * r.h;
		(area(r.x, r.y, r.w, split), area(r.x, r.y + split, r.w, r.h - split))
	};
	layout(&items[..mid], a, visit);
	layout(&items[mid..], b, visit);
}
/// Interpolate once per scanline. Keep edges and the reflection anchored to
/// the unclipped tile, even when only a small part of the map is visible.
fn nested(
	items: &[Tile],
	plot: Bounds,
	d: &Data,
	depth: u8,
	cache: &mut std::collections::HashMap<Id, Vec<Tile>>,
	out: &mut Vec<(Tile, Bounds)>,
) {
	layout(items, plot, &mut |item, b| {
		if depth > 0
			&& b.w >= 112.
			&& b.h >= 90.
			&& let Some(n) = item.id
			&& d.dir(n)
			&& !d.hidden[n.0 as usize]
		{
			let children = cache
				.remove(&n)
				.unwrap_or_else(|| largest(d.t.children_of(n), |id| d.t.allocated_bytes[id.0 as usize]));
			if !children.is_empty() && children.iter().map(|t| u128::from(t.weight)).sum::<u128>() == u128::from(item.weight) {
				out.push((item, area(b.x, b.y, b.w, 30.)));
				nested(&children, area(b.x + 3., b.y + 30., b.w - 6., b.h - 33.), d, depth - 1, cache, out);
				cache.insert(n, children);
				return;
			}
			cache.insert(n, children);
		}
		out.push((item, b));
	});
}

fn tile_face(c: &mut Canvas<'_>, tile: Bounds, tier: u8, base: u32, edge: u32, p: Palette, selected: bool) {
	let short = tile.w.min(tile.h);
	let rich = tier == 3 && short >= 36.;
	let band = tier >= 2 && short >= 32.;
	let header = mix_rgb(base, edge, 0.20);
	let (pixels, stride, [left, top, right, bottom], scale) = c.pixels_mut();
	let x0 = (tile.x * scale).round() as usize;
	let x1 = (tile.right() * scale).round() as usize;
	let y0 = (tile.y * scale).round() as usize;
	let y1 = (tile.bottom() * scale).round() as usize;
	let stroke = if short <= 6. {
		0.
	} else if selected {
		2.5
	} else if rich {
		2.
	} else {
		1.
	};
	let inset = (stroke * scale).round() as usize;
	let rail = if band { (4. * scale).round() as usize } else { inset };
	let header_h = if band { (25. * scale).round() as usize } else { 0 };
	let cut = (8. * scale).round() as usize;
	let high = mix_rgb(base, edge, 0.22);
	let low = mix_rgb(base, p.bg, 0.52);
	let shine = mix_rgb(edge, 0x00ff_f7da, 0.38);
	for y in y0.max(top)..y1.min(bottom) {
		let dy = y - y0;
		let remaining = y1 - y - 1;
		let bevel = if rich { cut.saturating_sub(dy.min(remaining)) } else { 0 };
		let l = x0 + bevel;
		let r = x1.saturating_sub(bevel);
		if l.max(left) >= r.min(right) {
			continue;
		}
		let row = &mut pixels[y * stride..(y + 1) * stride];
		let mut fill = |a: usize, b: usize, color| {
			let a = a.max(left);
			let b = b.min(right);
			if a < b {
				row[a..b].fill(color);
			}
		};
		let t = dy as f32 / (y1 - y0) as f32;
		if !rich {
			if dy.min(remaining) < inset {
				fill(l, r, edge);
			} else {
				let a = (l + rail).min(r);
				let b = r.saturating_sub(inset).max(a);
				fill(l, a, edge);
				fill(a, b, if dy < header_h { header } else { base });
				fill(b, r, edge);
			}
			continue;
		}
		let metal = mix_rgb(shine, edge, t);
		if dy.min(remaining) < inset {
			fill(l, r, metal);
			continue;
		}
		let band = if bevel == 0 { inset } else { inset * 2 };
		let a = (l + band).min(r);
		let b = r.saturating_sub(band).max(a);
		fill(l, a, metal);
		fill(b, r, edge);
		let body = mix_rgb(high, low, t);
		let split = (x0 + ((x1 - x0) as f32 * (0.86 - 0.68 * t)) as usize).clamp(a, b);
		let glint_end = (split + (x1 - x0) / 11).min(b);
		fill(a, split, body);
		fill(split, glint_end, mix_rgb(body, shine, 0.14));
		fill(glint_end, b, mix_rgb(body, edge, 0.10));
	}
	if rich && selected {
		draw::draw_four_point_star(c, tile.right() - 10., tile.y + 10., 8., 2.4, p.accent, 1.);
	}
}

fn capacity(c: &mut Canvas<'_>, tile: Bounds, tier: u8, part: u64, total: u64, color: u32, p: Palette) {
	let ratio = part as f32 / total as f32;
	let label = draw::share(part, total);
	if tier == 3 && tile.w > 145. && tile.h > 158. {
		let x = tile.x + 52.;
		let y = tile.bottom() - 52.;
		c.circle(x, y, 34., p.panel, 0.8, 0.);
		c.circle(x, y, 34., p.edge_hi, 1., 2.);
		super::disc::trace(c, (x, y), 34., 0. ..std::f32::consts::TAU * ratio, 4., color);
		text(c, x - 32., y - 11., 64., 14., p.ink, label, 0.5);
	} else {
		let y = tile.bottom() - 11.;
		let width = tile.w - 24.;
		text(c, tile.x + 12., y - 27., width, 15., p.ink, label, 0.);
		c.rect(area(tile.x + 12., y, width, 4.), 0., p.panel, 0.);
		c.rect(area(tile.x + 12., y, width * ratio, 4.), 0., color, 0.);
	}
}

fn engrave_kind(c: &mut Canvas<'_>, tile: Bounds, folder: bool, ink: u32) {
	let x = tile.right() - 50.;
	let y = tile.bottom() - 40.;
	let points: &[[f32; 2]] = if folder {
		&[[0., 0.], [13., 0.], [18., 5.], [36., 5.], [36., 26.], [0., 26.]]
	} else {
		&[[8., -4.], [23., -4.], [31., 4.], [31., 26.], [8., 26.]]
	};
	for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
		c.line(x + a[0], y + a[1], x + b[0], y + b[1], 2., ink, 0.20);
	}
	if folder {
		c.line(x, y + 10., x + 36., y + 10., 2., ink, 0.20);
	} else {
		for offset in [9., 15.] {
			c.line(x + 13., y + offset, x + 26., y + offset, 2., ink, 0.20);
		}
	}
}

impl State {
	pub(super) fn map_buttons(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette) {
		let half = (r.w - 6.) / 2.;
		draw_step_button(
			self,
			c,
			area(r.x, r.y, half, 28.),
			Action::Map,
			if self.atlas.map {
				tr("円盤へ", "Disc")
			} else {
				tr("面積図", "Map")
			},
			self.atlas.map,
			p,
		);
		let label = match self.atlas.color {
			1 => tr("更新日", "Age"),
			2 => tr("増減", "Change"),
			3 => tr("保護", "Protection"),
			4 => tr("管理元", "Owner"),
			_ => tr("種類", "Type"),
		};
		draw_step_button(
			self,
			c,
			area(r.x + half + 6., r.y, half, 28.),
			Action::MapColor,
			label,
			self.atlas.map,
			p,
		);
	}
	pub(super) fn paint_map(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, root: Id, results: bool, p: Palette) {
		let key = (std::ptr::from_ref(d) as usize, root, results);
		if self.atlas.key != Some(key) {
			let weight = |n: Id| d.t.allocated_bytes[n.0 as usize];
			self.atlas.items = if results {
				largest(self.rows.iter().copied().filter(|&n| breakdown::is_file(d, n)), weight)
			} else {
				largest(d.t.children_of(root), weight)
			};
			self.atlas.children.clear();
			self.atlas.key = Some(key);
			self.atlas.ring_key = None;
		}
		if results && !self.atlas.map && !self.atlas.items.is_empty() {
			self.draw_result_ring(c, r, d, p);
			return;
		}
		let items = std::mem::take(&mut self.atlas.items);
		let in_disk = self.active_tab == WorkspaceTab::Disk;
		let focus = if in_disk { self.disc.picked() } else { self.selected };
		let mut caption = None;
		let plot = area(r.x, r.y, r.w, r.h - 30.);
		if items.is_empty() {
			text(
				c,
				r.x,
				r.y + 10.,
				r.w,
				13.,
				p.dim,
				tr("表示する占有量なし", "No allocated space"),
				0.5,
			);
		}
		let total = items.iter().fold(0_u64, |sum, t| sum.saturating_add(t.weight));
		let mut rectangles = Vec::with_capacity(items.len());
		nested(
			&items,
			plot,
			d,
			if results { 0 } else { self.atlas.depth },
			&mut self.atlas.children,
			&mut rectangles,
		);
		for (item, b) in rectangles {
			let tile = area(b.x + 1., b.y + 1., (b.w - 2.).max(0.), (b.h - 2.).max(0.));
			if tile.w < 1. || tile.h < 1. {
				continue;
			}
			let Some(n) = item.id.filter(|id| !d.hidden[id.0 as usize]) else {
				c.rect(tile, 3., p.raised, 0.);
				if tile.w > 56. && tile.h > 24. {
					text(
						c,
						tile.x + 4.,
						tile.y + 4.,
						tile.w - 8.,
						12.,
						p.dim,
						format!("+{} · {}", item.count, size(item.weight)),
						0.,
					);
				}
				continue;
			};
			let idx = n.0 as usize;
			let color = match self.atlas.color {
				1 => match d.t.scanned_at_unix_secs.saturating_sub(d.t.mtime_unix_secs[idx]) / 86400 {
					..=7 => p.mint,
					8..=90 => p.blue,
					91..=365 => p.accent,
					_ => p.dim,
				},
				2 if d.earlier.is_none() => p.dim,
				2 => match d.delta(n).cmp(&0) {
					std::cmp::Ordering::Less => p.mint,
					std::cmp::Ordering::Greater => p.rose,
					std::cmp::Ordering::Equal => p.dim,
				},
				3 if d.t.is_protected_or_inside_protected(n) => p.rose,
				3 if d.protection.active() && d.protection.blocks(Path::new(&d.path(n)), false) => p.accent,
				3 => p.dim,
				4 => {
					use unstorage_core::ownership::Owner;
					match d.t.owner_of(n) {
						Some(Owner::Game | Owner::Steam | Owner::Epic | Owner::Gog | Owner::Unreal | Owner::Saves) => p.blue,
						Some(Owner::Photos | Owner::Project) => p.mint,
						Some(Owner::Sync | Owner::Backup) => p.rose,
						Some(_) => p.accent,
						None => p.dim,
					}
				}
				_ if d.dir(n) => p.blue,
				_ => match breakdown::kind(&breakdown::extension(d.name(n)).to_ascii_lowercase()) {
					Msg::KindImage => p.mint,
					Msg::FilterVideo => p.rose,
					Msg::KindDocs => p.accent,
					Msg::KindAudio => p.blue,
					_ => p.dim,
				},
			};
			let action = if self.listing == Listing::Folders || in_disk {
				Action::DiscPick(n)
			} else {
				Action::Row(n)
			};
			let hot = self.hover == Some(action);
			let selected = focus == Some(n)
				|| in_disk && focus.is_some_and(|id| d.t.is_ancestor(n, id, false))
				|| !in_disk && self.selection.many.contains(&n);
			let staged = self.basket_exact.contains_key(&n);
			let protected = d.t.is_protected_or_inside_protected(n);
			let name = d.name(n);
			if hot {
				let owner = d.t.owner_of(n).map_or("", |o| o.label(i18n::is_ja()));
				caption = Some(format!("{}  {owner}  {}", size(item.weight), d.path(n)));
			}
			self.hits.push((tile, action));
			let tier = self.visual_tier;
			let edge = if selected {
				p.accent
			} else if staged {
				p.mint
			} else {
				color
			};
			let base = mix_rgb(
				p.panel,
				color,
				if hot {
					0.46
				} else if selected {
					0.36
				} else {
					0.20
				},
			);
			tile_face(c, tile, tier, base, edge, p, selected);
			if tier >= 2 && tile.w > 96. && tile.h > if d.earlier.is_some() { 112. } else { 94. } {
				capacity(c, tile, tier, item.weight, total, edge, p);
			}
			if tier == 3 && tile.w > 172. && tile.h > 158. {
				engrave_kind(c, tile, d.dir(n), p.ink);
			}
			if tile.w > 48. && tile.h > 23. {
				let pad = if tile.w < 80. {
					4.
				} else if tier >= 2 && tile.h >= 32. {
					10.
				} else {
					7.
				};
				let title_pt = if tier >= 2 && tile.w > 160. && tile.h > 120. { 16. } else { 13. };
				let width = tile.w - 2. * pad;
				let label = match (staged, protected) {
					(true, _) => std::borrow::Cow::Owned(format!("✓ {name}")),
					(_, true) => std::borrow::Cow::Owned(format!("◇ {name}")),
					_ => std::borrow::Cow::Borrowed(name),
				};
				let title_width = width - if tier == 3 && selected && tile.h >= 36. { 10. } else { 0. };
				let fitted = fit_path_middle(c, &label, title_pt, title_width);
				text(c, tile.x + pad, tile.y + 2., title_width, title_pt, p.ink, fitted, 0.);
				if tile.h > 45. {
					text(c, tile.x + pad, tile.y + 25., width, 12., p.ink, size(item.weight), 0.);
				}
				if tile.h > 68. && d.earlier.is_some() {
					text(c, tile.x + pad, tile.y + 43., width, 12., p.ink, draw::signed(d.delta(n)), 0.);
				}
			}
		}
		let mut label = caption.unwrap_or_else(|| match self.atlas.color {
			1 => tr("緑 7日以内 · 青 90日以内 · 金 1年以内", "Green ≤7d · Blue ≤90d · Gold ≤1y").into(),
			2 if d.earlier.is_none() => tr("比較用の記録なし", "No earlier scan").into(),
			3 => tr("赤 保護対象 · 金 ユーザー指定と重複", "Red protected · Gold overlaps a user rule").into(),
			4 => tr(
				"青 ゲーム · 緑 制作 · 赤 同期・バックアップ · 金 その他",
				"Blue games · Green creative · Red sync/backup · Gold other",
			)
			.into(),
			2 => tr("赤 増加 · 緑 減少", "Red increased · Green decreased").into(),
			_ => tr(
				"◇ 保護  ✓ 予定  ·  ダブルクリックで開く",
				"◇ Protected  ✓ Staged  ·  Double-click to open",
			)
			.into(),
		});
		if self.visual_tier >= 2 && total > 0 {
			let summary = format!("{} {}  ·  ", tr("合計", "Total"), size(total));
			label.insert_str(0, &summary);
		}
		let label = fit_path_middle(c, &label, 12., r.w);
		text(c, r.x, r.bottom() - 23., r.w, 12., p.dim, label, 0.5);
		self.atlas.items = items;
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn tile_finishes_are_distinct_and_respect_the_clip() {
		for theme in [Theme::AnnularEclipse, Theme::LunarEclipse, Theme::MidnightSun] {
			let p = Palette::for_theme(theme);
			let render = |tier, clip| {
				let mut fonts = Fonts::empty();
				let mut pixels = vec![0; 180 * 144];
				let mut c = Canvas::new(&mut pixels, 180, 1.5, &mut fonts).unwrap();
				c.clipped(clip, |c| tile_face(c, area(4., 4., 110., 88.), tier, p.panel, p.blue, p, false))
					.unwrap();
				pixels
			};
			let [flat, standard, rich] = [1, 2, 3].map(|tier| render(tier, area(0., 0., 120., 96.)));
			for (a, b) in [(&flat, &standard), (&standard, &rich), (&flat, &rich)] {
				assert!(a.iter().zip(b).filter(|(x, y)| x != y).count() > 3000);
			}
			for (tier, whole) in [(1, flat), (2, standard), (3, rich)] {
				let clipped = render(tier, area(20., 12., 60., 45.));
				for (i, pixel) in clipped.into_iter().enumerate() {
					let inside = (30..120).contains(&(i % 180)) && (18..86).contains(&(i / 180));
					assert_eq!(pixel, if inside { whole[i] } else { 0 });
				}
			}
		}
	}
	#[test]
	fn conserves_area_and_aggregates() {
		let entries = largest((1..=1000).map(Id), |n| u64::from(n.0));
		assert_eq!(entries.len(), 385);
		assert_eq!(entries[0].id, Some(Id(1000)));
		assert_eq!(entries.iter().map(|v| v.weight).sum::<u64>(), 500_500);
		let mut sum = 0.;
		layout(&entries, area(0., 0., 1000., 1000.), &mut |_, r| sum += r.w * r.h);
		assert!((sum - 1e6).abs() < 5.);
	}
}

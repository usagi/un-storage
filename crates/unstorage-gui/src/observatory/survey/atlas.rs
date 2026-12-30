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
		layout(&items, plot, &mut |item, b| {
			let tile = area(b.x + 1., b.y + 1., (b.w - 2.).max(0.), (b.h - 2.).max(0.));
			if tile.w < 1. || tile.h < 1. {
				return;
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
				return;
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
			let label = if staged {
				format!("✓ {name}")
			} else if protected {
				format!("◇ {name}")
			} else {
				name.to_owned()
			};
			if hot {
				caption = Some(format!("{}   {}", size(item.weight), d.path(n)));
			}
			self.hits.push((tile, action));
			c.rect(tile, 4., mix_rgb(p.panel, color, if hot || selected { 0.42 } else { 0.20 }), 0.);
			if tile.w > 6. && tile.h > 6. {
				c.rect(
					tile,
					4.,
					if selected {
						p.accent
					} else if staged {
						p.mint
					} else {
						color
					},
					if selected { 2.5 } else { 1. },
				);
			}
			if tile.w > 48. && tile.h > 23. {
				let width = tile.w - 14.;
				let fitted = fit_path_middle(c, &label, 13., width);
				text(c, tile.x + 7., tile.y + 4., width, 13., p.ink, fitted, 0.);
				if tile.h > 44. {
					text(c, tile.x + 7., tile.y + 23., width, 12., p.ink, size(item.weight), 0.);
				}
				if tile.h > 68. && d.earlier.is_some() {
					text(c, tile.x + 7., tile.y + 43., width, 12., p.ink, draw::signed(d.delta(n)), 0.);
				}
			}
		});
		let label = caption.unwrap_or_else(|| match self.atlas.color {
			1 => tr("緑 7日以内 · 青 90日以内 · 金 1年以内", "Green ≤7d · Blue ≤90d · Gold ≤1y").into(),
			2 if d.earlier.is_none() => tr("比較用の記録なし", "No earlier scan").into(),
			2 => tr("赤 増加 · 緑 減少", "Red increased · Green decreased").into(),
			_ => tr(
				"◇ 保護  ✓ 予定  ·  ダブルクリックで開く",
				"◇ Protected  ✓ Staged  ·  Double-click to open",
			)
			.into(),
		});
		let label = fit_path_middle(c, &label, 12., r.w);
		text(c, r.x, r.bottom() - 23., r.w, 12., p.dim, label, 0.5);
		self.atlas.items = items;
	}
}
#[cfg(test)]
mod tests {
	use super::*;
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

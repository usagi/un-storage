//! `① ディスク` as a list: every folder in one table that opens in place, or the largest files wherever they are.
//!
//! The disc shows proportions, this view shows exact amounts. A row says how much of it can be tidied up and how much it
//! grew; what can be done with the selected one is written below the table, next to a single gold next step.

use super::super::i18n::{self, Msg};
use super::draw::{
	Palette, ROW, TOP, age_with_temp, disk_icon, draw_button, draw_glass_surface, draw_mint_cta, draw_step_button, evidence_text,
	fit_path_middle, folder, lock_icon, share, signed, text,
};
use super::*;
use unstorage_core::friendly_display_path;
use unuit_canvas::Prepared;

/// Bound the result even on volumes containing millions of files.
const MOST_FILES: usize = 1000;
const CARD_H: f32 = 86.;
const INDENT: f32 = 16.;
/// Deeper folders keep this indentation, so that their names stay readable.
const DEEPEST: usize = 14;
pub(super) const BY_SIZE: usize = 1;
pub(super) const BY_GROWTH: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Listing {
	/// Folders and files, opened in place.
	#[default]
	Folders,
	/// The largest files of the whole tree.
	Files,
	/// Rank descendants before applying the limit.
	FilesIn(Id),
	Groups,
	Remaining,
	/// What a search found.
	Library,
	Search,
	/// What only the earlier record holds.
	Gone,
}

fn is_vhdx(d: &Data, n: Id) -> bool {
	Path::new(d.t.node_name(n))
		.extension()
		.is_some_and(|e| e.eq_ignore_ascii_case("vhdx"))
}

fn width_of(c: &mut Canvas<'_>, s: &str, pt: f32) -> f32 {
	c.prepare(s, pt, pt + 9., Mode::Natural)
		.ok()
		.and_then(|r| Some(r.plan().lines().next()?.width()))
		.unwrap_or(0.)
}

#[derive(Default)]
pub(super) struct Selection {
	pub bytes: Option<u64>,
	pub anchor: Option<Id>,
	pub many: HashSet<Id>,
}

impl Data {
	/// Rows of the table while the folders in `open` are unfolded.
	pub(super) fn open_rows(&self, open: &HashSet<Id>, col: usize, desc: bool) -> Vec<Id> {
		let inside = |n: Id| {
			let mut v: Vec<Id> = self.t.children_of(n).collect();
			self.order(&mut v, col, desc);
			v.into_iter().rev()
		};
		let mut out = Vec::new();
		let mut stack: Vec<Id> = inside(Id(0)).collect();
		while let Some(n) = stack.pop() {
			out.push(n);
			if self.dir(n) && open.contains(&n) {
				stack.extend(inside(n));
			}
		}
		out
	}

	/// Keep at most two batches of candidates, independent of the number of files.
	pub(super) fn largest_files(&self, root: Id, most: usize, col: usize, desc: bool) -> Vec<Id> {
		if most == 0 {
			return Vec::new();
		}
		let t = &self.t;
		let rank = |n: &Id| (std::cmp::Reverse(t.allocated_bytes[n.0 as usize]), n.0);
		let mut v = Vec::new();
		let mut cutoff = None;
		for n in breakdown::descendants(t, root) {
			if t.allocated_bytes[n.0 as usize] > 0 && cutoff.is_none_or(|limit| rank(&n) < limit) && breakdown::is_file(self, n) {
				v.push(n);
				if v.len() == most.saturating_mul(2) {
					let (_, boundary, _) = v.select_nth_unstable_by_key(most, rank);
					cutoff = Some(rank(boundary));
					v.truncate(most);
				}
			}
		}
		if v.len() > most {
			v.select_nth_unstable_by_key(most, rank);
			v.truncate(most);
		}
		self.order(&mut v, col, desc);
		v
	}
}

impl State {
	/// The open tree together with an earlier record, once there is one to compare with.
	pub(super) fn growth_data(&self) -> Option<Arc<Data>> {
		let d = self.data.as_ref()?;
		if d.earlier.is_some() {
			return Some(d.clone());
		}
		self.since.clone().filter(|g| Arc::ptr_eq(&g.t, &d.t))
	}

	pub(super) fn refill(&mut self) {
		self.atlas.key = None;
		let Some(d) = self.growth_data().or_else(|| self.data.clone()) else {
			return;
		};
		match self.listing {
			Listing::Folders => self.rows = d.open_rows(&self.expanded, self.sort, self.desc),
			Listing::Files => self.rows = d.largest_files(Id(0), MOST_FILES, self.sort, self.desc),
			Listing::FilesIn(root) => self.rows = d.largest_files(root, MOST_FILES, self.sort, self.desc),
			Listing::Groups => self.rows.clear(),
			Listing::Remaining => self.rows = self.remaining_rows(&d),
			Listing::Library | Listing::Search | Listing::Gone => {}
		}
		let bytes = |n: Id| d.t.allocated_bytes[n.0 as usize];
		self.widest = self.rows.iter().map(|&n| bytes(n)).max().unwrap_or(0).max(1);
		self.clamp();
	}

	pub(super) fn show_listing(&mut self, listing: Listing) {
		self.selection = Selection::default();
		self.listing = listing;
		if matches!(listing, Listing::FilesIn(_)) {
			(self.sort, self.desc) = (BY_SIZE, true);
			self.selected = None;
		}
		self.query.clear();
		self.hover = None;
		self.click = None;
		self.offset = 0;
		if listing != Listing::Folders && self.sort == BY_GROWTH && self.growth_data().is_none() {
			(self.sort, self.desc) = (BY_SIZE, true);
		}
		self.refill();
		self.selected = self
			.selected
			.filter(|n| self.rows.contains(n))
			.or_else(|| self.rows.first().copied());
		self.reveal = true;
	}

	/// Unfolds the way to `n` and selects it.
	pub(super) fn show_in_folders(&mut self, n: Id) {
		if let Some(d) = &self.data {
			let mut at = d.t.parent[n.0 as usize];
			while at.is_some() {
				self.expanded.insert(at);
				at = d.t.parent[at.0 as usize];
			}
		}
		self.selected = Some(n);
		self.show_listing(Listing::Folders);
	}

	pub(super) fn toggle(&mut self, n: Id) {
		let Some(d) = self.data.clone().filter(|d| d.dir(n)) else {
			return;
		};
		self.selection = Selection::default();
		if self.expanded.remove(&n) {
			if self.selected.is_some_and(|s| d.t.is_ancestor(n, s, false)) {
				self.selected = Some(n);
			}
		} else {
			self.expanded.insert(n);
		}
		self.click = None;
		self.refill();
	}

	/// `←` and `→`: out of a folder, or into it.
	pub(super) fn step_level(&mut self, inward: bool) {
		let (Some(d), Some(n), Listing::Folders) = (self.data.clone(), self.selected, self.listing) else {
			return;
		};
		self.selection = Selection::default();
		let open = d.dir(n) && self.expanded.contains(&n);
		if inward == open && open {
			let at = self.rows.iter().position(|&r| r == n);
			let first = at.and_then(|i| self.rows.get(i + 1)).copied();
			self.selected = first.filter(|&f| d.t.parent[f.0 as usize] == n).or(self.selected);
		} else if inward || open {
			self.toggle(n);
		} else if d.t.parent[n.0 as usize] != Id(0) {
			self.selected = Some(d.t.parent[n.0 as usize]);
		}
		self.reveal = true;
	}

	/// One step back towards the disc.
	pub(super) fn leave_list(&mut self) {
		if self.listing == Listing::Search && self.search_scope.grouped() {
			self.show_listing(Listing::Groups);
			self.offset = self.summary.offset;
			self.clamp();
		} else if self.listing == Listing::Remaining {
			self.active_tab = WorkspaceTab::Basket;
			self.show_listing(Listing::Folders);
		} else if self.listing == Listing::Groups || self.listing == Listing::Search {
			let root = self.current_scope().root;
			if root == Id(0) {
				self.show_listing(Listing::Folders);
			} else {
				self.show_listing(Listing::FilesIn(root));
			}
		} else if let Listing::FilesIn(root) = self.listing {
			self.show_in_folders(root);
		} else if self.listing == Listing::Folders {
			self.active_tab = WorkspaceTab::Disk;
		} else {
			self.show_listing(Listing::Folders);
		}
	}

	pub(super) fn count(&self) -> usize {
		if self.listing == Listing::Groups {
			self.summary.len()
		} else if self.listing == Listing::Gone {
			self.growth_data().map_or(0, |d| d.vanished.len())
		} else {
			self.rows.len()
		}
	}

	pub(super) fn clamp(&mut self) {
		self.offset = self.offset.min(self.count().saturating_sub(self.page));
	}

	/// Moves the table as little as possible to show the selected row.
	pub(super) fn reveal_selected(&mut self) {
		if let Some(at) = self.selected.and_then(|n| self.rows.iter().position(|&r| r == n)) {
			if at < self.offset {
				self.offset = at;
			} else if at >= self.offset + self.page {
				self.offset = (at + 1).saturating_sub(self.page);
			}
		}
	}

	/// Deleting a virtual disk loses everything in it, so it takes the menu rather than one key or button.
	pub(super) fn may_check(&self, d: &Data, n: Id) -> bool {
		let caps = self.capabilities(d, n);
		caps.is_staged || caps.is_partial || caps.can_empty_recycle_bin || caps.can_stage_delete && !is_vhdx(d, n)
	}

	/// The suggestion that shrinks the virtual disk `n`.
	pub(super) fn shrink_suggestion(d: &Data, n: Id) -> Option<usize> {
		if !is_vhdx(d, n) {
			return None;
		}
		d.insights.iter().position(|ins| {
			tidy::section_of(d, ins) == tidy::Section::Special && ins.node.is_some_and(|inside| d.t.is_ancestor(n, inside, true))
		})
	}

	pub(super) fn draw_list_tab(&mut self, c: &mut Canvas<'_>, w: f32, footer: f32, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let grown = self.growth_data();
		let d = grown.clone().unwrap_or(d);
		if self.browsing() {
			self.draw_files(c, w, footer, &d, p);
			return;
		}
		let key = Arc::as_ptr(&d.t) as usize;
		if self.tidy_nodes.0 != key {
			self.tidy_nodes = (key, disc::tidy_nodes(&d));
		}
		// The dock of the Basket takes the place below as soon as something is in it.
		let bottom = if self.basket_exact.is_empty() { footer + 62. } else { footer - 6. };
		let card = area(12., bottom - CARD_H, w - 24., CARD_H);
		let side = if self.split && matches!(self.listing, Listing::Folders | Listing::Search) {
			let width = (if self.atlas.width > 0. { self.atlas.width } else { w * 0.30 }).clamp(230., (w - 744.).max(230.));
			self.map_buttons(c, area(12., 57., width, 28.), p);
			let pane = area(12., 93., width, card.y - 99.);
			if self.listing == Listing::Search {
				self.paint_map(c, pane, &d, self.search_scope.root, true, p);
			} else if self.atlas.map {
				let picked = self.selected.unwrap_or(Id(0));
				let root = if picked == Id(0) || self.expanded.contains(&picked) {
					picked
				} else {
					d.t.parent[picked.0 as usize]
				};
				self.paint_map(c, pane, &d, root, false, p);
			} else {
				self.draw_tree_disc(c, pane, &d, p);
			}
			let grip = area(width + 13., 56., 8., card.y - 66.);
			self.hits.push((grip, Action::ResizeMap));
			c.rect(
				area(grip.x + 2., grip.y + grip.h / 2. - 27., 4., 54.),
				2.,
				if self.hover == Some(Action::ResizeMap) { p.accent } else { p.edge },
				0.,
			);
			width + 10.
		} else {
			0.
		};
		let panel = area(12. + side, 54., w - 24. - side, card.y - 60.);
		let corner = if self.visual_tier >= 3 { 12. } else { 8. };
		draw_glass_surface(c, panel, [corner; 4], self.visual_tier, false, self.effective_theme(), p);

		self.page = (((panel.bottom() - 4. - TOP) / ROW) as usize).max(1);
		if std::mem::take(&mut self.reveal) {
			self.reveal_selected();
		}
		self.clamp();
		if self.listing == Listing::Groups {
			self.draw_groups(c, panel, card, &d, p);
		} else {
			self.draw_list_switch(c, panel, &d, p);
			if self.listing == Listing::Gone {
				self.draw_gone_rows(c, panel, &d, p);
			} else {
				self.draw_list_rows(c, panel, &d, grown.is_some(), p);
			}
		}

		let len = self.page;
		let count = self.count();
		if count > len {
			let track = area(panel.right() - 14., TOP, 8., len as f32 * ROW);
			c.rect(track, 4., p.panel, 0.);
			let thumb = (track.h * len as f32 / count as f32).clamp(22., track.h);
			let y = TOP + (track.h - thumb) * self.offset as f32 / (count - len) as f32;
			c.rect(area(track.x, y, track.w, thumb), 4., p.blue, 0.);
			self.track = Some((track, thumb));
			self.hits.push((track, Action::Track));
		}
		if self.listing == Listing::Groups {
			return;
		}
		draw_glass_surface(c, card, [corner; 4], self.visual_tier, false, self.effective_theme(), p);
		self.draw_list_card(c, card, &d, p);
	}

	fn draw_list_switch(&mut self, c: &mut Canvas<'_>, panel: Bounds, d: &Data, p: Palette) {
		let y = panel.y + 6.;
		let mut x = panel.x + 12.;
		let mut info = if self.listing == Listing::Remaining {
			draw_button(
				self,
				c,
				area(x, y, 144., 28.),
				Action::ShowBasket,
				i18n::msg(Msg::ToBasketBtn),
				false,
				p,
			);
			x += 156.;
			self.remaining_label(d)
		} else if let Listing::FilesIn(root) = self.listing {
			draw_button(
				self,
				c,
				area(x, y, 118., 28.),
				Action::DiscList(root),
				i18n::msg(Msg::ScopeBack),
				false,
				p,
			);
			x += 124.;
			draw_button(
				self,
				c,
				area(x, y, 132., 28.),
				Action::List(Listing::Files),
				i18n::msg(Msg::ScopeEntireScan),
				false,
				p,
			);
			x += 144.;
			for (label, action) in [
				(Msg::Types, Action::Breakdown(root, false)),
				(Msg::SearchHere, Action::SearchHere(root)),
			] {
				draw_button(self, c, area(x, y, 126., 28.), action, i18n::msg(label), false, p);
				x += 132.;
			}
			let label = i18n::fmt(Msg::ScopeFilesFmt, &[("n", &disc::grouped(self.rows.len()))]);
			let room = panel.right() - x - width_of(c, &label, 12.) - 42.;
			let path = fit_path_middle(c, &d.path(root), 12., room.max(0.));
			format!("{label}   {path}")
		} else if self.listing == Listing::Search {
			let back = if self.search_scope.grouped() { Msg::Types } else { Msg::NavClear };
			draw_button(self, c, area(x, y, 126., 28.), Action::Up, i18n::msg(back), false, p);
			x += 136.;
			let label = self.search_scope.label(d);
			let shown = fit_path_middle(c, &label, 12., 250.);
			text(c, x, y + 5., 250., 12., p.accent, shown, 0.);
			x += 260.;
			if self.query.is_empty() {
				i18n::fmt(Msg::GroupFound, &[("n", &disc::grouped(self.rows.len()))])
			} else {
				i18n::fmt(Msg::ListFoundFmt, &[("q", &self.query), ("n", &disc::grouped(self.rows.len()))])
			}
		} else {
			let mut switches = vec![(Listing::Folders, Msg::ListFolders), (Listing::Files, Msg::ListFiles)];
			if !d.vanished.is_empty() {
				switches.push((Listing::Gone, Msg::ListGone));
			}
			for (listing, label) in switches {
				let r = area(x, y, 136., 28.);
				draw_step_button(self, c, r, Action::List(listing), i18n::msg(label), self.listing == listing, p);
				x += 142.;
			}
			draw_button(
				self,
				c,
				area(x, y, 118., 28.),
				Action::Breakdown(Id(0), false),
				i18n::msg(Msg::Types),
				false,
				p,
			);
			x += 124.;
			match self.listing {
				Listing::Files => i18n::fmt(Msg::ListFilesFmt, &[("n", &disc::grouped(self.rows.len()))]),
				Listing::Gone => i18n::msg(Msg::VanishedExplain1).to_owned(),
				Listing::Library | Listing::Folders | Listing::Search | Listing::FilesIn(_) | Listing::Groups | Listing::Remaining => {
					let root = friendly_display_path(&d.t.root_path);
					let (total, free) = self.effective_volume_info(d);
					let used = size(d.t.allocated_bytes[0]);
					if total > 0 {
						i18n::fmt(Msg::ListTotalsFmt, &[("root", &root), ("used", &used), ("free", &size(free))])
					} else {
						format!("{root}   {used}")
					}
				}
			}
		};
		if matches!(self.listing, Listing::Folders | Listing::Search) {
			draw_step_button(
				self,
				c,
				area(x, y, 126., 28.),
				Action::ToggleSplit,
				if self.listing == Listing::Search {
					library::tr("ファイル図", "File plot")
				} else {
					i18n::msg(Msg::Split)
				},
				self.split,
				p,
			);
			x += 132.;
		}
		let left = x + 8.;
		let room = panel.right() - 16. - left;
		if room < 30. {
			return;
		}
		if self.listing == Listing::Folders && width_of(c, &info, 12.) > room {
			let (total, free) = self.effective_volume_info(d);
			info = if total > 0 {
				format!("{}  {}", i18n::msg(Msg::DiscFree), size(free))
			} else {
				size(d.t.allocated_bytes[0])
			};
		}
		text(c, left, y + 5., room, 12., p.dim, info, 1.);
	}

	fn draw_list_rows(&mut self, c: &mut Canvas<'_>, panel: Bounds, d: &Data, growth: bool, p: Palette) {
		let (left, right) = (panel.x + 8., panel.right() - 22.);
		let grow_w = if growth { 104. } else { 0. };
		let age_x = right - 92.;
		let grow_x = age_x - grow_w;
		let size_x = grow_x - 100.;
		let bar_w = ((size_x - left) * 0.24).clamp(90., 220.);
		let bar_x = size_x - bar_w - 4.;
		let name_w = bar_x - left - 16.;

		let mut heads = vec![
			(left + 28., name_w - 28., 0, i18n::msg(Msg::ColName).to_owned(), 0.),
			(size_x, 94., BY_SIZE, i18n::msg(Msg::ColAllocated).to_owned(), 1.),
			(age_x, 88., 4, i18n::msg(Msg::ColAge).to_owned(), 1.),
		];
		if let Some(then) = d.earlier.filter(|_| growth) {
			let age = disc::age_text(d.t.scanned_at_unix_secs - then);
			heads.push((grow_x, 98., BY_GROWTH, i18n::fmt(Msg::ListGrewFmt, &[("age", &age)]), 1.));
		}
		for (x, width, col, label, align) in heads {
			let r = area(x, TOP - 33., width, 28.);
			self.hits.push((r, Action::Sort(col)));
			if self.hover == Some(Action::Sort(col)) {
				c.rect(r, 5., p.sel, 0.);
			}
			let active = self.sort == col;
			let arrow = match (active, self.desc) {
				(false, _) => "",
				(true, true) => " ↓",
				(true, false) => " ↑",
			};
			let ink = if active { p.ink } else { p.dim };
			text(c, x + 4., TOP - 29., width - 8., 12., ink, format!("{label}{arrow}"), align);
		}
		if bar_w >= 150. {
			let y = TOP - 29.;
			c.rect(area(bar_x, y + 6., 9., 9.), 2., p.mint, 0.);
			text(c, bar_x + 14., y, bar_w - 16., 11.5, p.dim, i18n::msg(Msg::ListTidyKey), 0.);
		}
		c.rect(area(panel.x + 1., TOP - 3., panel.w - 2., 1.), 0., p.edge, 0.);

		let rows: Vec<Id> = self.rows.iter().skip(self.offset).take(self.page).copied().collect();
		for (i, n) in rows.into_iter().enumerate() {
			let j = n.0 as usize;
			let y = TOP + i as f32 * ROW;
			let row = area(left, y, right - left, ROW - 1.);
			let caps = self.capabilities(d, n);
			let active = self.selected == Some(n) || self.selection.many.contains(&n);
			let hot = [Action::Row(n), Action::Toggle(n), Action::DiscPick(n)]
				.iter()
				.any(|&a| self.hover == Some(a));
			if active || hot {
				c.rect(row, 5., if active { p.sel } else { p.raised }, 0.);
			}
			if active {
				c.rect(area(left, y + 4., 3., ROW - 9.), 1.5, p.accent, 0.);
			}
			c.rect(area(left, y + ROW - 1., row.w, 1.), 0., p.edge, 0.);
			self.hits.push((row, Action::Row(n)));

			let folders = self.listing == Listing::Folders;
			let mut x = left + 6.;
			if folders {
				let mut depth = 0;
				let mut at = d.t.parent[j];
				while at.is_some() && at != Id(0) && depth < DEEPEST {
					depth += 1;
					at = d.t.parent[at.0 as usize];
				}
				x += (depth as f32 * INDENT).min((name_w - 216.).max(0.));
				if d.dir(n) && d.t.first_child[j].is_some() {
					let toggle = area(x, y, 24., ROW - 1.);
					self.hits.push((toggle, Action::Toggle(n)));
					let ink = if self.hover == Some(Action::Toggle(n)) { p.ink } else { p.dim };
					let mark = if self.expanded.contains(&n) { "▼" } else { "▶" };
					text(c, x, y + 6., 24., 10., ink, mark, 0.5);
				}
				x += 26.;
			}
			let slack = Self::is_vhdx_slack_node(d, n);
			let quiet = caps.is_cleaned || d.hidden[j];
			let ink = if quiet { p.dim } else { p.blue };
			if d.dir(n) {
				folder(c, x, y + 7., ink);
			} else if slack || d.is_unexpanded_vhdx(n) {
				disk_icon(c, x, y + 7., p.accent);
			} else {
				c.rect(area(x + 3., y + 6., 12., 16.), 2., ink, 1.);
			}
			x += 26.;

			let branch = if caps.is_staged || caps.is_cleaned {
				0
			} else {
				self.basket_branch_bytes_for(n)
			};
			let moved = matches!(self.staged_action_for(n), Some(PlannedAction::MoveToArchive { .. }));
			let badge = if caps.is_cleaned {
				Some((i18n::msg(Msg::ItemCleanedBadge).to_owned(), p.dim))
			} else if moved {
				Some((i18n::msg(Msg::BadgeMoveChecked).to_owned(), p.mint))
			} else if caps.is_staged {
				Some((i18n::msg(Msg::BadgeChecked).to_owned(), p.mint))
			} else if branch > 0 {
				Some((format!("● −{}", size(branch)), p.mint))
			} else {
				None
			};
			let badge_w = if badge.is_some() || caps.is_protected { 96. } else { 0. };
			let room = (left + name_w - badge_w - x).max(24.);
			let name = if slack { i18n::msg(Msg::StateVhdxSlack) } else { d.name(n) };
			text(c, x, y + 4., room, 13., if quiet { p.dim } else { p.ink }, name, 0.);
			if !folders {
				let after = width_of(c, name, 13.) + 14.;
				if room > after + 60. {
					let parent = d.t.parent[j];
					let place = fit_path_middle(c, &friendly_display_path(&d.path(parent)), 11.5, room - after);
					text(c, x + after, y + 5., room - after, 11.5, p.dim, place, 0.);
				}
			}
			if let Some((label, ink)) = badge {
				text(c, left + name_w - 94., y + 5., 90., 11.5, ink, label, 1.);
			} else if caps.is_protected {
				lock_icon(c, left + name_w - 22., y + 7., p.dim);
			}

			let bytes = d.t.allocated_bytes[j];
			let track = area(bar_x, y + 11., bar_w, 7.);
			let part = |b: u64| track.w * (b as f64 / self.widest as f64).min(1.) as f32;
			c.rect(track, 3.5, p.bg, 0.);
			if bytes > 0 {
				c.rect(area(track.x, track.y, part(bytes).max(3.), track.h), 3.5, p.blue, 0.);
				let tidy = if caps.is_cleaned {
					0
				} else {
					disc::tidy_bytes(d, &self.tidy_nodes.1, n)
				};
				if tidy > 0 {
					c.rect(area(track.x, track.y, part(tidy).max(3.), track.h), 3.5, p.mint, 0.);
				}
			}
			text(c, size_x, y + 4., 90., 13., p.ink, size(bytes), 1.);
			if growth {
				let more = d.delta(n);
				if more != 0 {
					let ink = if more > 0 { p.rose } else { p.mint };
					text(c, grow_x, y + 5., 94., 12., ink, signed(more), 1.);
				}
			}
			let cache = d.t.category[j] == ReclaimCategory::RegenerableCache;
			let age = age_with_temp(d.t.scanned_at_unix_secs, d.t.mtime_unix_secs[j], cache);
			text(c, age_x, y + 5., 84., 12., p.dim, age, 1.);
		}
	}

	fn draw_gone_rows(&mut self, c: &mut Canvas<'_>, panel: Bounds, d: &Data, p: Palette) {
		let (left, right) = (panel.x + 8., panel.right() - 22.);
		text(c, left + 8., TOP - 29., 600., 12., p.dim, i18n::msg(Msg::ColVanishedHdr), 0.);
		c.rect(area(panel.x + 1., TOP - 3., panel.w - 2., 1.), 0., p.edge, 0.);
		for (i, (parent, name, bytes)) in d.vanished.iter().skip(self.offset).take(self.page).enumerate() {
			let y = TOP + i as f32 * ROW;
			let row = area(left, y, right - left, ROW - 1.);
			let action = Action::JumpToNode(*parent);
			if self.hover == Some(action) {
				c.rect(row, 5., p.raised, 0.);
			}
			c.rect(area(left, y + ROW - 1., row.w, 1.), 0., p.edge, 0.);
			self.hits.push((row, action));
			let place = fit_path_middle(c, &friendly_display_path(&d.path(*parent)), 13., row.w * 0.5);
			text(c, left + 8., y + 4., row.w - 130., 13., p.ink, format!("{name}   ‹   {place}"), 0.);
			text(c, right - 118., y + 4., 110., 13., p.ink, size(*bytes), 1.);
		}
	}

	/// What the selected row is, in one sentence.
	fn list_story(&self, d: &Data, n: Id, p: Palette) -> (String, u32) {
		let i = n.0 as usize;
		let bytes = d.t.allocated_bytes[i];
		let tidy = disc::tidy_bytes(d, &self.tidy_nodes.1, n);
		let flags = d.t.flags[i];
		let dim = |m: Msg| (i18n::msg(m).to_owned(), p.dim);
		if let Some(error) = self.last_exec_errors.get(&n) {
			(error.clone(), p.rose)
		} else if self.capabilities(d, n).is_cleaned {
			dim(Msg::ItemCleanedBadge)
		} else if Self::is_vhdx_slack_node(d, n) {
			dim(Msg::InspVhdxSlackExplain)
		} else if tidy > 0 {
			let words = i18n::fmt(Msg::DiscTidyFmt, &[("size", &size(tidy)), ("pct", &share(tidy, bytes))]);
			(words, p.mint)
		} else if flags.contains(Flags::ACCESS_DENIED) {
			dim(Msg::StateUnreadable)
		} else if flags.contains(Flags::IS_SYMLINK_OR_JUNCTION) {
			dim(Msg::StateLink)
		} else if flags.contains(Flags::IS_CLOUD_PLACEHOLDER) {
			dim(Msg::StateCloud)
		} else if d.hidden[i] {
			dim(Msg::StateHidden)
		} else if Self::shrink_suggestion(d, n).is_some() {
			dim(Msg::ListVhdxStory)
		} else if d.t.is_virtual_guest_node(n) {
			dim(Msg::InspWslGuestExplain)
		} else if disc::is_system(d, n) {
			dim(Msg::DiscSystem)
		} else if d.removable(n) == 0 && bytes > 0 {
			dim(Msg::TempInUse)
		} else if d.t.evidence[i] == ClassificationEvidence::None {
			dim(Msg::DiscNoTidy)
		} else {
			(evidence_text(d.t.evidence[i]).to_owned(), p.dim)
		}
	}

	/// The next step that fits the selected row best.
	fn list_step(&self, d: &Data, n: Id) -> Option<(Action, Msg)> {
		let caps = self.capabilities(d, n);
		if caps.is_cleaned || d.hidden[n.0 as usize] {
			None
		} else if caps.can_empty_recycle_bin {
			Some((Action::AskEmptyRecycleBin, Msg::CtxEmptyBin))
		} else if caps.can_compact_vhdx_now {
			Some((Action::AskCompactVhdx(n), Msg::CtxCompactVhdx))
		} else if !self.suggestions_for(d, n).is_empty() {
			Some((Action::DiscReview(n), Msg::DiscReviewBtn))
		} else if Self::shrink_suggestion(d, n).is_some() {
			Some((Action::DiscReview(n), Msg::ListShrinkBtn))
		} else if d.is_unexpanded_vhdx(n) {
			Some((Action::Open(n), Msg::DiscOpenBtn))
		} else if d.dir(n) && d.t.first_child[n.0 as usize].is_some() {
			Some((Action::DiscOpen(n), Msg::DiscOpenBtn))
		} else if caps.can_open_in_os {
			Some((Action::RevealNodeOs(n), Msg::CtxRevealOs))
		} else if caps.can_copy_wsl_cmd {
			Some((Action::CopyWslInspectCmd(n), Msg::CtxCopyWslCmd))
		} else {
			None
		}
	}

	pub(super) fn draw_list_card(&mut self, c: &mut Canvas<'_>, card: Bounds, d: &Data, p: Palette) {
		let x = card.x + 18.;
		if !self.selection.many.is_empty() {
			let count = i18n::fmt(Msg::BatchCount, &[("n", &self.selection.many.len().to_string())]);
			text(c, x, card.y + 13., card.w - 630., 15., p.ink, count, 0.);
			let bytes = self.selection.bytes.unwrap_or_else(|| {
				self.selection
					.many
					.iter()
					.filter(|&&n| {
						let mut at = d.t.parent[n.0 as usize];
						while at.is_some() {
							if self.selection.many.contains(&at) {
								return false;
							}
							at = d.t.parent[at.0 as usize];
						}
						true
					})
					.map(|n| d.t.allocated_bytes[n.0 as usize])
					.fold(0u64, u64::saturating_add)
			});
			self.selection.bytes = Some(bytes);
			text(
				c,
				x,
				card.y + 49.,
				card.w - 36.,
				12.,
				p.dim,
				format!(
					"{}  ·  {}  ·  Ctrl+I {}  ·  Ctrl+Shift+C {}",
					size(bytes),
					i18n::msg(Msg::BatchHint),
					library::tr("反転", "Invert"),
					library::tr("容量とパス", "Bytes and path")
				),
				0.,
			);
			if self.job.is_none() {
				let mut right = card.right() - 18.;
				for (a, label, width) in [
					(Action::Batch(true), Msg::BatchAdd, 212.),
					(Action::Batch(false), Msg::BatchRemove, 176.),
					(Action::ClearSelection, Msg::BatchClear, 112.),
				] {
					right -= width;
					draw_button(self, c, area(right, card.y + 8., width, 34.), a, i18n::msg(label), false, p);
					right -= 10.;
				}
			}
			return;
		}
		let Some(n) = self.selected.filter(|_| self.listing != Listing::Gone) else {
			let hint = if self.listing == Listing::Gone {
				Msg::VanishedExplain2
			} else {
				Msg::ListPickHint
			};
			text(c, x, card.y + 32., card.w - 36., 13., p.dim, i18n::msg(hint), 0.);
			return;
		};
		let mut at = card.right() - 18.;
		if self.job.is_none() {
			let y = card.y + 24.;
			let mut place = |width: f32| {
				at -= width;
				let r = area(at, y, width, 38.);
				at -= 10.;
				r
			};
			let menu = place(112.);
			draw_button(self, c, menu, Action::ListMenu(n), i18n::msg(Msg::ListMoreBtn), false, p);
			let caps = self.capabilities(d, n);
			if self.may_check(d, n) && !caps.can_empty_recycle_bin {
				let label = if caps.is_staged || caps.is_partial {
					Msg::ListTakeOutBtn
				} else if self.has_parts_to_tidy(d, n) {
					Msg::ListPutPartsBtn
				} else {
					Msg::ListPutInBtn
				};
				let r = place(190.);
				draw_button(self, c, r, Action::ToggleCheck(n), i18n::msg(label), false, p);
			}
			if let Some((action, label)) = self.list_step(d, n) {
				let r = place(212.);
				// The Basket holds the only gold step once something is in it.
				if self.basket_exact.is_empty() {
					draw_mint_cta(self, c, r, action, i18n::msg(label), p);
				} else {
					draw_button(self, c, r, action, i18n::msg(label), false, p);
				}
			}
		}
		let tw = (at - x - 10.).max(120.);
		let bytes = size(d.t.allocated_bytes[n.0 as usize]);
		let name = if Self::is_vhdx_slack_node(d, n) {
			i18n::msg(Msg::StateVhdxSlack)
		} else {
			d.name(n)
		};
		text(c, x, card.y + 9., tw - 104., 15., p.ink, name, 0.);
		text(c, x + tw - 100., card.y + 9., 100., 15., p.ink, bytes, 1.);
		let path = fit_path_middle(c, &friendly_display_path(&d.path(n)), 11.5, tw);
		text(c, x, card.y + 34., tw, 11.5, p.dim, path, 0.);
		let (story, ink) = self.list_story(d, n, p);
		text(c, x, card.y + 56., tw, 12.5, ink, story, 0.);
	}
}

impl State {
	pub(super) fn visible_selection(&self) -> impl Iterator<Item = Id> + '_ {
		let rows = if self.browsing() {
			self.files.comparison().unwrap_or(&self.rows)
		} else {
			&self.rows
		};
		rows.iter().copied()
	}
	pub(super) fn invert_visible(&mut self) {
		if self.modal != ModalKind::None
			|| self.context_menu.is_some()
			|| self.active_tab != WorkspaceTab::Explorer
			|| matches!(self.listing, Listing::Gone | Listing::Groups)
			|| self.browsing() && (self.files.preview() || self.files.panel.is_some())
		{
			return;
		}
		let mut ids = self
			.visible_selection()
			.filter(|n| !self.selection.many.contains(n) && Some(*n) != self.selected);
		let next = ids.next();
		let mut many: HashSet<_> = ids.collect();
		if !many.is_empty() {
			many.extend(next);
		}
		self.selected = next;
		self.selection = Selection {
			bytes: None,
			many,
			anchor: next,
		};
		self.reveal = true;
	}
	pub(super) fn select_row(&mut self, n: Id, ctrl: bool, shift: bool) {
		if self.browsing() {
			self.files.focus_photo(n);
		}
		let rows = if self.browsing() {
			self.files.comparison().unwrap_or(&self.rows)
		} else {
			&self.rows
		};
		self.selection.bytes = None;
		let mut focus = Some(n);
		let selection = &mut self.selection;
		if shift {
			let anchor = *selection.anchor.get_or_insert(self.selected.unwrap_or(n));
			if !ctrl {
				selection.many.clear();
			}
			if let (Some(a), Some(b)) = (rows.iter().position(|&r| r == anchor), rows.iter().position(|&r| r == n)) {
				selection.many.extend(&rows[a.min(b)..=a.max(b)]);
			}
		} else if ctrl {
			selection.anchor = Some(n);
			if selection.many.is_empty() {
				selection.many.extend(self.selected);
			}
			if !selection.many.insert(n) {
				selection.many.remove(&n);
				focus = rows.iter().find(|r| selection.many.contains(r)).copied();
			}
		} else {
			selection.many.clear();
			selection.anchor = Some(n);
		}
		if selection.many.len() < 2 {
			selection.many.clear();
		}
		self.selected = focus;
		self.reveal = true;
	}

	pub(super) fn batch(&mut self, add: bool) {
		let Some(d) = self.data.clone() else { return };
		let selection = &self.selection.many;
		let changed;
		let mut rejected = None;
		if add {
			let mut eligible = HashSet::new();
			for &n in selection {
				if self.may_check(&d, n)
					&& !self.is_target_or_branch_checked(n)
					&& !Self::is_recycle_bin_node(&d, n)
					&& !Self::is_vhdx_slack_node(&d, n)
					&& !Self::is_rust_surgical(&d, n)
					&& d.removable(n) == d.t.allocated_bytes[n.0 as usize]
					&& (!d.dir(n) || foreign_in_build(&d.t, n).is_empty())
				{
					eligible.insert(n);
				}
			}
			let protected = self.keep_copies(&mut eligible);
			let mut roots: Vec<_> = eligible
				.iter()
				.copied()
				.filter(|&n| !unstorage_core::basket::has_selected_parent(&d.t, &eligible, n))
				.collect();
			roots.sort_unstable_by_key(|id| id.0);
			let candidates = roots.into_iter().map(|n| StagedCandidate {
				node: n,
				action: PlannedAction::MoveToTrash,
				reclaimable_bytes: d.removable(n),
				reason: Self::describe_node_reason(&d, n),
				proposed_by_mcp: false,
			});
			(changed, rejected) = self.basket.stage_selection(&d.t, candidates);
			if protected {
				rejected = Some(if i18n::is_ja() {
					"同一内容を1つ残しました"
				} else {
					"Kept one matching copy"
				});
			}
		} else {
			changed = self.basket.unstage_selection(selection);
		}
		let skipped = selection.len() - changed;
		self.refresh_basket_visuals();
		self.notice = i18n::fmt(Msg::BatchResult, &[("n", &changed.to_string()), ("skip", &skipped.to_string())]);
		if let Some(reason) = rejected {
			self.notice.push_str("  ");
			self.notice.push_str(reason);
		}
	}
}

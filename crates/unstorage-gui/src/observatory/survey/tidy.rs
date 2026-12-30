//! `② 減らす`: everything that can go, as one list.
//!
//! Three sections by what it means to let go of something: apps create it again, only the user can tell, or it takes its
//! own procedure. A row shows a single amount, which is what its box puts into the Basket. The Basket itself holds the
//! choice, so nothing here can disagree with it. How far a Rust `target/` is cleaned is decided in this file alone.

use super::super::i18n::{self, Msg};
use super::draw::{Palette, draw_button, draw_checkbox, draw_glass_surface, draw_mint_cta, fit_path_middle, text};
use super::*;
use unstorage_core::{InsightKind, PlannedAction, RustTargetTrimPlan, StagedCandidate, TrustTier, analyze_rust_target_trim};
use unstorage_scan::SteamPlayState;

const RECENT_DAYS: u32 = 7;
pub(super) const SCOPES: usize = 4;
pub(super) const SCOPE_H: f32 = 40.;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Section {
	/// Apps and builds create it again.
	Remake,
	/// Made or fetched by the user. Never chosen in bulk.
	Own,
	/// Freed by a procedure of its own, outside the Basket.
	Special,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Line {
	Head(Section),
	Row(usize),
	Steam(usize),
	/// One of the levels of the open `target/`.
	Scope(usize, usize),
	/// Where the open row is, why it is listed, and what else can be done with it.
	Facts(usize),
	Content(Id, bool),
}

impl Line {
	const fn height(self) -> f32 {
		match self {
			Self::Head(_) => 34.,
			Self::Row(_) | Self::Steam(_) => 54.,
			Self::Scope(..) => SCOPE_H,
			Self::Facts(_) => 70.,
			Self::Content(..) => 30.,
		}
	}
}

/// What one level of a `target/` takes right now.
pub(super) struct ScopePick {
	old: OldBuilds,
	nodes: Vec<Id>,
	node_bytes: u64,
	reason: &'static str,
}

impl ScopePick {
	pub(super) fn bytes(&self) -> u64 {
		self.node_bytes.saturating_add(self.old.bytes())
	}
}

/// Name of a level and what it means for the next build.
const fn scope_words(scope: usize, has_old: bool) -> (Msg, Msg) {
	match scope {
		1 if !has_old => (Msg::ScopeIncrementalOnly, Msg::ScopeIncrementalThen),
		0 => (Msg::ScopeOld, Msg::ScopeOldThen),
		1 => (Msg::ScopeIncremental, Msg::ScopeIncrementalThen),
		2 => (Msg::ScopePrograms, Msg::ScopeProgramsThen),
		_ => (Msg::ScopeAll, Msg::ScopeAllThen),
	}
}

pub(super) fn section_of(d: &Data, ins: &DiscoveryInsight) -> Section {
	let slack = ins.node.is_some_and(|n| State::is_vhdx_slack_node(d, n));
	if slack || ins.kind == InsightKind::SystemRecycleBin || ins.tier == TrustTier::ExternalToolHandoff {
		Section::Special
	} else if ins.tier == TrustTier::DirectBasketSafe {
		Section::Remake
	} else {
		Section::Own
	}
}

fn now_of(d: &Data) -> i64 {
	if d.t.scanned_at_unix_secs > 0 {
		d.t.scanned_at_unix_secs
	} else {
		current_unix_secs()
	}
}

pub(super) fn trim_plan(d: &Data, target: Id) -> RustTargetTrimPlan {
	analyze_rust_target_trim(&d.t, target, now_of(d), RECENT_DAYS)
}

/// Whether `path` lies in the folder or drive that was scanned. Launchers write the same place in different ways.
fn is_below(path: &Path, root: &str) -> bool {
	let parts = |p: &str| -> Vec<String> {
		let same = if cfg!(windows) {
			p.replace('\\', "/").to_lowercase()
		} else {
			p.to_owned()
		};
		same.split('/').filter(|part| !part.is_empty()).map(str::to_owned).collect()
	};
	!root.is_empty() && parts(&path.to_string_lossy()).starts_with(&parts(root))
}

/// Last line to start at, so that the end of the list stays at the end of the view.
fn last_start(heights: &[f32], view: f32) -> usize {
	let mut left = view;
	let fits = heights
		.iter()
		.rev()
		.take_while(|&&h| {
			left -= h;
			left >= 0.
		})
		.count();
	heights.len() - fits.max(1).min(heights.len())
}

impl State {
	/// Whether the notes Cargo keeps below `target` are still being read. Folders inside WSL are never asked.
	fn old_builds_unknown(&self, d: &Data, target: Id) -> bool {
		!d.t.is_virtual_guest_node(target) && self.old_build_bytes(target).is_none()
	}

	/// The gentlest level of a project in use depends on what is still being looked up, so nothing is offered until then.
	pub(super) fn scope_is_pending(&self, d: &Data, plan: &RustTargetTrimPlan) -> bool {
		let target = plan.target_node;
		!plan.is_idle() && !self.insight_scope_choice.contains_key(&target) && self.old_builds_unknown(d, target)
	}

	/// Chosen cleanup level of a `target/`: 0 old versions, 1 incremental caches as well, 2 all but the programs,
	/// 3 everything. Programs are given up only when the user picks that level.
	pub(super) fn rust_scope(&self, plan: &RustTargetTrimPlan) -> usize {
		let default = if plan.is_idle() {
			2
		} else if self.old_build_bytes(plan.target_node).is_some_and(|b| b > 0) {
			0
		} else if plan.incremental_only_bytes > 0 {
			1
		} else {
			2
		};
		self.insight_scope_choice.get(&plan.target_node).copied().unwrap_or(default)
	}

	pub(super) fn scope_pick(&self, d: &Data, plan: &RustTargetTrimPlan, scope: usize) -> ScopePick {
		let (nodes, reason) = match scope {
			0 => (&[][..], ""),
			1 => (&plan.incremental_nodes[..], plan.incremental_only_impact),
			2 => (&plan.intermediate_nodes[..], plan.intermediate_impact),
			_ => (&plan.full_clean_nodes[..], plan.full_clean_impact),
		};
		let nodes: Vec<Id> = nodes.iter().copied().filter(|&n| !self.is_node_cleaned(n)).collect();
		let node_bytes = nodes.iter().map(|n| d.t.allocated_bytes[n.0 as usize]).sum();
		let old = self.old_builds.get(&plan.target_node).cloned().flatten();
		ScopePick {
			// The wider levels take the folders with old versions as a whole.
			old: old.filter(|_| scope <= 1).unwrap_or_default(),
			nodes,
			node_bytes,
			reason,
		}
	}

	/// Puts one level of a `target/` into the Basket, in place of anything else chosen there.
	pub(super) fn stage_rust(&mut self, d: &Data, target: Id, scope: usize) -> Result<u64, String> {
		let plan = trim_plan(d, target);
		let pick = self.scope_pick(d, &plan, scope);
		if pick.bytes() == 0 {
			return Err(i18n::msg(Msg::NoticeNoCargoOutput).to_owned());
		}
		let live = !d.t.root_path.is_empty() && Path::new(&d.t.root_path).exists();
		let old = pick.old.folders.into_iter().map(|(node, bytes, versions)| {
			let reason = i18n::fmt(Msg::OldBuildsReasonFmt, &[("n", &disc::grouped(versions))]);
			(node, PlannedAction::RemoveOldBuilds, bytes, reason)
		});
		let whole = pick
			.nodes
			.into_iter()
			.filter(|&n| !live || d.t.is_virtual_guest_node(n) || Path::new(&d.path(n)).exists())
			.map(|n| {
				let bytes = d.t.allocated_bytes[n.0 as usize];
				(n, PlannedAction::MoveToTrash, bytes, pick.reason.to_owned())
			});
		let items: Vec<_> = old.chain(whole).collect();
		if items.is_empty() {
			return Err(i18n::msg(Msg::NoticeNoCargoOutput).to_owned());
		}
		self.unstage_overlapping(d, target);
		let mut staged = 0_u64;
		for (node, action, reclaimable_bytes, reason) in items {
			let candidate = StagedCandidate {
				node,
				action,
				reclaimable_bytes,
				reason,
				proposed_by_mcp: false,
			};
			self.basket.stage(&d.t, candidate).map_err(str::to_owned)?;
			staged = staged.saturating_add(reclaimable_bytes);
		}
		// What is in the Basket keeps its name when the default changes later.
		self.insight_scope_choice.insert(target, scope);
		self.refresh_basket_visuals();
		Ok(staged)
	}

	/// Picks a level. A `target/` that is in the Basket already follows at once.
	pub(super) fn pick_scope(&mut self, target: Id, scope: usize) {
		let Some(d) = self.data.clone() else {
			return;
		};
		// A part on its way to another drive was chosen on purpose and is not swapped for something else.
		if self.basket.items().iter().any(|c| {
			matches!(c.action, PlannedAction::MoveToArchive { .. })
				&& (d.t.is_ancestor(target, c.node, true) || d.t.is_ancestor(c.node, target, true))
		}) {
			i18n::msg(Msg::NoticeMovesElsewhere).clone_into(&mut self.notice);
			return;
		}
		self.insight_scope_choice.insert(target, scope.min(SCOPES - 1));
		if self.is_target_or_branch_checked(target)
			&& let Err(e) = self.stage_rust(&d, target, scope.min(SCOPES - 1))
		{
			self.notice = e;
		}
	}

	/// The plan of a Rust finding whose level can be picked.
	pub(super) fn rust_plan_of(&self, d: &Data, ins: &DiscoveryInsight) -> Option<RustTargetTrimPlan> {
		let target = ins.node.filter(|_| ins.kind == InsightKind::RustTargetSurgical)?;
		self.capabilities(d, target).can_pick_rust_scope.then(|| trim_plan(d, target))
	}

	fn basket_bytes_of(&self, d: &Data, ins: &DiscoveryInsight) -> u64 {
		Self::insight_effective_targets(d, ins).into_iter().fold(0, |sum: u64, n| {
			let bytes = if self.is_node_staged(n) {
				d.removable(n)
			} else {
				self.basket_branch_bytes_for(n)
			};
			sum.saturating_add(bytes)
		})
	}

	pub(super) fn insight_is_gone(&self, d: &Data, ins: &DiscoveryInsight) -> bool {
		if ins.kind == InsightKind::SystemRecycleBin && self.live_recycle_bytes().is_some_and(|b| b < (16 << 20)) {
			return true;
		}
		if let Some(plan) = self.rust_plan_of(d, ins) {
			return self.scope_pick(d, &plan, SCOPES - 1).bytes() == 0;
		}
		let targets = Self::insight_effective_targets(d, ins);
		!targets.is_empty() && targets.iter().all(|&n| self.is_used_up(d, n))
	}

	fn insight_bytes(&self, ins: &DiscoveryInsight) -> u64 {
		if ins.kind == InsightKind::SystemRecycleBin {
			self.live_recycle_bytes().unwrap_or(ins.allocated_bytes)
		} else if ins.reclaimable_bytes > 0 {
			ins.reclaimable_bytes
		} else {
			ins.allocated_bytes
		}
	}

	pub(super) fn insight_can_be_checked(&self, d: &Data, ins: &DiscoveryInsight) -> bool {
		section_of(d, ins) == Section::Remake
			&& ins.reclaimable_bytes > 0
			&& Self::insight_effective_targets(d, ins).iter().any(|&n| self.can_check_node(d, n))
	}

	pub(super) fn insight_can_be_archived(&self, d: &Data, ins: &DiscoveryInsight) -> bool {
		section_of(d, ins) == Section::Own
			&& ins.reclaimable_bytes > 0
			&& matches!(
				ins.kind,
				InsightKind::GameMediaInDocuments
					| InsightKind::ModelWeightsCluster
					| InsightKind::DownloadsInstallers
					| InsightKind::DownloadsExtractedArchive
					| InsightKind::DownloadsLargeFiles
			)
			&& Self::insight_effective_targets(d, ins)
				.iter()
				.any(|&n| self.capabilities(d, n).can_stage_archive)
	}

	/// Used within the last days, so that taking it now would only make the user wait for it to come back.
	fn is_in_use(d: &Data, ins: &DiscoveryInsight) -> bool {
		ins.kind == InsightKind::RegenerableBuildOrAppCache
			&& ins.node.is_some_and(|n| {
				let changed = d.t.mtime_unix_secs[n.0 as usize];
				changed > 0 && now_of(d).saturating_sub(changed) < i64::from(RECENT_DAYS) * 86_400
			})
	}

	/// Puts everything apps create again into the Basket, each at the level its row shows.
	pub(super) fn add_all_safe_to_basket(&mut self) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let (added, left) = self.stage_remakes(&d, None);
		self.tell_what_was_added(added, left);
	}

	/// A project in use without old versions or incremental caches: the next level costs a full build, so it takes a choice.
	pub(super) fn scope_is_costly(&self, plan: &RustTargetTrimPlan) -> bool {
		!plan.is_idle() && !self.insight_scope_choice.contains_key(&plan.target_node) && self.rust_scope(plan) >= 2
	}

	/// Puts what apps create again into the Basket, below `inside` or everywhere. Returns the bytes and how many were left out.
	pub(super) fn stage_remakes(&mut self, d: &Data, inside: Option<Id>) -> (u64, usize) {
		self.files.load();
		let (mut added, mut left) = (0_u64, 0_usize);
		for ins in d.insights.iter().filter(|i| section_of(d, i) == Section::Remake) {
			let Some(node) = ins.node.filter(|&n| inside.is_none_or(|top| d.t.is_ancestor(top, n, false))) else {
				continue;
			};
			if self.files.excluded_path(&d.path(node)) {
				left += 1;
				continue;
			}
			// What is in the Basket already was chosen on purpose, maybe with a narrower scope.
			if self.is_target_or_branch_checked(node) || !self.can_check_node(d, node) {
				continue;
			}
			if !d.t.is_virtual_guest_node(node) && !Path::new(&d.path(node)).exists() {
				continue;
			}
			let plan = self.rust_plan_of(d, ins);
			if Self::is_in_use(d, ins) || plan.is_some_and(|p| self.scope_is_pending(d, &p) || self.scope_is_costly(&p)) {
				left += 1;
			} else if let Ok(bytes) = self.stage_single_for_delete(d, node) {
				added = added.saturating_add(bytes);
			}
		}
		self.refresh_basket_visuals();
		(added, left)
	}

	pub(super) fn tell_what_was_added(&mut self, added: u64, left: usize) {
		self.notice = match (added, left) {
			(0, 0) => i18n::msg(Msg::NoticeNothingToAdd).to_owned(),
			(_, 0) => i18n::fmt(Msg::NoticeCheckedFmt, &[("size", &size(self.staged_total_bytes))]),
			_ => i18n::fmt(Msg::NoticeLeftInUseFmt, &[("n", &left.to_string())]),
		};
	}

	/// Everything the list shows, from top to bottom.
	fn tidy_lines(&mut self, d: &Data) -> Vec<Line> {
		let mut rows: Vec<(Section, u64, Line)> = d
			.insights
			.iter()
			.enumerate()
			.filter(|(_, ins)| !self.insight_is_gone(d, ins))
			// The largest first, by what could go at most: rows stay in place when a level changes.
			.map(|(i, ins)| (section_of(d, ins), self.insight_bytes(ins), Line::Row(i)))
			.collect();
		for (i, game) in self.ensure_steam_games().iter().enumerate() {
			if matches!(game.state, SteamPlayState::Dormant { .. }) && is_below(&game.library_path, &d.t.root_path) {
				rows.push((Section::Special, game.size_on_disk_bytes, Line::Steam(i)));
			}
		}
		rows.sort_by_key(|&(section, bytes, _)| (section, std::cmp::Reverse(bytes)));
		let mut lines = Vec::with_capacity(rows.len() + 12);
		let mut last = None;
		for (section, _, line) in rows {
			if last.replace(section) != Some(section) {
				lines.push(Line::Head(section));
			}
			lines.push(line);
			if let Line::Row(i) = line
				&& self.selected_insight == Some(i)
			{
				let ins = &d.insights[i];
				if self.rust_plan_of(d, ins).is_some() {
					lines.extend((0..SCOPES).map(|scope| Line::Scope(i, scope)));
					lines.push(Line::Facts(i));
				} else {
					lines.push(Line::Facts(i));
					let allow = self.insight_can_be_checked(d, ins);
					lines.extend(Self::insight_inline_children(d, ins).into_iter().map(|n| Line::Content(n, allow)));
				}
			}
		}
		lines
	}

	/// Opens `② 減らす` with one finding unfolded and in view.
	pub(super) fn open_tidy_at(&mut self, d: &Data, index: usize) {
		self.selected_insight = Some(index);
		let at = self.tidy_lines(d).iter().position(|&l| l == Line::Row(index)).unwrap_or(0);
		self.insights_offset = at.saturating_sub(1);
		self.active_tab = WorkspaceTab::Suggestions;
	}

	pub(super) fn draw_tidy_tab(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let panel = area(12., 54., w - 24., h - 152.);
		let tier = self.visual_tier;
		let corner = if tier >= 3 { 12. } else { 8. };
		draw_glass_surface(c, panel, [corner; 4], tier, false, self.effective_theme(), p);

		let button_w = 250.;
		let (x, inner_w) = (panel.x + 18., panel.w - 36.);
		text(
			c,
			x,
			panel.y + 12.,
			inner_w - button_w - 16.,
			17.,
			p.ink,
			i18n::msg(Msg::TidyTitle),
			0.,
		);
		text(
			c,
			x + 1.,
			panel.y + 40.,
			inner_w - button_w - 16.,
			12.,
			p.dim,
			i18n::msg(Msg::TidySub),
			0.,
		);
		if self.job.is_none() && d.insights.iter().any(|i| section_of(&d, i) == Section::Remake) {
			let r = area(x + inner_w - button_w, panel.y + 16., button_w, 34.);
			draw_button(self, c, r, Action::AddAllSafeToBasket, i18n::msg(Msg::TidyPickAll), false, p);
		}

		let lines = self.tidy_lines(&d);
		let top = panel.y + 66.;
		let bottom = panel.bottom() - 8.;
		c.rect(area(panel.x + 8., top - 1., panel.w - 16., 1.), 0., p.edge, 0.);
		if lines.is_empty() {
			text(c, x, top + 16., inner_w, 13., p.dim, i18n::msg(Msg::TidyEmpty), 0.);
			return;
		}
		let heights: Vec<f32> = lines.iter().map(|l| l.height()).collect();
		self.insights_offset = self.insights_offset.min(last_start(&heights, bottom - top));
		let start = self.insights_offset;
		let mut y = top;
		for &line in &lines[start..] {
			let r = area(panel.x + 10., y, panel.w - 28., line.height());
			if r.bottom() > bottom {
				break;
			}
			match line {
				Line::Head(section) => {
					let msg = match section {
						Section::Remake => Msg::TidyRemake,
						Section::Own => Msg::TidyOwn,
						Section::Special => Msg::TidySpecial,
					};
					text(c, r.x + 8., r.y + 10., r.w - 16., 12.5, p.dim, i18n::msg(msg), 0.);
				}
				Line::Row(i) => self.draw_tidy_row(c, r, &d, i, p),
				Line::Steam(i) => self.draw_steam_row(c, r, i, p),
				Line::Scope(i, scope) => {
					if let Some(plan) = self.rust_plan_of(&d, &d.insights[i]) {
						self.draw_scope_row(c, area(r.x + 38., r.y, r.w - 176., r.h), &d, &plan, scope, p);
					}
				}
				Line::Facts(i) => self.draw_facts(c, area(r.x + 44., r.y, r.w - 56., r.h), &d, i, p),
				Line::Content(node, allow) => self.draw_content_row(c, area(r.x + 38., r.y, r.w - 38., r.h), &d, node, allow, p),
			}
			y += line.height();
		}
		let total: f32 = heights.iter().sum();
		let view = bottom - top;
		if total > view {
			let track = area(panel.right() - 12., top + 4., 4., view - 8.);
			c.rect(track, 2., p.bg, 0.);
			let above: f32 = heights[..start].iter().sum();
			let len = (track.h * view / total).max(24.);
			let at = (above / (total - view).max(1.)).min(1.) * (track.h - len);
			c.rect(area(track.x, track.y + at, 4., len), 2., p.dim, 0.);
		}
	}

	fn draw_tidy_row(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, i: usize, p: Palette) {
		let ins = &d.insights[i];
		let open = self.selected_insight == Some(i);
		let plan = self.rust_plan_of(d, ins);
		let chosen = self.basket_bytes_of(d, ins);
		let pending = chosen == 0 && plan.as_ref().is_some_and(|plan| self.scope_is_pending(d, plan));
		let remade_here = section_of(d, ins) == Section::Remake && ins.node.is_some_and(|n| !d.t.is_virtual_guest_node(n));
		let (offered, words) = if let Some(plan) = &plan {
			let scope = self.rust_scope(plan);
			let (name, then) = scope_words(scope, self.old_build_bytes(plan.target_node).is_some_and(|b| b > 0));
			let words = if pending {
				i18n::msg(Msg::ScopePending).to_owned()
			} else {
				i18n::fmt(Msg::ScopeRowFmt, &[("name", i18n::msg(name)), ("then", i18n::msg(then))])
			};
			(self.scope_pick(d, plan, scope).bytes(), words)
		} else if Self::is_in_use(d, ins) && section_of(d, ins) == Section::Remake {
			(self.insight_bytes(ins), i18n::msg(Msg::TidyInUse).to_owned())
		} else if ins.kind == InsightKind::RegenerableBuildOrAppCache && remade_here {
			(self.insight_bytes(ins), i18n::msg(Msg::TidyRemakeThen).to_owned())
		} else {
			(
				self.insight_bytes(ins),
				overlays::clean_human_subtitle(&ins.suggested_action).to_owned(),
			)
		};
		let checked = chosen > 0 && chosen >= offered;
		let partial = chosen > 0 && !checked;

		let act = Action::SelectInsight(i);
		if chosen > 0 || open {
			c.rect(r, 7., p.sel, 0.);
		} else if self.hover == Some(act) {
			c.rect(r, 7., p.raised, 0.);
		}
		c.rect(area(r.x, r.bottom() - 1., r.w, 1.), 0., p.edge, 0.);

		let text_x = r.x + 44.;
		if !pending && self.job.is_none() && self.insight_can_be_checked(d, ins) {
			let hit = area(r.x + 4., r.y + 8., 36., 38.);
			let mark = area(r.x + 13., r.y + 18., 18., 18.);
			draw_checkbox(self, c, hit, mark, Action::ToggleCheckInsight(i), checked, partial, p);
		}
		let toggle = area(r.right() - 122., r.y + 11., 112., 32.);
		self.hits.push((area(text_x, r.y, (toggle.x - 6. - text_x).max(40.), r.h), act));
		let label = if open {
			Msg::TidyClose
		} else if plan.is_some() {
			Msg::TidyScope
		} else if Self::insight_inline_children(d, ins).is_empty() {
			Msg::TidyMore
		} else {
			Msg::TidyInside
		};
		draw_button(self, c, toggle, act, i18n::msg(label), false, p);

		let amount_x = toggle.x - 112.;
		let amount = if pending {
			i18n::msg(Msg::OldBuildsSearching).to_owned()
		} else {
			size(if partial { chosen } else { offered })
		};
		let ink = if chosen > 0 { p.mint } else { p.ink };
		text(c, amount_x, r.y + 16., 98., 14., ink, amount, 1.);

		let mut right = amount_x;
		if let Some((action, label)) = self.special_action(d, ins) {
			let button = area(amount_x - 212., r.y + 11., 204., 32.);
			draw_button(self, c, button, action, i18n::msg(label), false, p);
			right = button.x;
		}
		let text_w = (right - text_x - 10.).max(40.);
		let named_by_place = matches!(ins.kind, InsightKind::RustTargetSurgical | InsightKind::RegenerableBuildOrAppCache);
		let title = ins
			.node
			.filter(|_| named_by_place)
			.map_or_else(|| ins.factual_title.clone(), |n| disc::spot_label(d, n));
		text(c, text_x, r.y + 7., text_w, 13.5, p.ink, title, 0.);
		text(c, text_x, r.y + 29., text_w, 11.5, p.dim, words, 0.);
	}

	/// The one step that frees something the Basket cannot take.
	fn special_action(&self, d: &Data, ins: &DiscoveryInsight) -> Option<(Action, Msg)> {
		if self.job.is_some() {
			return None;
		}
		if ins.kind == InsightKind::SystemRecycleBin {
			return Some((Action::AskEmptyRecycleBin, Msg::TidyEmptyBin));
		}
		if let Some(slack) = ins.node.filter(|&n| Self::is_vhdx_slack_node(d, n)) {
			let ready = self.capabilities(d, slack).can_compact_vhdx_now;
			return ready.then_some((Action::AskCompactVhdx(slack), Msg::TidyCompact));
		}
		if ins.rule_id == "system.hiberfil" {
			return Some((Action::CopyHiberfilOffCmd, Msg::ItemHiberfilBtn));
		}
		let windows = cfg!(windows) && ins.tier == TrustTier::ExternalToolHandoff && ins.rule_id.starts_with("system.windows_");
		windows.then_some((Action::OpenWindowsStorageSettings, Msg::BulkWinStorageBtn))
	}

	fn draw_steam_row(&mut self, c: &mut Canvas<'_>, r: Bounds, i: usize, p: Palette) {
		let Some(game) = self.ensure_steam_games().get(i).cloned() else {
			return;
		};
		c.rect(area(r.x, r.bottom() - 1., r.w, 1.), 0., p.edge, 0.);
		let days = match game.state {
			SteamPlayState::Dormant { days_since_played } => days_since_played,
			_ => 0,
		};
		let amount_x = r.right() - 234.;
		let text_w = (amount_x - r.x - 54.).max(40.);
		text(c, r.x + 44., r.y + 7., text_w, 13.5, p.ink, format!("Steam: {}", game.name), 0.);
		let words = i18n::fmt(Msg::TidySteamFmt, &[("n", &days.to_string())]);
		text(c, r.x + 44., r.y + 29., text_w, 11.5, p.dim, words, 0.);
		text(c, amount_x, r.y + 16., 98., 14., p.ink, size(game.size_on_disk_bytes), 1.);
		if self.job.is_none() {
			let button = area(r.right() - 122., r.y + 11., 112., 32.);
			draw_button(self, c, button, Action::OpenSteam, "Steam ↗", false, p);
		}
	}

	/// One level with what it means for the next build. Shared with `増えた所`.
	pub(super) fn draw_scope_row(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, plan: &RustTargetTrimPlan, scope: usize, p: Palette) {
		let bytes = self.scope_pick(d, plan, scope).bytes();
		let unknown = scope == 0 && self.old_builds_unknown(d, plan.target_node);
		let act = Action::PickInsightScope(plan.target_node, scope);
		let on = !self.scope_is_pending(d, plan) && self.rust_scope(plan) == scope;
		let enabled = bytes > 0 && !unknown && self.job.is_none();
		if enabled {
			self.hits.push((r, act));
			if self.hover == Some(act) {
				c.rect(r, 6., p.raised, 0.);
			}
		}
		let (cx, cy) = (r.x + 16., r.y + r.h / 2.);
		c.circle(cx, cy, 7., if on { p.mint } else { p.dim }, 1., 1.4);
		if on {
			c.circle(cx, cy, 3.6, p.mint, 1., 0.);
		}
		let (name, then) = scope_words(scope, self.old_build_bytes(plan.target_node).is_some_and(|b| b > 0));
		let text_w = (r.w - 140.).max(40.);
		let ink = if enabled || on { p.ink } else { p.dim };
		text(c, r.x + 34., r.y + 1., text_w, 12.5, ink, i18n::msg(name), 0.);
		let then = if scope == 0 && !unknown && bytes == 0 {
			Msg::ScopeOldNone
		} else {
			then
		};
		text(c, r.x + 34., r.y + 19., text_w, 11., p.dim, i18n::msg(then), 0.);
		let amount = if unknown {
			i18n::msg(Msg::OldBuildsSearching).to_owned()
		} else {
			size(bytes)
		};
		text(c, r.right() - 98., r.y + 9., 98., 12.5, ink, amount, 1.);
	}

	fn draw_facts(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, i: usize, p: Palette) {
		let ins = &d.insights[i];
		let Some(node) = ins.node else {
			text(c, r.x, r.y + 6., r.w, 11.5, p.dim, &ins.path, 0.);
			return;
		};
		let mut x = r.right();
		if self.job.is_none() {
			let mut buttons = vec![(Action::JumpToNode(node), Msg::ItemOpenInMap, 118.)];
			if Self::is_vhdx_slack_node(d, node) {
				buttons.push((Action::CopyVhdxCompactCmd(node), Msg::InspVhdxCompactCmd, 118.));
			} else if d.t.is_virtual_guest_node(node) {
				buttons.push((Action::CopyWslInspectCmd(node), Msg::InspWslCopyCmd, 118.));
			} else if self.insight_can_be_archived(d, ins) {
				buttons.push((Action::StageArchiveInsight(i), Msg::ItemMoveDriveBtn, 150.));
			}
			for (action, label, width) in buttons {
				x -= width;
				draw_button(self, c, area(x, r.y + 18., width, 30.), action, i18n::msg(label), false, p);
				x -= 8.;
			}
		}
		let text_w = (x - r.x - 8.).max(40.);
		let path = fit_path_middle(c, &ins.path, 11.5, text_w);
		text(c, r.x, r.y + 14., text_w, 11.5, p.blue, path, 0.);
		let why = match d.t.evidence[node.0 as usize] {
			ClassificationEvidence::None => ins.detection_recipe.as_str(),
			evidence => draw::evidence_text(evidence),
		};
		text(c, r.x, r.y + 36., text_w, 11.5, p.dim, why, 0.);
	}

	fn draw_content_row(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, node: Id, allow: bool, p: Palette) {
		let caps = self.capabilities(d, node);
		c.rect(area(r.x, r.bottom() - 1., r.w, 1.), 0., p.edge, 0.);
		if allow && (caps.can_stage_delete || caps.is_staged) && !caps.is_cleaned {
			let hit = area(r.x, r.y + 1., 28., 28.);
			let mark = area(r.x + 6., r.y + 7., 16., 16.);
			draw_checkbox(self, c, hit, mark, Action::ToggleCheck(node), caps.is_staged, caps.is_partial, p);
		}
		if caps.can_open_in_os && self.job.is_none() {
			let button = area(r.right() - 58., r.y + 3., 48., 24.);
			draw_button(self, c, button, Action::RevealNodeOs(node), "↗", false, p);
		}
		let removable = d.removable(node);
		let gone = caps.is_cleaned || self.is_used_up(d, node);
		let ink = if gone || removable == 0 { p.dim } else { p.ink };
		let amount = if removable == 0 {
			i18n::msg(Msg::TempInUseShort).to_owned()
		} else {
			size(removable)
		};
		let amount_x = r.right() - 234.;
		text(
			c,
			amount_x,
			r.y + 5.,
			98.,
			12.,
			if caps.is_staged { p.mint } else { ink },
			amount,
			1.,
		);
		let name = fit_path_middle(c, d.name(node), 12., (amount_x - r.x - 40.).max(40.));
		text(c, r.x + 32., r.y + 5., (amount_x - r.x - 40.).max(40.), 12., ink, name, 0.);
	}

	/// Height the cleanup part of the card in `増えた所` needs.
	pub(super) fn growth_offer_height(&self, d: &Data, index: usize) -> f32 {
		if self.rust_plan_of(d, &d.insights[index]).is_some() {
			SCOPES as f32 * SCOPE_H + 28.
		} else {
			0.
		}
	}

	/// The levels of the `target/` that grew, right where it was noticed.
	pub(super) fn draw_growth_offer(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, index: usize, p: Palette) {
		let ins = &d.insights[index];
		let Some(plan) = self.rust_plan_of(d, ins) else {
			return;
		};
		text(c, r.x, r.y, r.w, 12., p.dim, disc::spot_label(d, plan.target_node), 0.);
		for scope in 0..SCOPES {
			let row = area(r.x - 6., r.y + 24. + scope as f32 * SCOPE_H, r.w + 6., SCOPE_H);
			self.draw_scope_row(c, row, d, &plan, scope, p);
		}
	}

	/// Chooses what grew, or goes on to the Basket once it is chosen. Returns the width used.
	pub(super) fn draw_growth_step(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, index: usize, gold: bool, p: Palette) -> f32 {
		let ins = &d.insights[index];
		let plan = self.rust_plan_of(d, ins);
		if plan.as_ref().is_some_and(|plan| self.scope_is_pending(d, plan)) {
			return 0.;
		}
		let mut step = |s: &mut Self, r: Bounds, action: Action, label: &str| {
			if gold {
				draw_mint_cta(s, c, r, action, label, p);
			} else {
				draw_button(s, c, r, action, label, false, p);
			}
		};
		if self.basket_bytes_of(d, ins) > 0 {
			step(self, r, Action::ShowBasket, i18n::msg(Msg::ToBasketBtn));
			let undo = area(r.right() + 10., r.y, 130., r.h);
			draw_button(
				self,
				c,
				undo,
				Action::ToggleCheckInsight(index),
				i18n::msg(Msg::GrowthUnpick),
				false,
				p,
			);
			return r.w + 150.;
		}
		let bytes = plan.map_or_else(
			|| self.insight_bytes(ins),
			|plan| self.scope_pick(d, &plan, self.rust_scope(&plan)).bytes(),
		);
		let label = i18n::fmt(Msg::GrowthPickFmt, &[("size", &size(bytes))]);
		step(self, r, Action::ToggleCheckInsight(index), &label);
		r.w + 10.
	}
}

#[cfg(test)]
mod tests {
	use super::{is_below, last_start};
	use std::path::Path;

	#[test]
	fn the_list_ends_with_its_last_line_at_the_bottom() {
		let rows = [30., 50., 50., 50., 20.];
		assert_eq!(last_start(&rows, 1000.), 0);
		assert_eq!(last_start(&rows, 120.), 2);
		assert_eq!(last_start(&rows, 119.), 3);
		assert_eq!(last_start(&rows, 5.), 4);
		assert_eq!(last_start(&[], 5.), 0);
	}

	#[test]
	fn games_count_only_for_the_place_that_was_scanned() {
		assert!(is_below(Path::new("/games/steamapps"), "/games"));
		assert!(is_below(Path::new("/games/steamapps"), "/"));
		assert!(!is_below(Path::new("/games2/steamapps"), "/games"));
		assert!(!is_below(Path::new("/games"), ""));
		if cfg!(windows) {
			assert!(is_below(Path::new("c:/steam\\steamapps"), "C:\\"));
			assert!(!is_below(Path::new("c:/steam/steamapps"), "D:\\"));
		}
	}
}

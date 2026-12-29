//! Making room on a drive that is nearly full: the cheapest things to lose, in one confirmed step.
//!
//! These items skip the seven-day custody. Holding them would keep the drive just as full.

use super::super::i18n::{self, Msg};
use super::draw::{Palette, draw_button, draw_mint_cta, fit_path_middle, text};
use super::overlays::push_backdrop_close_hits;
use super::*;
use unstorage_core::{ReliefPlan, ReliefStep, is_low_on_space, plan_relief};

pub(super) const CARD_H: f32 = 128.;
const LISTED: usize = 10;

#[derive(Default)]
pub(super) struct Relief {
	key: Option<(usize, usize, usize)>,
	plan: Option<ReliefPlan>,
	running: bool,
	/// First place shown in the confirmation.
	first: usize,
}

impl Relief {
	pub(super) fn invalidate(&mut self) {
		self.key = None;
	}
	pub(super) const fn show_from_top(&mut self) {
		self.first = 0;
	}

	pub(super) fn scroll(&mut self, by: isize) {
		let places = self.plan.as_ref().map_or(0, |p| p.nodes.len());
		self.first = self.first.saturating_add_signed(by).min(places.saturating_sub(LISTED));
	}

	/// Whether the cleanup that just ended was this one.
	pub(super) fn finish(&mut self) -> bool {
		std::mem::take(&mut self.running)
	}
}

/// `C:` for a drive, otherwise the name of the scanned folder's drive or root.
pub(super) fn drive_name(d: &Data) -> String {
	let root = &d.t.root_path;
	match root.get(..2) {
		Some(drive) if drive.ends_with(':') => drive.to_ascii_uppercase(),
		_ => root.clone(),
	}
}

impl State {
	/// The open view is a drive's first screen, and that drive is nearly full.
	pub(super) fn needs_room(&self, d: &Data) -> bool {
		let (total, free) = self.effective_volume_info(d);
		self.disc.root() == Id(0)
			&& !self.disc.shows_growth()
			&& !d.t.root_path.to_ascii_lowercase().contains(".vhdx")
			&& is_low_on_space(total, free)
	}

	fn relief_plan(&mut self, d: &Arc<Data>) -> Option<ReliefPlan> {
		let key = (Arc::as_ptr(d) as usize, self.cleaned_nodes.len(), self.last_exec_errors.len());
		if self.relief.key != Some(key) {
			// Whatever could not be removed a moment ago is in use; offering it again would lead nowhere.
			self.files.load();
			let skip = |n| self.is_node_cleaned(n) || self.last_exec_errors.contains_key(&n) || self.files.excluded_path(&d.path(n));
			self.relief.plan = plan_relief(&d.t, &d.insights, skip);
			self.relief.key = Some(key);
		}
		self.relief.plan.clone()
	}

	pub(super) fn draw_relief_card(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Arc<Data>, p: Palette) {
		let plan = self.relief_plan(d);
		c.rect(r, 14., p.panel, 0.);
		c.rect(r, 14., p.rose, 1.4);
		let (x, tw) = (r.x + 20., r.w - 40.);
		let button = area(x, r.bottom() - 52., (tw * 0.62).clamp(210., 280.), 38.);
		let (head, sub) = if let Some(plan) = &plan {
			let (head, sub) = match plan.step {
				ReliefStep::Intermediates => (Msg::ReliefFirstFmt, Msg::ReliefFirstSubFmt),
				ReliefStep::IdleOutput => (Msg::ReliefIdleFmt, Msg::ReliefIdleSubFmt),
			};
			(
				i18n::fmt(head, &[("size", &size(plan.bytes))]),
				i18n::fmt(sub, &[("n", &plan.nodes.len().to_string())]),
			)
		} else {
			(i18n::msg(Msg::ReliefNone).to_owned(), i18n::msg(Msg::ReliefNoneSub).to_owned())
		};
		text(c, x, r.y + 13., tw, 15.5, p.ink, head, 0.);
		let (sub, ink) = if self.refresh.is_some() && plan.is_some() {
			(i18n::msg(Msg::ReliefWait).to_owned(), p.blue)
		} else {
			(sub, p.dim)
		};
		text(c, x, r.y + 40., tw, 12.5, ink, sub, 0.);
		if self.job.is_some() {
			return;
		}
		let Some(plan) = plan else {
			let files = Action::List(Listing::Files);
			if d.insights.iter().any(|ins| !self.insight_is_gone(d, ins)) {
				let review = area(x, button.y, button.w.min(tw - 154.), button.h);
				draw_mint_cta(self, c, review, Action::ShowInsights, i18n::msg(Msg::DiscReviewBtn), p);
				draw_button(
					self,
					c,
					area(review.right() + 10., button.y, 144., button.h),
					files,
					i18n::msg(Msg::ListFiles),
					false,
					p,
				);
			} else {
				draw_mint_cta(self, c, button, files, i18n::msg(Msg::ListFiles), p);
			}
			return;
		};
		if self.refresh.is_some() {
			if self.can_hurry() {
				draw_mint_cta(self, c, button, Action::HurryRefresh, i18n::msg(Msg::RefreshHurry), p);
			}
			return;
		}
		let label = i18n::fmt(Msg::ReliefBtnFmt, &[("size", &size(plan.bytes))]);
		draw_mint_cta(self, c, button, Action::AskRelief, &label, p);
	}

	pub(super) fn draw_confirm_relief(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some((d, plan)) = self.data.clone().and_then(|d| self.relief_plan(&d).map(|plan| (d, plan))) else {
			return;
		};
		// Every place can be looked at before confirming.
		let places = plan.nodes.len();
		let first = self.relief.first.min(places.saturating_sub(LISTED));
		let last = (first + LISTED).min(places);
		let rows = last - first + usize::from(places > LISTED);
		let modal_w = (w - 80.).clamp(560., 760.);
		let modal_h = 156. + rows as f32 * 26.;
		let box_r = area((w - modal_w) * 0.5, ((h - modal_h) * 0.5).max(20.), modal_w, modal_h);
		push_backdrop_close_hits(self, w, h, box_r, Action::CloseOverlay);
		c.rect(box_r, 12., p.panel, 0.);
		c.rect(box_r, 12., p.rose, 1.6);
		let (x, tw) = (box_r.x + 22., modal_w - 44.);
		let title = i18n::fmt(Msg::ReliefConfirmFmt, &[("n", &plan.nodes.len().to_string())]);
		text(c, x, box_r.y + 16., tw, 15., p.ink, title, 0.);
		let size_of = |n: Id| d.removable(n);
		let mut y = box_r.y + 48.;
		for &n in &plan.nodes[first..last] {
			let path = fit_path_middle(c, &d.path(n), 12., tw - 110.);
			text(c, x, y, tw - 110., 12., p.ink, path, 0.);
			text(c, box_r.right() - 122., y, 100., 12., p.ink, size(size_of(n)), 1.);
			y += 26.;
		}
		if places > LISTED {
			let shown = [
				("from", (first + 1).to_string()),
				("to", last.to_string()),
				("n", places.to_string()),
			];
			let label = i18n::fmt(Msg::ReliefScrollFmt, &shown.each_ref().map(|(k, v)| (*k, v.as_str())));
			text(c, x, y, tw, 12., p.dim, label, 0.);
			y += 26.;
		}
		text(c, x, y + 4., tw, 12.5, p.dim, i18n::msg(Msg::ReliefConfirmDesc), 0.);
		let y = box_r.bottom() - 54.;
		draw_button(
			self,
			c,
			area(box_r.right() - 380., y, 118., 38.),
			Action::CloseOverlay,
			i18n::msg(Msg::EditCancel),
			false,
			p,
		);
		let confirm = i18n::fmt(Msg::CustodyConfirmBtnFmt, &[("size", &size(plan.bytes))]);
		draw_button(
			self,
			c,
			area(box_r.right() - 254., y, 234., 38.),
			Action::ConfirmRelief,
			&confirm,
			false,
			p,
		);
	}

	/// Deletes exactly what the confirmation listed. The user's own Basket is left alone.
	pub(super) fn run_relief(&mut self, bus: &EventLoopProxy<Answer>) {
		let Some(d) = self.data.clone() else {
			return;
		};
		match self.relief_basket(&d) {
			Ok(basket) => {
				self.relief.running = true;
				self.execute_cleanup_batch(bus, basket, true, false);
			}
			Err(e) => self.notice = e,
		}
	}

	pub(super) fn relief_basket(&mut self, d: &Arc<Data>) -> Result<CleanupBasket, String> {
		let mut basket = CleanupBasket::new();
		for node in self.relief_plan(d).into_iter().flat_map(|plan| plan.nodes) {
			let candidate = StagedCandidate {
				node,
				action: PlannedAction::MoveToTrash,
				reclaimable_bytes: d.removable(node),
				reason: Self::describe_node_reason(d, node),
				proposed_by_mcp: false,
			};
			basket.stage(&d.t, candidate)?;
		}
		Ok(basket)
	}
}

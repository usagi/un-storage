//! Estimates for the source volume. Guest file removal alone does not shrink the host disk.
use super::super::i18n::{self, Msg};
use super::{PlannedAction, size};
use unstorage_core::plan::ValidatedCleanupPlan;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Estimate {
	immediate: u64,
	holdable: u64,
	guest: u64,
}

impl Estimate {
	pub fn add(&mut self, action: &PlannedAction, bytes: u64, guest: bool) {
		let bucket = match action {
			PlannedAction::CompactVhdxSlack => &mut self.immediate,
			_ if guest => &mut self.guest,
			PlannedAction::MoveToArchive { .. } => &mut self.immediate,
			PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds => &mut self.holdable,
		};
		*bucket = bucket.saturating_add(bytes);
	}

	pub fn executable(plan: &ValidatedCleanupPlan) -> Self {
		let mut value = Self::default();
		for item in plan.items.iter().filter(|i| i.is_executable()) {
			value.add(
				&item.action,
				item.projected_bytes,
				super::parse_wsl_virtual_target(&item.source_path, &plan.root_path).is_some(),
			);
		}
		value
	}

	pub fn gains(self, direct: bool) -> (u64, u64) {
		if direct {
			(self.immediate.saturating_add(self.holdable), 0)
		} else {
			(self.immediate, self.holdable)
		}
	}

	pub fn label(self, direct: bool) -> String {
		let (now, later) = self.gains(direct);
		let mut label = i18n::fmt(Msg::GainTiming, &[("now", &size(now)), ("later", &size(later))]);
		if self.guest > 0 {
			label.push_str(&i18n::fmt(Msg::GuestSeparate, &[("size", &size(self.guest))]));
		}
		label
	}
}

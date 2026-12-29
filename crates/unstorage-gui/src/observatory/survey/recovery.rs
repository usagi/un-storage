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

pub(super) fn parse_goal(text: &str, total: u64) -> Result<Option<u64>, String> {
	let raw = text.trim();
	if raw.is_empty() {
		return Ok(None);
	}
	let mut value = raw.to_ascii_lowercase();
	if value.bytes().all(|b| b.is_ascii_digit()) {
		value.push_str("gib");
	}
	if let Some(pos) = value.find(char::is_whitespace) {
		let unit = value[pos..].trim_start();
		if !unit.chars().all(|c| c.is_ascii_alphabetic()) {
			return Err(i18n::msg(Msg::GoalInvalid).into());
		}
		value = format!("{}{unit}", &value[..pos]);
	}
	super::filters::bytes(&value)
		.filter(|&n| n > 0 && n <= total)
		.map(Some)
		.ok_or_else(|| i18n::msg(Msg::GoalInvalid).into())
}

pub(super) fn resolve_goal(text: &str, total: u64, free: u64) -> Result<Option<u64>, String> {
	let Some(extra) = text.trim().strip_prefix('+') else {
		return parse_goal(text, total);
	};
	let amount = parse_goal(extra, total.saturating_sub(free))?.ok_or_else(|| i18n::msg(Msg::GoalInvalid).to_string())?;
	Ok(Some(free + amount))
}

pub(super) fn goal_line(goal: u64, free: u64, gains: (u64, u64)) -> String {
	let short = |n| if n == 0 { i18n::msg(Msg::GoalMet).to_owned() } else { size(n) };
	if free >= goal {
		return i18n::fmt(Msg::GoalAlreadyMet, &[("goal", &size(goal))]);
	}
	let now = goal.saturating_sub(free);
	let after = now.saturating_sub(gains.0);
	i18n::fmt(
		Msg::GoalLine,
		&[
			("goal", &size(goal)),
			("now", &short(now)),
			("after", &short(after)),
			("later", &short(after.saturating_sub(gains.1))),
		],
	)
}

impl super::State {
	pub(super) fn remaining_rows(&self, d: &super::Data) -> Vec<super::Id> {
		let mut rows: Vec<_> = self
			.last_exec_errors
			.keys()
			.copied()
			.filter(|n| (n.0 as usize) < d.t.len())
			.collect();
		d.order(&mut rows, self.sort, self.desc);
		rows
	}
	pub(super) fn remaining_label(&self, d: &super::Data) -> String {
		let bytes = self
			.rows
			.iter()
			.filter(|&&n| {
				let mut parent = d.t.parent[n.0 as usize];
				while parent.is_some() {
					if self.last_exec_errors.contains_key(&parent) {
						return false;
					}
					parent = d.t.parent[parent.0 as usize];
				}
				true
			})
			.fold(0u64, |total, n| total.saturating_add(d.t.allocated_bytes[n.0 as usize]));
		i18n::fmt(Msg::RemainingItems, &[("n", &self.rows.len().to_string()), ("size", &size(bytes))])
	}
}

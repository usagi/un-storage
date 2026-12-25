//! Two-stage Cleanup Staging Basket separating direct user selections from external MCP proposals,
//! with ancestor-overlap deduplication and honest recovery timing breakdown.

use crate::{ArenaTree, NodeFlags, NodeId};

/// Planned non-destructive action inside the user's Cleanup Staging Basket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedAction {
	MoveToTrash,
	MoveToArchive { destination_root: String },
	CompactVhdxSlack,
}

/// Item staged in the Cleanup Basket (human-approved before any execution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedCandidate {
	pub node: NodeId,
	pub action: PlannedAction,
	pub reclaimable_bytes: u64,
	pub reason: String,
	/// `true` when originated from local MCP (`propose_cleanup_basket`). Preserved as provenance even after user adoption.
	pub proposed_by_mcp: bool,
}

/// Honest volume-aware breakdown of projected storage recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecoveryBreakdown {
	/// Bytes freed immediately on the source volume upon execution (cross-volume archive move or VHDX compaction).
	pub immediate_freed_bytes: u64,
	/// Bytes moved to the same-volume OS Trash / Recycle Bin (freed after Trash is emptied).
	pub trash_pending_empty_bytes: u64,
	/// Subset of `immediate_freed_bytes` coming from VHDX virtual slack compaction.
	pub vhdx_compact_slack_bytes: u64,
	/// Bytes required on the archive destination volume(s).
	pub archive_destination_required_bytes: u64,
	/// Bytes currently sitting in un-adopted external MCP proposals (excluded from execution and recovery totals).
	pub pending_mcp_proposal_bytes: u64,
	/// Number of adopted candidates skipped from byte totals because an ancestor directory is also adopted.
	pub deduplicated_nested_count: usize,
}

impl RecoveryBreakdown {
	/// Total adopted recovery once Trash is also emptied.
	#[must_use]
	pub const fn total_after_trash_empty_bytes(&self) -> u64 {
		self.immediate_freed_bytes.saturating_add(self.trash_pending_empty_bytes)
	}
}

/// Dry-run cleanup basket computing projected storage recovery before touching disk.
///
/// Invariants:
/// - External MCP proposals (`proposed_by_mcp = true`) enter a separate `mcp_proposals` queue first and do **not**
///   inflate projected recovery or execute until explicitly adopted via [`CleanupBasket::adopt_mcp_proposal`].
/// - Nested selections (both parent and child staged) never double-count bytes.
#[derive(Debug, Default, Clone)]
pub struct CleanupBasket {
	adopted: Vec<StagedCandidate>,
	mcp_proposals: Vec<StagedCandidate>,
}

impl CleanupBasket {
	#[must_use]
	pub fn new() -> Self {
		Self::default()
	}

	/// Stages a candidate if it is valid, readable, and outside protected system/VCS subtrees.
	///
	/// - Candidates with `proposed_by_mcp == false` enter the user's `adopted` basket directly.
	/// - Candidates with `proposed_by_mcp == true` enter the separate `mcp_proposals` queue until adopted by the user.
	///
	/// # Errors
	/// Returns an error if `node` is out of bounds, marked `ACCESS_DENIED`, or inside a protected system/VCS tree.
	pub fn stage(&mut self, tree: &ArenaTree, candidate: StagedCandidate) -> Result<(), &'static str> {
		let idx = candidate.node.0 as usize;
		if idx >= tree.len() {
			return Err("Candidate NodeId is out of bounds for this ArenaTree.");
		}
		if tree.is_protected_or_inside_protected(candidate.node) {
			return Err("Refusing to stage protected system or VCS (.git) node.");
		}
		if tree.flags[idx].contains(NodeFlags::ACCESS_DENIED) {
			return Err("Refusing to stage unreadable (access-denied) node.");
		}

		if self.adopted.iter().any(|existing| existing.node == candidate.node) {
			return Ok(());
		}

		if candidate.proposed_by_mcp {
			if !self.mcp_proposals.iter().any(|existing| existing.node == candidate.node) {
				self.mcp_proposals.push(candidate);
			}
		} else {
			self.mcp_proposals.retain(|existing| existing.node != candidate.node);
			self.adopted.push(candidate);
		}
		Ok(())
	}

	/// Explicitly adopts a pending MCP proposal into the user's active basket while retaining `proposed_by_mcp = true` provenance.
	pub fn adopt_mcp_proposal(&mut self, node: NodeId) -> bool {
		let Some(pos) = self.mcp_proposals.iter().position(|item| item.node == node) else {
			return false;
		};
		let item = self.mcp_proposals.remove(pos);
		if !self.adopted.iter().any(|existing| existing.node == item.node) {
			self.adopted.push(item);
		}
		true
	}

	/// Dismisses a pending MCP proposal without adopting it.
	pub fn dismiss_mcp_proposal(&mut self, node: NodeId) -> bool {
		let before = self.mcp_proposals.len();
		self.mcp_proposals.retain(|item| item.node != node);
		self.mcp_proposals.len() != before
	}

	/// Removes an adopted item from the user's basket.
	pub fn unstage(&mut self, node: NodeId) -> bool {
		let before = self.adopted.len();
		self.adopted.retain(|item| item.node != node);
		self.adopted.len() != before
	}

	/// User-adopted items scheduled for confirmation & execution.
	#[must_use]
	pub fn items(&self) -> &[StagedCandidate] {
		&self.adopted
	}

	/// Un-adopted external MCP proposals awaiting human review.
	#[must_use]
	pub fn mcp_proposals(&self) -> &[StagedCandidate] {
		&self.mcp_proposals
	}

	/// Raw sum of user-adopted items (use [`CleanupBasket::effective_reclaim_bytes`] or [`CleanupBasket::recovery_breakdown`]
	/// when an [`ArenaTree`] reference is available to deduplicate nested parent/child selections).
	#[must_use]
	pub fn total_projected_reclaim_bytes(&self) -> u64 {
		self.adopted.iter().map(|i| i.reclaimable_bytes).sum()
	}

	/// Deduplicated recovery total across user-adopted items (never double-counts a child whose ancestor is also adopted).
	#[must_use]
	pub fn effective_reclaim_bytes(&self, tree: &ArenaTree) -> u64 {
		self.recovery_breakdown(tree).total_after_trash_empty_bytes()
	}

	/// Computes an honest, deduplicated recovery breakdown separating immediate vs Trash-emptying freed bytes
	/// and un-adopted external MCP proposals.
	#[must_use]
	pub fn recovery_breakdown(&self, tree: &ArenaTree) -> RecoveryBreakdown {
		let mut out = RecoveryBreakdown::default();

		for item in &self.adopted {
			let covered_by_ancestor = self
				.adopted
				.iter()
				.any(|other| other.node != item.node && tree.is_ancestor(other.node, item.node, false));
			if covered_by_ancestor {
				out.deduplicated_nested_count += 1;
				continue;
			}

			match &item.action {
				PlannedAction::MoveToTrash => {
					out.trash_pending_empty_bytes = out.trash_pending_empty_bytes.saturating_add(item.reclaimable_bytes);
				}
				PlannedAction::MoveToArchive { .. } => {
					out.immediate_freed_bytes = out.immediate_freed_bytes.saturating_add(item.reclaimable_bytes);
					out.archive_destination_required_bytes = out.archive_destination_required_bytes.saturating_add(item.reclaimable_bytes);
				}
				PlannedAction::CompactVhdxSlack => {
					out.immediate_freed_bytes = out.immediate_freed_bytes.saturating_add(item.reclaimable_bytes);
					out.vhdx_compact_slack_bytes = out.vhdx_compact_slack_bytes.saturating_add(item.reclaimable_bytes);
				}
			}
		}

		for prop in &self.mcp_proposals {
			let covered = self.adopted.iter().any(|a| tree.is_ancestor(a.node, prop.node, true))
				|| self
					.mcp_proposals
					.iter()
					.any(|other| other.node != prop.node && tree.is_ancestor(other.node, prop.node, false));
			if !covered {
				out.pending_mcp_proposal_bytes = out.pending_mcp_proposal_bytes.saturating_add(prop.reclaimable_bytes);
			}
		}

		out
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::NodeFlags;

	#[test]
	fn deduplicates_nested_parent_and_child_in_recovery_breakdown() {
		let mut tree = ArenaTree::with_capacity(4);
		let root = tree.add_node(NodeId::NONE, "proj", 0, 0, 0, NodeFlags::IS_DIR);
		let target = tree.add_node(root, "target", 0, 0, 0, NodeFlags::IS_DIR);
		let debug = tree.add_node(target, "debug", 0, 0, 0, NodeFlags::IS_DIR);
		let _bin = tree.add_node(debug, "app.exe", 100_000, 102_400, 0, NodeFlags::default());
		tree.rollup_subtree_sizes();

		let mut basket = CleanupBasket::new();
		basket
			.stage(
				&tree,
				StagedCandidate {
					node: target,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: tree.allocated_bytes[target.0 as usize],
					reason: "whole target".to_owned(),
					proposed_by_mcp: false,
				},
			)
			.unwrap();
		basket
			.stage(
				&tree,
				StagedCandidate {
					node: debug,
					action: PlannedAction::MoveToTrash,
					reclaimable_bytes: tree.allocated_bytes[debug.0 as usize],
					reason: "nested debug".to_owned(),
					proposed_by_mcp: false,
				},
			)
			.unwrap();

		let breakdown = basket.recovery_breakdown(&tree);
		assert_eq!(breakdown.deduplicated_nested_count, 1);
		assert_eq!(breakdown.immediate_freed_bytes, 0);
		assert_eq!(breakdown.trash_pending_empty_bytes, 102_400);
		assert_eq!(basket.effective_reclaim_bytes(&tree), 102_400);
	}
}

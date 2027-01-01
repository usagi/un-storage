//! Two-stage Cleanup Staging Basket separating direct user selections from external MCP proposals,
//! with ancestor-overlap deduplication and honest recovery timing breakdown.

use crate::cargo_output::analyze_cargo_output;
use crate::discovery::may_hold_user_files;
use crate::place::is_fixed_place;
use crate::temp::{TEMP_IDLE_SECS, idle_temp_parts, removable_bytes, temp_inside};
use crate::{ArenaTree, ClassificationEvidence, NodeFlags, NodeId, ReclaimCategory};
use std::collections::HashSet;

const TEMP_IN_USE: &str = "Refusing: these temporary files were used within the last 7 days.";

/// Planned non-destructive action inside the user's Cleanup Staging Basket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedAction {
	MoveToTrash,
	MoveToArchive {
		destination_root: String,
	},
	CompactVhdxSlack,
	/// Removes the versions in a Cargo `build` folder that no recent build uses. Which ones is decided when it runs.
	RemoveOldBuilds,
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

/// Checks folder coverage in time proportional to the nesting depth.
#[must_use]
pub fn has_selected_parent<S: std::hash::BuildHasher>(tree: &ArenaTree, selected: &HashSet<NodeId, S>, node: NodeId) -> bool {
	let mut at = tree.parent.get(node.0 as usize).copied().unwrap_or(NodeId::NONE);
	while at.is_some() {
		if selected.contains(&at) {
			return true;
		}
		at = tree.parent[at.0 as usize];
	}
	false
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
	/// - Candidates with `proposed_by_mcp == true` enter the separate `mcp_proposals` queue until adopted by the user,
	///   and only when [`check_external_proposal`] finds proof that they can be rebuilt.
	///
	/// # Errors
	/// Returns an error if `node` is out of bounds, marked `ACCESS_DENIED`, or inside a protected system/VCS tree,
	/// or if an external proposal is not proven to be rebuildable.
	pub fn stage(&mut self, tree: &ArenaTree, mut candidate: StagedCandidate) -> Result<(), &'static str> {
		Self::validate(tree, &mut candidate)?;
		if self.adopted.iter().any(|existing| existing.node == candidate.node) {
			return Ok(());
		}

		if candidate.proposed_by_mcp {
			check_external_proposal(tree, candidate.node, &candidate.action)?;
			if !self.mcp_proposals.iter().any(|existing| existing.node == candidate.node) {
				self.mcp_proposals.push(candidate);
			}
		} else {
			self.mcp_proposals.retain(|existing| existing.node != candidate.node);
			self.adopted.push(candidate);
		}
		Ok(())
	}

	fn validate(tree: &ArenaTree, candidate: &mut StagedCandidate) -> Result<(), &'static str> {
		let idx = candidate.node.0 as usize;
		if idx >= tree.len() {
			return Err("Candidate NodeId is out of bounds for this ArenaTree.");
		}
		if crate::protection::Protection::load().blocks(
			std::path::Path::new(&tree.node_path(candidate.node)),
			matches!(candidate.action, PlannedAction::MoveToArchive { .. }),
		) {
			return Err("Blocked by user protection settings.");
		}
		if tree.is_protected_or_inside_protected(candidate.node) {
			return Err("Refusing to stage protected system or VCS (.git) node.");
		}
		if tree.flags[idx].contains(NodeFlags::ACCESS_DENIED) {
			return Err("Refusing to stage unreadable (access-denied) node.");
		}

		if matches!(candidate.action, PlannedAction::MoveToTrash | PlannedAction::MoveToArchive { .. }) {
			check_whole(tree, candidate.node)?;
		}
		if matches!(candidate.action, PlannedAction::MoveToTrash | PlannedAction::MoveToArchive { .. })
			&& let Some(parts) = idle_temp_parts(tree, candidate.node)
		{
			// Moving to another drive takes the whole item, so all of it has to be idle.
			let moves_whole = candidate.action != PlannedAction::MoveToTrash;
			if parts.is_empty() || moves_whole && parts != [candidate.node] {
				return Err(TEMP_IN_USE);
			}
			let idle = removable_bytes(tree, candidate.node);
			candidate.reclaimable_bytes = candidate.reclaimable_bytes.min(idle);
		}

		Ok(())
	}

	/// Adds directly selected items in one pass. Reports the count added and the first rejection.
	/// External proposals must still go through the separate proposal queue.
	#[must_use]
	pub fn stage_selection(
		&mut self,
		tree: &ArenaTree,
		candidates: impl IntoIterator<Item = StagedCandidate>,
	) -> (usize, Option<&'static str>) {
		let before = self.adopted.len();
		let mut known: HashSet<_> = self.adopted.iter().map(|item| item.node).collect();
		let mut rejection = None;
		for mut item in candidates {
			if item.proposed_by_mcp {
				rejection.get_or_insert("External proposals require separate review.");
			} else if let Err(e) = Self::validate(tree, &mut item) {
				rejection.get_or_insert(e);
			} else if known.insert(item.node) {
				self.adopted.push(item);
			}
		}
		self.mcp_proposals.retain(|item| !known.contains(&item.node));
		(self.adopted.len() - before, rejection)
	}

	/// Removes exact matches only, preserving the plans of surrounding folders.
	pub fn unstage_selection<S: std::hash::BuildHasher>(&mut self, nodes: &HashSet<NodeId, S>) -> usize {
		let before = self.adopted.len();
		self.adopted.retain(|i| !nodes.contains(&i.node));
		before - self.adopted.len()
	}

	/// Iterates only the outermost adopted items in insertion order.
	pub fn outermost<'a>(&'a self, tree: &'a ArenaTree) -> impl Iterator<Item = &'a StagedCandidate> {
		let nodes: HashSet<_> = self.adopted.iter().map(|i| i.node).collect();
		self.adopted.iter().filter(move |i| !has_selected_parent(tree, &nodes, i.node))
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

	/// Words the reasons of the user's own items anew, for example after another language was chosen. `None` keeps one.
	pub fn reword(&mut self, reason: impl Fn(&StagedCandidate) -> Option<String>) {
		for item in &mut self.adopted {
			if let Some(new) = reason(item) {
				item.reason = new;
			}
		}
	}

	/// Retarget all confirmed moves together. Unaccepted proposals keep their original parameters.
	pub fn set_archive_destination(&mut self, destination: &str) {
		for item in &mut self.adopted {
			if let PlannedAction::MoveToArchive { destination_root } = &mut item.action {
				destination.clone_into(destination_root);
			}
		}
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
		let mut out = RecoveryBreakdown {
			deduplicated_nested_count: self.adopted.len(),
			..RecoveryBreakdown::default()
		};
		for item in self.outermost(tree) {
			out.deduplicated_nested_count -= 1;
			match &item.action {
				PlannedAction::MoveToTrash | PlannedAction::RemoveOldBuilds => {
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

/// Whether `node` may go as a whole, judged by where it really lies rather than by where the scan began.
///
/// # Errors
/// Returns why it has to stay.
pub fn check_whole(tree: &ArenaTree, node: NodeId) -> Result<(), &'static str> {
	if tree.flags.get(node.0 as usize).is_some_and(|f| f.covers_managed_data()) {
		return Err("Refusing: selection includes protected application or personal data.");
	}
	if tree.is_virtual_guest_node(node) {
		return Ok(());
	}
	let path = tree.node_path(node);
	if is_fixed_place(&path) {
		return Err("Refusing: this folder holds the system's or a user's own things as a whole.");
	}
	if let Some(temp) = temp_inside(&path).and_then(|t| tree.resolve_subpath(&t))
		&& tree.mtime_unix_secs[temp.0 as usize] >= tree.scanned_at_unix_secs - TEMP_IDLE_SECS
	{
		return Err(TEMP_IN_USE);
	}
	Ok(())
}

/// Accepts an external proposal only when the scan proves that the item can be made again.
///
/// The proposer's reason is never taken as proof. Files a user could have placed, and anything not recognized,
/// are refused, so that a mistaken client cannot put source code or documents in front of the user as cleanup.
///
/// # Errors
/// Returns why the item cannot be proposed.
pub fn check_external_proposal(tree: &ArenaTree, node: NodeId, action: &PlannedAction) -> Result<(), &'static str> {
	let idx = node.0 as usize;
	if idx >= tree.len() {
		return Err("Candidate NodeId is out of bounds for this ArenaTree.");
	}
	if crate::protection::Protection::load().blocks(std::path::Path::new(&tree.node_path(node)), false) {
		return Err("Blocked by user protection settings.");
	}
	match action {
		PlannedAction::CompactVhdxSlack => {
			return if tree.category[idx] == ReclaimCategory::VirtualDiskSlack {
				Ok(())
			} else {
				Err("Refusing: only a virtual disk image can be compacted.")
			};
		}
		PlannedAction::RemoveOldBuilds => {
			return Err("Old build versions are chosen in the app; propose the caches themselves.");
		}
		PlannedAction::MoveToArchive { .. } => {
			return Err("Refusing: moving user files is the user's own decision and cannot be proposed.");
		}
		PlannedAction::MoveToTrash => {}
	}
	if idle_temp_parts(tree, node).is_some_and(|parts| parts.is_empty()) {
		return Err(TEMP_IN_USE);
	}
	if tree.is_virtual_guest_node(node) {
		return Err("Refusing: files inside a virtual disk cannot be proposed.");
	}
	if tree.is_protected_or_inside_protected(node) {
		return Err("Refusing to stage protected system or VCS (.git) node.");
	}
	if tree.flags[idx].covers_managed_data()
		|| tree.flags[idx].contains(NodeFlags::ACCESS_DENIED)
		|| tree.flags[idx].contains(NodeFlags::IS_MANAGED_APP_BOUNDARY)
	{
		return Err("Refusing: unreadable, or managed by an installed application.");
	}

	let mut root = node;
	while tree.category[root.0 as usize] != ReclaimCategory::RegenerableCache {
		root = tree.parent[root.0 as usize];
		if !root.is_some() {
			return Err("Refusing: not proven to be rebuildable. Use `find_regenerable_caches` and propose its `proposable_paths`.");
		}
	}
	if is_cargo_output(tree, root) {
		let removable = analyze_cargo_output(tree, root).removable_nodes(root);
		return if removable.iter().any(|&owned| tree.is_ancestor(owned, node, true)) {
			Ok(())
		} else {
			Err("Refusing: this build directory also holds files that Cargo did not create. Propose its `proposable_paths` instead.")
		};
	}
	if root != node {
		return Err("Refusing: part of a cache cannot be proposed, because the rest would stop working.");
	}
	if may_hold_user_files(tree, node) {
		return Err("Refusing: this directory may hold files that a user placed there.");
	}
	Ok(())
}

/// Paths of the cache at `root` that [`check_external_proposal`] accepts; empty when nothing in it is proven.
#[must_use]
pub fn proposable_nodes(tree: &ArenaTree, root: NodeId) -> Vec<NodeId> {
	let nodes = if is_cargo_output(tree, root) {
		analyze_cargo_output(tree, root).removable_nodes(root)
	} else {
		vec![root]
	};
	nodes
		.into_iter()
		.filter(|&node| check_external_proposal(tree, node, &PlannedAction::MoveToTrash).is_ok())
		.collect()
}

fn is_cargo_output(tree: &ArenaTree, node: NodeId) -> bool {
	matches!(
		tree.evidence[node.0 as usize],
		ClassificationEvidence::RustCargoTarget | ClassificationEvidence::CachedirTagBuildOutput
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::NodeFlags;

	fn stage_external(tree: &ArenaTree, node: NodeId, action: PlannedAction) -> Result<(), &'static str> {
		CleanupBasket::new().stage(
			tree,
			StagedCandidate {
				node,
				action,
				reclaimable_bytes: 1,
				reason: "trust me, this is only a cache".to_owned(),
				proposed_by_mcp: true,
			},
		)
	}

	#[test]
	fn game_parent_is_not_a_cleanup_target() {
		let mut t = ArenaTree::with_capacity(10);
		t.root_path = "D:/workspace".into();
		let root = t.add_node(NodeId::NONE, "workspace", 0, 0, 1, NodeFlags::IS_DIR);
		let parent = t.add_node(root, "node_modules", 0, 0, 1, NodeFlags::IS_DIR);
		let game = t.add_node(parent, "game", 0, 0, 1, NodeFlags::IS_DIR);
		let data = t.add_node(game, "Game_Data", 0, 0, 1, NodeFlags::IS_DIR);
		let assets = t.add_node(data, "StreamingAssets", 0, 0, 1, NodeFlags::IS_DIR);
		let other = t.add_node(parent, "other.txt", 128, 128, 1, NodeFlags::default());
		t.add_node(assets, "pack", 1 << 30, 1 << 30, 1, NodeFlags::default());
		t.rollup_subtree_sizes();
		t.refine_semantic_categories(10, crate::ColdDataPolicy::default());
		for node in [parent, game, data, assets] {
			assert!(check_whole(&t, node).is_err(), "{node:?}");
			assert!(check_external_proposal(&t, node, &PlannedAction::MoveToTrash).is_err());
		}
		assert!(check_whole(&t, other).is_ok());
		assert!(
			!crate::discover_insights(&t, crate::DiscoveryOptions::default())
				.iter()
				.any(|i| i.node == Some(parent))
		);
	}

	#[test]
	fn external_proposals_need_proof_that_the_item_can_be_rebuilt() {
		let dir = NodeFlags::IS_DIR;
		let mut tree = ArenaTree::with_capacity(32);
		let mut add = |parent, name, flags| {
			let bytes = if flags == NodeFlags::default() { 4096 } else { 0 };
			tree.add_node(parent, name, bytes, bytes, 1, flags)
		};
		let projects = add(NodeId::NONE, "C:/workspace", dir);
		let app = add(projects, "app", dir);
		let manifest = add(app, "Cargo.toml", NodeFlags::default());
		let src = add(app, "src", dir);
		add(src, "main.rs", NodeFlags::default());
		let private = add(app, ".local", dir);
		add(private, "notes.md", NodeFlags::default());
		let target = add(app, "target", dir);
		let debug = add(target, "debug", dir);
		for (part, name) in [
			(".fingerprint", "invoked.timestamp"),
			("deps", "libx-1234567890abcdef.rlib"),
			("incremental", "dep-graph.bin"),
		] {
			let part = add(debug, part, dir);
			add(part, name, NodeFlags::default());
		}
		add(debug, ".cargo-lock", NodeFlags::default());
		let shots = add(target, "screenshots", dir);
		add(shots, "keep.png", NodeFlags::default());
		let web = add(projects, "web", dir);
		add(web, "package.json", NodeFlags::default());
		let modules = add(web, "node_modules", dir);
		let package = add(modules, "left-pad", dir);
		add(package, "index.js", NodeFlags::default());
		tree.rollup_subtree_sizes();
		tree.refine_semantic_categories(1, crate::ColdDataPolicy::default());

		for refused in [projects, app, manifest, src, private, target, shots, web, package] {
			assert!(
				stage_external(&tree, refused, PlannedAction::MoveToTrash).is_err(),
				"{}",
				tree.node_path(refused)
			);
		}
		for accepted in [debug, modules] {
			assert_eq!(stage_external(&tree, accepted, PlannedAction::MoveToTrash), Ok(()));
		}
		assert_eq!(proposable_nodes(&tree, target), [debug]);
		assert_eq!(proposable_nodes(&tree, modules), [modules]);
		assert!(stage_external(&tree, src, PlannedAction::CompactVhdxSlack).is_err());
		let archive = PlannedAction::MoveToArchive {
			destination_root: "D:/elsewhere".to_owned(),
		};
		assert!(stage_external(&tree, modules, archive).is_err());
	}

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

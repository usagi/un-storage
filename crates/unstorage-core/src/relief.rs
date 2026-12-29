//! What to delete first when a drive is nearly full: whatever costs least to lose.

use std::collections::HashSet;

use crate::discovery::{DiscoveryInsight, InsightKind, TrustTier, analyze_rust_target_trim};
use crate::{ArenaTree, ClassificationEvidence, NodeId, removable_bytes};

const IDLE_DAYS: u32 = 7;
const LOW_SPACE_CEILING: u64 = 30 << 30;
/// Below this a step would not change anything the user can feel.
const MIN_STEP_BYTES: u64 = 256 << 20;

/// Whether `free` is little enough to make room before anything else.
#[must_use]
pub const fn is_low_on_space(total: u64, free: u64) -> bool {
	let tenth = total / 10;
	total > 0 && free < if tenth < LOW_SPACE_CEILING { tenth } else { LOW_SPACE_CEILING }
}

/// How much work losing the items causes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReliefStep {
	/// Compiler intermediates and app caches: the next build or start is slower once.
	Intermediates,
	/// Build output untouched for a week and downloads kept as a cache: rebuilt or fetched again when needed.
	IdleOutput,
}

/// One step of making room: disjoint nodes, largest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReliefPlan {
	pub step: ReliefStep,
	pub nodes: Vec<NodeId>,
	pub bytes: u64,
}

/// The cheapest step that still frees a noticeable amount. `skip` leaves out nodes already handled or in use.
#[must_use]
pub fn plan_relief(tree: &ArenaTree, insights: &[DiscoveryInsight], skip: impl Fn(NodeId) -> bool) -> Option<ReliefPlan> {
	relief_options(tree, insights, skip).find(|plan| plan.bytes >= MIN_STEP_BYTES)
}

/// Disjoint candidates within each cost tier, including small steps for a user-specified goal.
/// A dormant profile may contain an intermediate from the first tier. Never sum across tiers without checking ancestry.
pub fn relief_options(tree: &ArenaTree, insights: &[DiscoveryInsight], skip: impl Fn(NodeId) -> bool) -> impl Iterator<Item = ReliefPlan> {
	let (mut intermediates, mut idle) = (Vec::new(), Vec::new());
	let now = tree.scanned_at_unix_secs;
	for insight in insights {
		let Some(node) = insight
			.node
			.filter(|&n| insight.tier == TrustTier::DirectBasketSafe && !tree.is_virtual_guest_node(n))
		else {
			continue;
		};
		if insight.kind == InsightKind::RustTargetSurgical {
			let plan = analyze_rust_target_trim(tree, node, now, IDLE_DAYS);
			intermediates.extend(plan.incremental_nodes);
			idle.extend(plan.dormant_profile_nodes);
			continue;
		}
		if insight.kind != InsightKind::RegenerableBuildOrAppCache {
			continue;
		}
		let age = now.saturating_sub(tree.mtime_unix_secs[node.0 as usize]);
		match tree.evidence[node.0 as usize] {
			ClassificationEvidence::PythonToolCache => intermediates.push(node),
			ClassificationEvidence::GpuOrAppDerivedCache if in_app_data(tree, node) => intermediates.push(node),
			ClassificationEvidence::UnrealEngineCache if age > i64::from(IDLE_DAYS) * 86_400 => idle.push(node),
			ClassificationEvidence::VrchatDownloadCache if age > i64::from(IDLE_DAYS) * 86_400 && in_app_data(tree, node) => {
				idle.push(node);
			}
			// The rest is known by its name alone. That is enough to hold it for a week, not to delete it for good.
			_ => {}
		}
	}
	[(ReliefStep::Intermediates, intermediates), (ReliefStep::IdleOutput, idle)]
		.into_iter()
		.map(move |(step, nodes)| {
			let nodes = largest_first(tree, nodes, &skip);
			let bytes = nodes.iter().fold(0_u64, |sum, n| sum.saturating_add(removable_bytes(tree, *n)));
			ReliefPlan { step, nodes, bytes }
		})
}

/// Whether an entry lies where apps keep their own data. A cache name alone could be the user's own folder.
fn in_app_data(tree: &ArenaTree, node: NodeId) -> bool {
	let mut at = tree.parent[node.0 as usize];
	while at.is_some() {
		if matches!(tree.node_name(at), "AppData" | "ProgramData" | ".cache" | ".config") {
			return true;
		}
		at = tree.parent[at.0 as usize];
	}
	// The scan may have started inside such a folder.
	tree.root_path
		.split(['/', '\\'])
		.any(|part| matches!(part, "AppData" | "ProgramData" | ".cache" | ".config"))
}

fn largest_first(tree: &ArenaTree, nodes: Vec<NodeId>, skip: &impl Fn(NodeId) -> bool) -> Vec<NodeId> {
	let all: HashSet<NodeId> = nodes.into_iter().filter(|&n| removable_bytes(tree, n) > 0 && !skip(n)).collect();
	let covered = |node: NodeId| {
		let mut at = tree.parent[node.0 as usize];
		while at.is_some() {
			if all.contains(&at) {
				return true;
			}
			at = tree.parent[at.0 as usize];
		}
		false
	};
	let mut kept: Vec<NodeId> = all.iter().copied().filter(|&n| !covered(n)).collect();
	kept.sort_unstable_by_key(|n| (std::cmp::Reverse(removable_bytes(tree, *n)), n.0));
	kept
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{ColdDataPolicy, DiscoveryOptions, NodeFlags, discover_insights};

	const NOW: i64 = 1_800_000_000;
	const GIB: u64 = 1 << 30;

	fn project(t: &mut ArenaTree, root: NodeId, name: &str, built: i64) -> [NodeId; 4] {
		let dir = t.add_node(root, name, 0, 0, NOW, NodeFlags::IS_DIR);
		t.add_node(dir, "Cargo.toml", 100, 4096, NOW, NodeFlags::default());
		let target = t.add_node(dir, "target", 0, 0, built, NodeFlags::IS_DIR);
		t.add_node(target, "notes.py", 5000, 8192, NOW, NodeFlags::default());
		let debug = t.add_node(target, "debug", 0, 0, built, NodeFlags::IS_DIR);
		t.add_node(debug, ".cargo-lock", 0, 0, built, NodeFlags::default());
		let deps = t.add_node(debug, "deps", 0, 0, built, NodeFlags::IS_DIR);
		t.add_node(deps, "a-0123456789abcdef.rlib", 9 * GIB, 9 * GIB, built, NodeFlags::default());
		let inc = t.add_node(debug, "incremental", 0, 0, built, NodeFlags::IS_DIR);
		t.add_node(inc, "dep-graph.bin", 2 * GIB, 2 * GIB, built, NodeFlags::default());
		[target, debug, inc, deps]
	}

	#[test]
	fn cheapest_losses_come_first_and_hand_made_files_stay() {
		let mut t = ArenaTree::with_capacity(64);
		t.root_path = "C:/".into();
		t.scanned_at_unix_secs = NOW;
		let root = t.add_node(NodeId::NONE, "C:/", 0, 0, NOW, NodeFlags::IS_DIR);
		let [_, _, busy_inc, _] = project(&mut t, root, "busy", NOW - 3600);
		let [idle_target, idle_debug, idle_inc, idle_deps] = project(&mut t, root, "idle", NOW - 30 * 86_400);
		t.rollup_subtree_sizes();
		t.refine_semantic_categories(NOW, ColdDataPolicy::default());
		let insights = discover_insights(&t, DiscoveryOptions::default());

		let first = plan_relief(&t, &insights, |_| false).unwrap();
		assert_eq!(first.step, ReliefStep::Intermediates);
		assert_eq!(first.bytes, 4 * GIB);
		assert_eq!(first.nodes, [busy_inc, idle_inc]);

		// Once those are gone, only the project nobody built for a week is offered, without the script inside `target`.
		let done = |n| n == busy_inc || n == idle_inc;
		let second = plan_relief(&t, &insights, done).unwrap();
		assert_eq!(second.step, ReliefStep::IdleOutput);
		assert_eq!(second.nodes, [idle_deps]);
		assert!(!second.nodes.contains(&idle_target) && !second.nodes.contains(&idle_debug));

		assert_eq!(plan_relief(&t, &insights, |n| done(n) || n == idle_deps), None);
	}

	#[test]
	fn a_cache_name_alone_is_not_enough_to_delete_for_good() {
		let mut t = ArenaTree::with_capacity(16);
		t.root_path = "C:/".into();
		t.scanned_at_unix_secs = NOW;
		let root = t.add_node(NodeId::NONE, "C:/", 0, 0, NOW, NodeFlags::IS_DIR);
		let own = |t: &mut ArenaTree, parent, name: &str| {
			let dir = t.add_node(parent, name, 0, 0, NOW - 90 * 86_400, NodeFlags::IS_DIR);
			t.add_node(dir, "a.bin", GIB, GIB, NOW - 90 * 86_400, NodeFlags::default());
			dir
		};
		let work = t.add_node(root, "work", 0, 0, NOW, NodeFlags::IS_DIR);
		own(&mut t, work, "GPUCache");
		own(&mut t, work, "CrashDumps");
		let app_data = t.add_node(root, "AppData", 0, 0, NOW, NodeFlags::IS_DIR);
		let real = own(&mut t, app_data, "Code Cache");
		t.rollup_subtree_sizes();
		t.refine_semantic_categories(NOW, ColdDataPolicy::default());
		let insights = discover_insights(&t, DiscoveryOptions::default());
		assert_eq!(plan_relief(&t, &insights, |_| false).unwrap().nodes, [real]);
		assert_eq!(plan_relief(&t, &insights, |n| n == real), None);
	}

	#[test]
	fn low_space_depends_on_the_size_of_the_drive() {
		assert!(is_low_on_space(1862 * GIB, 10 * GIB));
		assert!(!is_low_on_space(1862 * GIB, 75 * GIB));
		assert!(is_low_on_space(256 * GIB, 20 * GIB));
		assert!(!is_low_on_space(256 * GIB, 28 * GIB));
		assert!(!is_low_on_space(0, 0));
	}
}

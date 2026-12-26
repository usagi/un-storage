//! Instant two-point snapshot time-diff engine (`Snapshot Time-Diff`).
//!
//! Answers "C: drive lost 45 GiB since last week — what grew?" in milliseconds by walking
//! `older` and `newer` [`ArenaTree`] hierarchies in lockstep by segment name.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::{ArenaTree, NodeFlags, NodeId, ReclaimCategory};

/// Classification of how a path changed between two snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
	Grew,
	Shrank,
	Added,
	Removed,
}

/// Configuration for [`diff_trees`].
#[derive(Debug, Clone, Copy)]
pub struct DiffOptions {
	/// Minimum absolute byte change (`|new - old|`) required to include an entry.
	pub min_abs_delta_bytes: u64,
	/// Maximum directory depth to traverse (`None` = unlimited).
	pub max_depth: Option<u32>,
	/// Maximum number of ranked entries to retain in `top_growth` and `top_shrink`.
	pub limit: usize,
	/// When `true` (default), prefers reporting the deepest directory/file responsible for growth
	/// rather than repeating every ancestor `[C:\, C:\workspace, C:\workspace\projects, ...]` with identical delta.
	pub collapse_trivial_ancestors: bool,
}

impl Default for DiffOptions {
	fn default() -> Self {
		Self {
			min_abs_delta_bytes: 1024 * 1024, // 1 MiB
			max_depth: None,
			limit: 50,
			collapse_trivial_ancestors: true,
		}
	}
}

/// A single ranked change between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffEntry {
	pub path: String,
	pub kind: DiffKind,
	pub is_dir: bool,
	pub category: ReclaimCategory,
	pub old_allocated_bytes: u64,
	pub new_allocated_bytes: u64,
	pub delta_allocated_bytes: i64,
	pub delta_descendant_count: i64,
	pub newer_node: Option<NodeId>,
}

/// Summary and ranked growth/shrink hotspots between two storage snapshots.
#[derive(Debug, Clone)]
pub struct SnapshotDiff {
	pub older_timestamp_secs: i64,
	pub newer_timestamp_secs: i64,
	pub older_total_allocated_bytes: u64,
	pub newer_total_allocated_bytes: u64,
	pub net_delta_allocated_bytes: i64,
	pub top_growth: Vec<DiffEntry>,
	pub top_shrink: Vec<DiffEntry>,
}

/// Compares `older` and `newer` [`ArenaTree`] snapshots from their roots by segment name.
#[must_use]
pub fn diff_trees(older: &ArenaTree, newer: &ArenaTree, options: DiffOptions) -> SnapshotDiff {
	// Sizes counted in different ways would show changes where nothing changed.
	let level = |tree: &ArenaTree| {
		(tree.measured_sizes && older.measured_sizes != newer.measured_sizes).then(|| {
			let mut tree = tree.clone();
			tree.allocated_bytes = tree.estimated_allocated_bytes();
			tree
		})
	};
	let (older_level, newer_level) = (level(older), level(newer));
	let (older, newer) = (older_level.as_ref().unwrap_or(older), newer_level.as_ref().unwrap_or(newer));
	let old_root = older.root_id();
	let new_root = newer.root_id();
	let old_total = old_root.map_or(0, |id| older.allocated_bytes[id.0 as usize]);
	let new_total = new_root.map_or(0, |id| newer.allocated_bytes[id.0 as usize]);

	let mut growth = Vec::new();
	let mut shrink = Vec::new();

	match (old_root, new_root) {
		(Some(o), Some(n)) => {
			let base_path = if newer.root_path.is_empty() {
				newer.node_name(n).to_owned()
			} else {
				newer.root_path.trim_end_matches(['/', '\\']).to_owned()
			};
			let sep = if base_path.contains('\\') { '\\' } else { '/' };
			walk_matched(older, o, newer, n, &base_path, sep, 0, options, &mut growth, &mut shrink);
		}
		(None, Some(n)) => {
			if new_total >= options.min_abs_delta_bytes {
				growth.push(make_added_entry(newer, n, newer.node_path(n)));
			}
		}
		(Some(o), None) => {
			if old_total >= options.min_abs_delta_bytes {
				shrink.push(make_removed_entry(older, o, older.node_path(o)));
			}
		}
		(None, None) => {}
	}

	growth.sort_by(|a, b| {
		b.delta_allocated_bytes
			.cmp(&a.delta_allocated_bytes)
			.then_with(|| a.path.cmp(&b.path))
	});
	growth.truncate(options.limit);

	shrink.sort_by(|a, b| {
		a.delta_allocated_bytes
			.cmp(&b.delta_allocated_bytes)
			.then_with(|| a.path.cmp(&b.path))
	});
	shrink.truncate(options.limit);

	SnapshotDiff {
		older_timestamp_secs: older.scanned_at_unix_secs,
		newer_timestamp_secs: newer.scanned_at_unix_secs,
		older_total_allocated_bytes: old_total,
		newer_total_allocated_bytes: new_total,
		net_delta_allocated_bytes: signed_delta(old_total, new_total),
		top_growth: growth,
		top_shrink: shrink,
	}
}

#[allow(clippy::too_many_arguments)]
fn walk_matched(
	older: &ArenaTree,
	o_id: NodeId,
	newer: &ArenaTree,
	n_id: NodeId,
	current_path: &str,
	sep: char,
	depth: u32,
	options: DiffOptions,
	growth: &mut Vec<DiffEntry>,
	shrink: &mut Vec<DiffEntry>,
) {
	let o_idx = o_id.0 as usize;
	let n_idx = n_id.0 as usize;
	let o_alloc = older.allocated_bytes[o_idx];
	let n_alloc = newer.allocated_bytes[n_idx];
	let abs_delta = n_alloc.abs_diff(o_alloc);
	let delta = signed_delta(o_alloc, n_alloc);

	let o_is_dir = older.flags[o_idx].contains(NodeFlags::IS_DIR);
	let n_is_dir = newer.flags[n_idx].contains(NodeFlags::IS_DIR);
	let at_depth_cap = options.max_depth.is_some_and(|max_d| depth >= max_d);

	let mut reported_child_pos_delta = 0_u64;
	let mut reported_child_neg_delta = 0_u64;

	if o_is_dir && n_is_dir && !at_depth_cap {
		let mut old_children: HashMap<&str, NodeId> = HashMap::new();
		for oc in older.children_of(o_id) {
			old_children.insert(older.node_name(oc), oc);
		}

		for nc in newer.children_of(n_id) {
			let seg = newer.node_name(nc);
			let child_path = join_path(current_path, seg, sep);
			if let Some(oc) = old_children.remove(seg) {
				let old_child_alloc = older.allocated_bytes[oc.0 as usize];
				let new_child_alloc = newer.allocated_bytes[nc.0 as usize];
				if new_child_alloc.abs_diff(old_child_alloc) >= options.min_abs_delta_bytes {
					if new_child_alloc >= old_child_alloc {
						reported_child_pos_delta = reported_child_pos_delta.saturating_add(new_child_alloc - old_child_alloc);
					} else {
						reported_child_neg_delta = reported_child_neg_delta.saturating_add(old_child_alloc - new_child_alloc);
					}
				}
				walk_matched(older, oc, newer, nc, &child_path, sep, depth + 1, options, growth, shrink);
			} else {
				let c_alloc = newer.allocated_bytes[nc.0 as usize];
				if c_alloc >= options.min_abs_delta_bytes {
					reported_child_pos_delta = reported_child_pos_delta.saturating_add(c_alloc);
					growth.push(make_added_entry(newer, nc, child_path));
				}
			}
		}

		for (seg, oc) in old_children {
			let c_alloc = older.allocated_bytes[oc.0 as usize];
			if c_alloc >= options.min_abs_delta_bytes {
				reported_child_neg_delta = reported_child_neg_delta.saturating_add(c_alloc);
				let child_path = join_path(current_path, seg, sep);
				shrink.push(make_removed_entry(older, oc, child_path));
			}
		}
	}

	let explained_by_reported_children = match delta.cmp(&0) {
		Ordering::Greater => reported_child_pos_delta.saturating_mul(10) >= delta.unsigned_abs().saturating_mul(9),
		Ordering::Less => reported_child_neg_delta.saturating_mul(10) >= delta.unsigned_abs().saturating_mul(9),
		Ordering::Equal => true,
	};

	if abs_delta >= options.min_abs_delta_bytes && !(options.collapse_trivial_ancestors && explained_by_reported_children) {
		let kind = if delta >= 0 { DiffKind::Grew } else { DiffKind::Shrank };
		let entry = DiffEntry {
			path: current_path.to_owned(),
			kind,
			is_dir: n_is_dir,
			category: newer.category[n_idx],
			old_allocated_bytes: o_alloc,
			new_allocated_bytes: n_alloc,
			delta_allocated_bytes: delta,
			delta_descendant_count: i64::from(newer.descendant_count[n_idx]) - i64::from(older.descendant_count[o_idx]),
			newer_node: Some(n_id),
		};
		if delta >= 0 {
			growth.push(entry);
		} else {
			shrink.push(entry);
		}
	}
}

fn make_added_entry(newer: &ArenaTree, n_id: NodeId, path: String) -> DiffEntry {
	let idx = n_id.0 as usize;
	let alloc = newer.allocated_bytes[idx];
	DiffEntry {
		path,
		kind: DiffKind::Added,
		is_dir: newer.flags[idx].contains(NodeFlags::IS_DIR),
		category: newer.category[idx],
		old_allocated_bytes: 0,
		new_allocated_bytes: alloc,
		delta_allocated_bytes: signed_delta(0, alloc),
		delta_descendant_count: i64::from(newer.descendant_count[idx]) + 1,
		newer_node: Some(n_id),
	}
}

fn make_removed_entry(older: &ArenaTree, o_id: NodeId, path: String) -> DiffEntry {
	let idx = o_id.0 as usize;
	let alloc = older.allocated_bytes[idx];
	DiffEntry {
		path,
		kind: DiffKind::Removed,
		is_dir: older.flags[idx].contains(NodeFlags::IS_DIR),
		category: older.category[idx],
		old_allocated_bytes: alloc,
		new_allocated_bytes: 0,
		delta_allocated_bytes: signed_delta(alloc, 0),
		delta_descendant_count: -(i64::from(older.descendant_count[idx]) + 1),
		newer_node: None,
	}
}

fn join_path(base: &str, seg: &str, sep: char) -> String {
	if base.is_empty() {
		return seg.to_owned();
	}
	let mut out = String::with_capacity(base.len() + 1 + seg.len());
	out.push_str(base);
	if !out.ends_with(['/', '\\']) {
		out.push(sep);
	}
	out.push_str(seg);
	out
}

const fn signed_delta(old: u64, new: u64) -> i64 {
	if new >= old {
		let diff = new - old;
		if diff > i64::MAX as u64 { i64::MAX } else { diff.cast_signed() }
	} else {
		let diff = old - new;
		if diff > i64::MAX as u64 { i64::MIN } else { -(diff.cast_signed()) }
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn pinpoints_growing_and_added_subtrees_without_ancestor_spam() {
		let mut older = ArenaTree::with_capacity(8);
		older.root_path = "C:/workspace".to_owned();
		older.scanned_at_unix_secs = 1_790_000_000;
		let r1 = older.add_node(NodeId::NONE, "workspace", 0, 0, 0, NodeFlags::IS_DIR);
		let p1 = older.add_node(r1, "projects", 0, 0, 0, NodeFlags::IS_DIR);
		let t1 = older.add_node(p1, "target", 0, 0, 0, NodeFlags::IS_DIR);
		let _f1 = older.add_node(t1, "deps.rlib", 10_000_000, 10_485_760, 0, NodeFlags::default());
		let old_cache = older.add_node(p1, "old_cache.bin", 20_000_000, 20_971_520, 0, NodeFlags::default());
		let _ = old_cache;
		older.rollup_subtree_sizes();

		let mut newer = ArenaTree::with_capacity(8);
		newer.root_path = "C:/workspace".to_owned();
		newer.scanned_at_unix_secs = 1_790_604_800;
		let r2 = newer.add_node(NodeId::NONE, "workspace", 0, 0, 0, NodeFlags::IS_DIR);
		let p2 = newer.add_node(r2, "projects", 0, 0, 0, NodeFlags::IS_DIR);
		let t2 = newer.add_node(p2, "target", 0, 0, 0, NodeFlags::IS_DIR);
		let _f2 = newer.add_node(t2, "deps.rlib", 90_000_000, 94_371_840, 0, NodeFlags::default());
		let wsl = newer.add_node(r2, "ext4.vhdx", 50_000_000, 52_428_800, 0, NodeFlags::default());
		let _ = wsl;
		newer.rollup_subtree_sizes();

		let diff = diff_trees(&older, &newer, DiffOptions::default());
		assert!(diff.net_delta_allocated_bytes > 0);
		assert_eq!(diff.top_growth[0].path, "C:/workspace/projects/target/deps.rlib");
		assert_eq!(diff.top_growth[0].kind, DiffKind::Grew);
		assert_eq!(diff.top_growth[1].path, "C:/workspace/ext4.vhdx");
		assert_eq!(diff.top_growth[1].kind, DiffKind::Added);
		assert_eq!(diff.top_shrink[0].path, "C:/workspace/projects/old_cache.bin");
		assert_eq!(diff.top_shrink[0].kind, DiffKind::Removed);
	}

	#[test]
	fn different_ways_of_counting_are_not_a_change() {
		let build = |measured: bool, extra: u64| {
			let mut t = ArenaTree::with_capacity(4);
			t.root_path = "C:/work".into();
			t.measured_sizes = measured;
			let root = t.add_node(NodeId::NONE, "work", 0, 0, 1, NodeFlags::IS_DIR);
			t.add_node(root, "a.exe", 50_000_000, 50_003_968, 1, NodeFlags::default());
			let (bytes, flags) = if measured {
				(0, NodeFlags::IS_HARDLINK_DEDUPED)
			} else {
				(50_003_968, NodeFlags::default())
			};
			t.add_node(root, "same.exe", 50_000_000, bytes, 1, flags);
			t.add_node(root, "log", extra, extra, 1, NodeFlags::default());
			t.rollup_subtree_sizes();
			t
		};
		for (before, after) in [(false, true), (true, false), (true, true), (false, false)] {
			let diff = diff_trees(&build(before, 4096), &build(after, 4096 * 1000), DiffOptions::default());
			assert_eq!(diff.net_delta_allocated_bytes, 4096 * 999, "{before} {after}");
			assert_eq!((diff.top_growth.len(), diff.top_shrink.len()), (1, 0), "{before} {after}");
		}
	}
}

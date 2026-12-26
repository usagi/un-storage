//! Finds the places that explain why a drive filled up since an earlier record.

use super::*;
use unstorage_core::ReclaimCategory;

const MIN_GROWTH: u64 = 16 << 20;
/// At most this many parts of a folder are named instead of the folder.
const MAX_PARTS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Spot {
	pub node: Id,
	pub grown: u64,
}

/// Growth of `n` itself, `0` when it shrank.
pub(super) fn grown(d: &Data, n: Id) -> u64 {
	u64::try_from(d.delta(n)).unwrap_or(0)
}

/// The deepest places below `scope` that still explain most of the growth above them, largest first.
pub(super) fn spots(d: &Data, scope: Id) -> Vec<Spot> {
	if d.earlier.is_none() {
		return Vec::new();
	}
	// Growth below each node regardless of what shrank next to it, so a cleanup cannot hide a new pile.
	let mut gross = vec![0_u64; d.t.len()];
	for i in (0..d.t.len()).rev() {
		if !d.t.first_child[i].is_some() {
			gross[i] = u64::try_from(d.delta(Id(u32::try_from(i).unwrap_or(0)))).unwrap_or(0);
		}
		let parent = d.t.parent[i];
		if parent.is_some() {
			gross[parent.0 as usize] = gross[parent.0 as usize].saturating_add(gross[i]);
		}
	}
	let floor = MIN_GROWTH.max(gross[scope.0 as usize] / 400);
	let mut out = Vec::new();
	for child in d.t.children_of(scope) {
		visit(d, child, &gross, floor, &mut out);
	}
	out.sort_unstable_by(|a, b| b.grown.cmp(&a.grown).then(a.node.0.cmp(&b.node.0)));
	out
}

/// The one place to name when there is room for a single name: from the top down, for as long as one part stands
/// out.
pub(super) fn main_spot(d: &Data) -> Option<Spot> {
	let mut at = Spot {
		node: Id(0),
		grown: grown(d, Id(0)),
	};
	while !is_one_thing(d, at.node) {
		let largest =
			d.t.children_of(at.node)
				.map(|node| Spot {
					node,
					grown: grown(d, node),
				})
				.max_by_key(|s| s.grown);
		match largest {
			Some(part) if part.grown >= at.grown / 3 && part.grown > 0 => at = part,
			_ => break,
		}
	}
	(at.node != Id(0) && at.grown >= MIN_GROWTH).then_some(at)
}

/// Caches, repositories, and system folders are one thing to a person; their insides only churn.
fn is_one_thing(d: &Data, n: Id) -> bool {
	!d.dir(n)
		|| d.before[n.0 as usize] == 0
		|| matches!(
			d.t.category[n.0 as usize],
			ReclaimCategory::RegenerableCache | ReclaimCategory::ProtectedSystemOrVcs
		)
}

fn visit(d: &Data, n: Id, gross: &[u64], floor: u64, out: &mut Vec<Spot>) {
	let i = n.0 as usize;
	if gross[i] < floor {
		return;
	}
	let own = grown(d, n);
	let whole = is_one_thing(d, n);
	let start = out.len();
	if !whole {
		for child in d.t.children_of(n) {
			visit(d, child, gross, floor, out);
		}
	}
	if own < floor {
		return;
	}
	// Of many parts only the largest are worth naming, and only if they tell most of the story.
	out[start..].sort_unstable_by_key(|s| std::cmp::Reverse(s.grown));
	let named = (out.len() - start).min(MAX_PARTS);
	let explained: u64 = out[start..start + named].iter().map(|s| s.grown).sum();
	if explained >= own / 10 * 7 {
		out.truncate(start + named);
	} else {
		out.truncate(start);
		out.push(Spot { node: n, grown: own });
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use unstorage_core::ColdDataPolicy;

	const MIB: u64 = 1 << 20;

	/// `(path, MiB)` leaves below one root.
	fn tree(at: i64, files: &[(&str, u64)]) -> ArenaTree {
		let mut t = ArenaTree::with_capacity(64);
		t.root_path = "C:/".into();
		t.scanned_at_unix_secs = at;
		let root = t.add_node(Id::NONE, "C:/", 0, 0, at, Flags::IS_DIR);
		for (path, mib) in files {
			let mut parent = root;
			let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
			for dir in dirs.split('/').filter(|s| !s.is_empty()) {
				let known = t.children_of(parent).find(|&c| t.node_name(c) == dir);
				parent = known.unwrap_or_else(|| t.add_node(parent, dir, 0, 0, at, Flags::IS_DIR));
			}
			t.add_node(parent, name, mib * MIB, mib * MIB, at, Flags::default());
		}
		t.rollup_subtree_sizes();
		t.refine_semantic_categories(at, ColdDataPolicy::default());
		t
	}

	fn found(old: &[(&str, u64)], new: &[(&str, u64)]) -> Vec<(String, u64)> {
		let old = tree(1_800_000_000, old);
		let d = Data::new(Arc::new(tree(1_800_086_400, new)), Some(&old), &Meter::default()).unwrap();
		spots(&d, Id(0))
			.into_iter()
			.map(|s| (d.path(s.node).replace('\\', "/").replace("C:/", ""), s.grown / MIB))
			.collect()
	}

	#[test]
	fn names_the_deepest_place_that_explains_the_growth() {
		let old = [("a/b/c/log.txt", 10), ("a/b/c/keep.bin", 500), ("x/y.bin", 100)];
		let new = [("a/b/c/log.txt", 910), ("a/b/c/keep.bin", 500), ("x/y.bin", 100)];
		assert_eq!(found(&old, &new), [("a/b/c/log.txt".to_owned(), 900)]);
	}

	#[test]
	fn cleanup_next_door_does_not_hide_a_new_pile() {
		let old = [("work/old.bin", 800), ("work/keep.txt", 1)];
		let new = [("work/new/video.mp4", 800), ("work/keep.txt", 1)];
		assert_eq!(found(&old, &new), [("work/new".to_owned(), 800)]);
	}

	#[test]
	fn many_small_parts_and_caches_are_named_as_one_folder() {
		let names: Vec<String> = (0..20).map(|i| format!("photos/{i}.raw")).collect();
		let old = [("photos/first.raw", 30), ("app/package.json", 1), ("app/node_modules/a/x.js", 20)];
		let mut new = old.to_vec();
		new.extend(names.iter().map(|n| (n.as_str(), 30)));
		new.extend([("app/node_modules/b/y.js", 100), ("app/node_modules/c/z.js", 100)]);
		assert_eq!(
			found(&old, &new),
			[("photos".to_owned(), 600), ("app/node_modules".to_owned(), 200)]
		);
	}

	#[test]
	fn nothing_is_reported_without_growth() {
		let files = [("a/b.bin", 300)];
		assert_eq!(found(&files, &files), []);
		assert_eq!(found(&files, &[("a/b.bin", 100)]), []);
	}
}

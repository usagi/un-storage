//! What may go from a folder for temporary files: only what nobody has used for a week.
//!
//! The rule holds for the folder itself and for everything picked inside it, however deep.

use std::sync::OnceLock;

use crate::place::parts;
use crate::{ArenaTree, NodeFlags, NodeId};

/// How long something in a folder for temporary files has to lie untouched.
pub const TEMP_IDLE_SECS: i64 = 7 * 86_400;

/// How far below the folder a part may be judged on its own. Below that, apps would lose pieces of what they use.
pub const TEMP_PART_LEVELS: usize = 3;

fn configured_temp() -> &'static [String] {
	static TEMP: OnceLock<Vec<String>> = OnceLock::new();
	TEMP.get_or_init(|| {
		let path = std::env::temp_dir();
		parts(&path.to_string_lossy()).into_iter().map(str::to_owned).collect()
	})
}

/// Levels between `path` and the system's folder for temporary files it lies in; 0 for that folder itself.
#[must_use]
pub fn temp_depth(path: &str) -> Option<usize> {
	let same = |a: &str, b: &str| {
		if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
	};
	let all = parts(path);
	let unix = path.starts_with('/');
	let configured = configured_temp();
	(1..=all.len())
		.find(|&n| match all[..n] {
			[.., a, b, c] if a.eq_ignore_ascii_case("AppData") && b.eq_ignore_ascii_case("Local") => c.eq_ignore_ascii_case("Temp"),
			[drive, a, b] if drive.ends_with(':') => a.eq_ignore_ascii_case("Windows") && b.eq_ignore_ascii_case("Temp"),
			["tmp"] | ["var", "tmp"] => unix,
			_ => false,
		} || (!configured.is_empty() && n == configured.len() && all[..n].iter().zip(configured).all(|(a, b)| same(a, b))))
		.map(|n| all.len() - n)
}

/// Whether only a look at the disk can tell what may go: temporary files, a folder around the system's folder for them,
/// or anything in, around, or at another folder of that name.
#[must_use]
pub fn needs_live_check(tree: &ArenaTree, node: NodeId) -> bool {
	let path = tree.node_path(node);
	let is_folder = |n: NodeId| tree.flags[n.0 as usize].contains(NodeFlags::IS_DIR);
	let above = parts(&path);
	if temp_depth(&path).is_some()
		|| temp_inside(&path).is_some()
		|| above.iter().rev().skip(usize::from(!is_folder(node))).any(|n| is_temp_name(n))
	{
		return true;
	}
	let mut open = vec![node];
	while let Some(n) = open.pop() {
		for child in tree.children_of(n).filter(|&c| is_folder(c)) {
			if is_temp_name(tree.node_name(child)) {
				return true;
			}
			open.push(child);
		}
	}
	false
}

/// The usual names of folders for temporary files.
#[must_use]
pub fn is_temp_name(name: &str) -> bool {
	name.eq_ignore_ascii_case("temp") || name.eq_ignore_ascii_case("tmp")
}

/// The system's folder for temporary files when it lies somewhere below `path`.
#[must_use]
pub fn temp_inside(path: &str) -> Option<String> {
	let same = |a: &str, b: &str| {
		if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
	};
	let (configured, outer) = (configured_temp(), parts(path));
	(!outer.is_empty() && outer.len() < configured.len() && outer.iter().zip(configured).all(|(a, b)| same(a, b)))
		.then(|| std::env::temp_dir().to_string_lossy().into_owned())
}

/// Whether `name` marks its folder as a repository.
#[must_use]
pub fn is_repository_mark(name: &str) -> bool {
	[".git", ".svn", ".hg"].iter().any(|v| name.eq_ignore_ascii_case(v))
}

/// Whether the folder at `depth` is only a shelf for others, so that each of them can be judged on its own.
///
/// `children` gives the name of each entry and whether it is a real folder.
pub fn is_temp_shelf<'a>(depth: usize, children: impl IntoIterator<Item = (&'a str, bool)>) -> bool {
	depth == 0 || depth < TEMP_PART_LEVELS && children.into_iter().all(|(name, folder)| folder && !is_repository_mark(name))
}

/// The parts of `node` that were untouched for a week when the scan ran. `None` when `node` holds no temporary files.
///
/// The cleanup itself looks at the disk again and may leave more in place.
#[must_use]
pub fn idle_temp_parts(tree: &ArenaTree, node: NodeId) -> Option<Vec<NodeId>> {
	if tree.scanned_at_unix_secs <= 0 || tree.is_virtual_guest_node(node) {
		return None;
	}
	let depth = temp_depth(&tree.node_path(node))?;
	let cutoff = tree.scanned_at_unix_secs - TEMP_IDLE_SECS;
	let is_folder = |n: NodeId| {
		let flags = tree.flags[n.0 as usize];
		flags.contains(NodeFlags::IS_DIR) && !flags.contains(NodeFlags::IS_SYMLINK_OR_JUNCTION)
	};
	let is_idle = |n: NodeId| {
		let touched = tree.mtime_unix_secs[n.0 as usize];
		touched > 0 && touched < cutoff
	};
	let is_shelf = |n: NodeId, depth: usize| is_temp_shelf(depth, tree.children_of(n).map(|c| (tree.node_name(c), is_folder(c))));

	// A folder that has to stay in one piece keeps everything in it, whichever part was picked.
	let mut around = node;
	for depth in (1..depth).rev() {
		around = tree.parent[around.0 as usize];
		if !around.is_some() {
			break;
		}
		let is_repository = tree.children_of(around).any(|c| is_repository_mark(tree.node_name(c)));
		if is_repository || !(is_idle(around) || is_shelf(around, depth)) {
			return Some(Vec::new());
		}
	}

	let mut found = Vec::new();
	let mut open = vec![(node, depth)];
	while let Some((node, depth)) = open.pop() {
		if depth > 0 && is_idle(node) {
			found.push(node);
			continue;
		}
		if is_folder(node) && is_shelf(node, depth) {
			open.extend(tree.children_of(node).map(|c| (c, depth + 1)));
		}
	}
	Some(found)
}

/// How much of `node` a cleanup can take: all of it, or its idle parts when it holds temporary files.
#[must_use]
pub fn removable_bytes(tree: &ArenaTree, node: NodeId) -> u64 {
	let size = |n: NodeId| tree.allocated_bytes[n.0 as usize];
	idle_temp_parts(tree, node).map_or_else(
		|| size(node),
		|parts| parts.into_iter().fold(0, |sum, n| sum.saturating_add(size(n))),
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{CleanupBasket, PlannedAction, StagedCandidate};

	const NOW: i64 = 1_800_000_000;
	const OLD: i64 = NOW - 30 * 86_400;

	#[test]
	fn only_the_systems_own_folders_count() {
		assert_eq!(temp_depth("C:/Users/workspace_user/AppData/Local/Temp"), Some(0));
		assert_eq!(temp_depth(r"C:\Users\workspace_user\appdata\local\temp\app\a.bin"), Some(2));
		assert_eq!(temp_depth("C:/Windows/Temp/x"), Some(1));
		assert_eq!(temp_depth("/var/tmp/x"), Some(1));
		assert_eq!(temp_depth("D:/work/Temp/x"), None);
		assert_eq!(temp_depth("D:/work/tmp"), None);
		assert_eq!(temp_depth("C:/Users/workspace_user/AppData/Local/Temporary"), None);
	}

	#[test]
	fn scripts_leave_everything_near_temporary_files_alone() {
		let mut t = ArenaTree::with_capacity(8);
		t.root_path = "D:/work".into();
		let root = t.add_node(NodeId::NONE, "work", 0, 0, OLD, NodeFlags::IS_DIR);
		let app = t.add_node(root, "app", 0, 0, OLD, NodeFlags::IS_DIR);
		let temp = t.add_node(app, "Temp", 0, 0, OLD, NodeFlags::IS_DIR);
		let job = t.add_node(temp, "job", 0, 0, OLD, NodeFlags::IS_DIR);
		let file = t.add_node(job, "a.bin", 1, 1, OLD, NodeFlags::default());
		let other = t.add_node(root, "other", 0, 0, OLD, NodeFlags::IS_DIR);
		let named = t.add_node(other, "tmp", 1, 1, OLD, NodeFlags::default());
		assert!([root, app, temp, job, file].into_iter().all(|n| needs_live_check(&t, n)));
		assert!(![other, named].into_iter().any(|n| needs_live_check(&t, n)));

		let system = std::env::temp_dir();
		t.root_path = system.parent().unwrap().to_string_lossy().into_owned();
		assert!(needs_live_check(&t, root));
	}

	#[test]
	fn a_part_in_use_keeps_itself_but_not_its_idle_neighbours() {
		let mut t = ArenaTree::with_capacity(32);
		t.root_path = "C:/Users/workspace_user/AppData/Local".into();
		t.scanned_at_unix_secs = NOW;
		let dir = NodeFlags::IS_DIR;
		let root = t.add_node(NodeId::NONE, "Local", 0, 0, OLD, dir);
		let temp = t.add_node(root, "Temp", 0, 0, OLD, dir);
		let tool = t.add_node(temp, "tool", 0, 0, OLD, dir);
		let sessions = t.add_node(tool, "sessions", 0, 0, OLD, dir);
		let live = t.add_node(sessions, "live", 0, 0, OLD, dir);
		let live_old = t.add_node(live, "old", 0, 0, OLD, dir);
		t.add_node(live_old, "a", 10, 10, OLD, NodeFlags::default());
		let live_new = t.add_node(live, "new", 0, 0, OLD, dir);
		t.add_node(live_new, "b", 20, 20, NOW - 60, NodeFlags::default());
		let done = t.add_node(sessions, "done", 0, 0, OLD, dir);
		t.add_node(done, "c", 300, 300, OLD, NodeFlags::default());
		// Files next to folders: one thing that belongs together.
		let app = t.add_node(temp, "app", 0, 0, OLD, dir);
		t.add_node(app, "lock", 1, 1, NOW - 60, NodeFlags::default());
		let data = t.add_node(app, "data", 0, 0, OLD, dir);
		t.add_node(data, "d", 4000, 4000, OLD, NodeFlags::default());
		// A repository is never taken apart.
		let repo = t.add_node(temp, "repo", 0, 0, OLD, dir);
		let git = t.add_node(repo, ".git", 0, 0, OLD, dir);
		t.add_node(git, "e", 1, 1, NOW - 60, NodeFlags::default());
		let source = t.add_node(repo, "src", 0, 0, OLD, dir);
		t.add_node(source, "f", 50_000, 50_000, OLD, NodeFlags::default());
		t.rollup_subtree_sizes();

		for node in [temp, tool, sessions] {
			assert_eq!(idle_temp_parts(&t, node), Some(vec![done]));
			assert_eq!(removable_bytes(&t, node), 300);
		}
		for node in [live, app, repo] {
			assert_eq!(removable_bytes(&t, node), 0);
		}
		assert_eq!(idle_temp_parts(&t, root), None);

		let mut basket = CleanupBasket::new();
		let mut stage = |node: NodeId, action: PlannedAction| {
			basket.stage(
				&t,
				StagedCandidate {
					node,
					action,
					reclaimable_bytes: t.allocated_bytes[node.0 as usize],
					reason: String::new(),
					proposed_by_mcp: false,
				},
			)
		};
		let away = || PlannedAction::MoveToArchive {
			destination_root: "D:/archive".into(),
		};
		assert!(stage(live, PlannedAction::MoveToTrash).is_err() && stage(app, PlannedAction::MoveToTrash).is_err());
		assert!(stage(tool, away()).is_err() && stage(live, away()).is_err());
		assert!(stage(tool, PlannedAction::MoveToTrash).is_ok());
		assert!(stage(done, away()).is_ok());
		assert_eq!(basket.items()[0].reclaimable_bytes, 300);
	}
}

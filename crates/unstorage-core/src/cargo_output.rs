//! Ownership analysis of Cargo output directories.
//!
//! People keep screenshots, exports, logs, and packages next to Cargo's own files under `target/`.
//! Only entries whose shape proves that Cargo wrote them are reported as owned; everything else is foreign
//! and must never be offered as a rebuildable cache.

use std::collections::HashSet;

use crate::place::parts;
use crate::{ArenaTree, ClassificationEvidence, NodeFlags, NodeId};

const MAX_CONTAINER_DEPTH: u8 = 6;
/// Holds programs built from a package's examples, named and accompanied like those of the profile itself.
const EXAMPLES: &str = "examples";
/// Smaller debug symbols and link libraries are not worth a line of their own in the Basket.
const MIN_INTERMEDIATE_FILE: u64 = 16 << 20;

/// One verified `<profile>` directory (`debug`, `release`, or any custom name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoProfile {
	pub node: NodeId,
	/// Path below the analyzed directory, e.g. `debug` or `x86_64-pc-windows-msvc/release`.
	pub label: String,
	pub owned: Vec<NodeId>,
	pub foreign: Vec<NodeId>,
}

impl CargoProfile {
	/// Smallest set of nodes covering everything Cargo owns in this profile.
	#[must_use]
	pub fn removable_nodes(&self) -> Vec<NodeId> {
		if self.foreign.is_empty() {
			vec![self.node]
		} else {
			self.owned.clone()
		}
	}

	/// Compiler output that no built program needs in order to run. Programs and libraries loaded by them stay,
	/// and so do small files next to them.
	#[must_use]
	pub fn intermediate_nodes(&self, tree: &ArenaTree) -> Vec<NodeId> {
		self.pieces(tree)
			.filter(|&n| {
				let bytes = tree.allocated_bytes[n.0 as usize];
				if is_dir(tree, n) {
					bytes > 0
				} else {
					bytes >= MIN_INTERMEDIATE_FILE && !is_program(tree.node_name(n))
				}
			})
			.collect()
	}

	/// Built programs and the libraries next to them.
	#[must_use]
	pub fn program_nodes(&self, tree: &ArenaTree) -> Vec<NodeId> {
		self.pieces(tree)
			.filter(|&n| !is_dir(tree, n) && is_program(tree.node_name(n)))
			.collect()
	}

	/// What Cargo owns, with a folder of built examples taken apart so that the programs in it can stay.
	fn pieces<'a>(&'a self, tree: &'a ArenaTree) -> impl Iterator<Item = NodeId> + 'a {
		self.owned.iter().copied().flat_map(move |n| {
			let apart = is_dir(tree, n)
				&& tree.node_name(n) == EXAMPLES
				&& tree.children_of(n).any(|c| !is_dir(tree, c) && is_program(tree.node_name(c)));
			let inside: Vec<NodeId> = if apart { tree.children_of(n).collect() } else { vec![n] };
			inside
		})
	}
}

/// Split of a Cargo output directory into owned and foreign entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CargoOutput {
	pub profiles: Vec<CargoProfile>,
	/// Owned entries outside any profile (`.rustc_info.json`, `CACHEDIR.TAG`, rustdoc output).
	pub owned: Vec<NodeId>,
	/// Entries outside any profile that Cargo did not demonstrably create.
	pub foreign: Vec<NodeId>,
}

impl CargoOutput {
	#[must_use]
	pub fn foreign_nodes(&self) -> Vec<NodeId> {
		let mut all = self.foreign.clone();
		all.extend(self.profiles.iter().flat_map(|p| p.foreign.iter().copied()));
		all
	}

	/// Nodes to remove for a `cargo clean` equivalent of `root` that leaves every foreign entry in place.
	#[must_use]
	pub fn removable_nodes(&self, root: NodeId) -> Vec<NodeId> {
		if self.profiles.is_empty() {
			return Vec::new();
		}
		if self.foreign.is_empty() && self.profiles.iter().all(|p| p.foreign.is_empty()) {
			return vec![root];
		}
		let mut nodes = self.owned.clone();
		nodes.extend(self.profiles.iter().flat_map(CargoProfile::removable_nodes));
		nodes
	}
}

/// Classifies the contents of `root` (a `target/` directory, a detached build directory, or a single profile).
#[must_use]
pub fn analyze_cargo_output(tree: &ArenaTree, root: NodeId) -> CargoOutput {
	let mut out = CargoOutput::default();
	if is_profile(tree, root) {
		out.profiles.push(inspect_profile(tree, root, tree.node_name(root).to_owned()));
	} else {
		visit_container(tree, root, "", 0, &mut out);
	}
	out
}

/// Entries strictly below `node` that Cargo did not create, when `node` is a build directory or part of one.
/// Taking `node` as a whole would take them along.
#[must_use]
pub fn foreign_in_build(tree: &ArenaTree, node: NodeId) -> Vec<NodeId> {
	// The scan may have begun inside a build directory, for example at `target/debug`. Nothing marks that one as a whole,
	// so the outermost folder that looks like one counts.
	let (mut root, mut at) = (None, node);
	while at.is_some() {
		let is_marked = matches!(
			tree.evidence[at.0 as usize],
			ClassificationEvidence::RustCargoTarget | ClassificationEvidence::CachedirTagBuildOutput
		) || tree
			.children_of(at)
			.any(|c| tree.node_name(c) == ".rustc_info.json" && !is_dir(tree, c));
		// A `target` with nothing but the output for another platform in it.
		let is_target = || {
			parts(&tree.node_path(at)).last().is_some_and(|name| name.ends_with("target"))
				&& tree.children_of(at).any(|c| is_dir(tree, c) && holds_profiles(tree, c))
		};
		if is_marked || is_profile(tree, at) || holds_profiles(tree, at) || is_target() {
			root = Some(at);
		}
		if is_marked {
			break;
		}
		at = tree.parent[at.0 as usize];
	}
	let Some(root) = root else {
		return Vec::new();
	};
	let mut foreign = analyze_cargo_output(tree, root).foreign_nodes();
	foreign.retain(|&n| tree.is_ancestor(node, n, false));
	foreign
}

fn visit_container(tree: &ArenaTree, dir: NodeId, prefix: &str, depth: u8, out: &mut CargoOutput) {
	for child in tree.children_of(dir) {
		if is_unreadable_or_link(tree, child) {
			out.foreign.push(child);
			continue;
		}
		if holds_nothing(tree, child) {
			continue;
		}
		let name = tree.node_name(child);
		let label = format!("{prefix}{name}");
		if !is_dir(tree, child) {
			if is_cargo_marker(name) {
				if !is_empty(tree, child) {
					out.owned.push(child);
				}
			} else {
				out.foreign.push(child);
			}
		} else if is_profile(tree, child) {
			out.profiles.push(inspect_profile(tree, child, label));
		} else if depth < MAX_CONTAINER_DEPTH && holds_profiles(tree, child) {
			visit_container(tree, child, &format!("{label}/"), depth + 1, out);
		} else if is_rustdoc(tree, child) {
			for part in tree.children_of(child) {
				let before = out.foreign.len();
				placed_in_docs(tree, part, &mut out.foreign);
				if out.foreign.len() == before {
					out.owned.push(part);
				}
			}
		} else {
			out.foreign.push(child);
		}
	}
}

fn hashed_unit(name: &str) -> bool {
	name.rsplit_once('-')
		.is_some_and(|(stem, hash)| !stem.is_empty() && hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn intermediate_file(kind: &str, name: &str) -> bool {
	let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
	match kind {
		"deps" => {
			artifact_stem(name).is_some_and(hashed_unit)
				|| name
					.strip_suffix(".rcgu.o")
					.and_then(|s| s.split('.').next())
					.is_some_and(hashed_unit)
		}
		"incremental" => {
			matches!(
				name,
				"dep-graph.bin" | "query-cache.bin" | "work-products.bin" | "thin-lto-past-keys.bin"
			) || matches!(extension, "o" | "obj" | "pre-lto" | "bc")
				|| name.starts_with("s-") && extension == "lock"
		}
		".fingerprint" => {
			name == "invoked.timestamp"
				|| [
					"lib-",
					"test-lib-",
					"bin-",
					"test-bin-",
					"example-",
					"test-integration-test-",
					"build-script-",
					"run-build-script-",
					"bench-",
				]
				.iter()
				.any(|prefix| {
					let base = name.strip_prefix("dep-").or_else(|| name.strip_prefix("output-")).unwrap_or(name);
					base.strip_prefix(prefix).is_some_and(|suffix| {
						!suffix.is_empty()
							&& suffix
								.strip_suffix(".json")
								.unwrap_or(suffix)
								.bytes()
								.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
					})
				})
		}
		"build" => {
			matches!(
				name,
				"output" | "stderr" | "root-output" | "invoked.timestamp" | "build-script-build" | "build-script-build.exe"
			) || matches!(extension, "o" | "obj" | "a" | "lib" | "rmeta" | "rlib")
				|| artifact_stem(name).is_some_and(|s| s.starts_with("build_script_") && hashed_unit(s))
		}
		_ => false,
	}
}

fn inspect_intermediates(tree: &ArenaTree, part: NodeId, foreign: &mut Vec<NodeId>) {
	let kind = tree.node_name(part);
	let mut open = vec![part];
	while let Some(dir) = open.pop() {
		for n in tree.children_of(dir) {
			let name = tree.node_name(n);
			if is_unreadable_or_link(tree, n) {
				foreign.push(n);
			} else if is_dir(tree, n) {
				let recognized = match kind {
					"build" => {
						if dir == part {
							hashed_unit(name)
						} else {
							name == "out"
						}
					}
					".fingerprint" => dir == part && hashed_unit(name),
					"incremental" => {
						if dir == part {
							name.rsplit_once('-')
								.is_some_and(|(_, hash)| hash.len() >= 6 && hash.bytes().all(|b| b.is_ascii_alphanumeric()))
						} else {
							name.starts_with("s-")
						}
					}
					_ => false,
				};
				if recognized {
					open.push(n);
				} else {
					foreign.push(n);
				}
			} else if !intermediate_file(kind, name) {
				foreign.push(n);
			}
		}
	}
}

/// Check the entire selection, including Cargo output nested below a selected project.
#[must_use]
pub fn foreign_in_selection(tree: &ArenaTree, node: NodeId) -> Vec<NodeId> {
	let mut found = foreign_in_build(tree, node);
	if !is_dir(tree, node) {
		return found;
	}
	let mut todo = vec![node];
	while let Some(n) = todo.pop() {
		if n != node
			&& (matches!(
				tree.evidence[n.0 as usize],
				ClassificationEvidence::RustCargoTarget | ClassificationEvidence::CachedirTagBuildOutput
			) || is_profile(tree, n))
		{
			found.extend(analyze_cargo_output(tree, n).foreign_nodes());
		} else {
			todo.extend(tree.children_of(n).filter(|&child| is_dir(tree, child)));
		}
	}
	found.sort_unstable_by_key(|n| n.0);
	found.dedup();
	found
}

fn inspect_profile(tree: &ArenaTree, dir: NodeId, label: String) -> CargoProfile {
	let (mut owned, mut foreign) = split_artifacts(tree, dir, &[".fingerprint", "build", "deps", EXAMPLES, "incremental"]);
	// A well-known directory name does not establish ownership of its contents.
	owned.retain(|&part| {
		if !is_dir(tree, part) || tree.node_name(part) == EXAMPLES {
			return true;
		}
		let before = foreign.len();
		inspect_intermediates(tree, part, &mut foreign);
		before == foreign.len()
	});
	// An empty file of somebody else counts as well, so this does not ask for the size of the folder.
	let examples = tree
		.children_of(dir)
		.find(|&n| is_dir(tree, n) && !is_unreadable_or_link(tree, n) && tree.node_name(n) == EXAMPLES);
	if let Some(examples) = examples {
		let (built, placed) = split_artifacts(tree, examples, &[]);
		if !placed.is_empty() {
			owned.retain(|&n| n != examples);
			owned.extend(built);
			foreign.extend(placed);
		}
	}
	CargoProfile {
		node: dir,
		label,
		owned,
		foreign,
	}
}

/// What Cargo put into a folder of artifacts, and what something else did. `folders` names those that Cargo makes there.
fn split_artifacts(tree: &ArenaTree, dir: NodeId, folders: &[&str]) -> (Vec<NodeId>, Vec<NodeId>) {
	// Cargo writes `<artifact>.d` next to every uplifted artifact, so a file without one was put there by something else,
	// and so was a `.d` file on its own.
	let files = || tree.children_of(dir).filter(|&c| !is_dir(tree, c)).map(|c| tree.node_name(c));
	let made: HashSet<String> = files()
		.filter(|name| name.strip_suffix(".d").is_none())
		.filter_map(|name| artifact_stem(name).map(normalized))
		.collect();
	let artifact_stems: HashSet<String> = files()
		.filter_map(|name| name.strip_suffix(".d").map(normalized))
		.filter(|stem| made.contains(stem))
		.collect();
	let mut owned = Vec::new();
	let mut foreign = Vec::new();
	for child in tree.children_of(dir) {
		if is_unreadable_or_link(tree, child) {
			foreign.push(child);
			continue;
		}
		if holds_nothing(tree, child) {
			continue;
		}
		let name = tree.node_name(child);
		let is_owned = if is_dir(tree, child) {
			folders.contains(&name)
		} else {
			is_cargo_marker(name) || artifact_stem(name).is_some_and(|stem| artifact_stems.contains(&normalized(stem)))
		};
		if !is_owned {
			foreign.push(child);
		} else if !is_empty(tree, child) {
			owned.push(child);
		}
	}
	(owned, foreign)
}

/// Taking an empty lock frees nothing, and without it nobody could tell a build directory with other files left in it.
fn is_empty(tree: &ArenaTree, node: NodeId) -> bool {
	tree.logical_bytes[node.0 as usize] == 0
}

fn is_dir(tree: &ArenaTree, node: NodeId) -> bool {
	tree.flags[node.0 as usize].contains(NodeFlags::IS_DIR)
}

fn is_unreadable_or_link(tree: &ArenaTree, node: NodeId) -> bool {
	let flags = tree.flags[node.0 as usize];
	flags.contains(NodeFlags::ACCESS_DENIED) || flags.contains(NodeFlags::IS_SYMLINK_OR_JUNCTION)
}

/// Whether `node` is a folder without a single file. An empty file still is one that somebody put there.
fn holds_nothing(tree: &ArenaTree, node: NodeId) -> bool {
	let mut open = vec![node];
	while let Some(n) = open.pop() {
		if !is_dir(tree, n) || is_unreadable_or_link(tree, n) || tree.logical_bytes[n.0 as usize] > 0 {
			return false;
		}
		open.extend(tree.children_of(n));
	}
	true
}

fn is_profile(tree: &ArenaTree, dir: NodeId) -> bool {
	let mut has_lock = false;
	let mut has_units = false;
	for child in tree.children_of(dir) {
		match (tree.node_name(child), is_dir(tree, child)) {
			(".cargo-lock" | ".cargo-build-lock", false) | (".fingerprint", true) => has_lock = true,
			("deps" | "build", true) => has_units = true,
			_ => {}
		}
	}
	has_lock && has_units
}

fn holds_profiles(tree: &ArenaTree, dir: NodeId) -> bool {
	let (mut any, mut has_manifest) = (false, false);
	for child in tree.children_of(dir) {
		if is_dir(tree, child) {
			any |= is_profile(tree, child);
		} else if tree.node_name(child) == "Cargo.toml" {
			has_manifest = true;
		}
	}
	// A project may keep profiles of its own next to its manifest. Inside `target`, a manifest is just one more file.
	any && (!has_manifest || lies_in_target(tree, dir))
}

/// Judged by the real path, because the scan may have begun inside `target`.
fn lies_in_target(tree: &ArenaTree, dir: NodeId) -> bool {
	parts(&tree.node_path(dir)).iter().rev().skip(1).any(|p| *p == "target")
}

/// Adds what rustdoc did not write below `node`. It writes web pages with their scripts, styles, fonts, and icons.
fn placed_in_docs(tree: &ArenaTree, node: NodeId, foreign: &mut Vec<NodeId>) {
	let mut open = vec![node];
	while let Some(n) = open.pop() {
		let name = tree.node_name(n);
		if is_unreadable_or_link(tree, n) {
			foreign.push(n);
		} else if is_dir(tree, n) {
			// Its files carry a digest in their names and include the licenses of the fonts.
			if name != "static.files" {
				open.extend(tree.children_of(n));
			}
		} else {
			let ending = name.rsplit_once('.').map_or("", |(_, ext)| ext);
			if name != ".lock" && !matches!(ending, "html" | "js" | "css" | "json" | "woff2" | "svg") {
				foreign.push(n);
			}
		}
	}
}

fn is_rustdoc(tree: &ArenaTree, dir: NodeId) -> bool {
	tree.node_name(dir) == "doc"
		&& tree
			.children_of(dir)
			.any(|c| matches!(tree.node_name(c), "static.files" | "crates.js"))
}

fn is_cargo_marker(name: &str) -> bool {
	matches!(
		name,
		".rustc_info.json"
			| ".rustdoc_fingerprint.json"
			| ".future-incompat-report.json"
			| "CACHEDIR.TAG"
			| ".cargo-lock"
			| ".cargo-build-lock"
			| ".cargo-artifact-lock"
	)
}

/// The name of the crate in the file name of an artifact. Anything left over, as in `app.backup.pdb`, stays part of it
/// and so matches no crate. `None` for files that Cargo never makes.
fn artifact_stem(name: &str) -> Option<&str> {
	for ending in [".dll.lib", ".dll.exp", ".dll.a"] {
		if let Some(stem) = name.strip_suffix(ending) {
			return Some(stem);
		}
	}
	let Some((stem, ext)) = name.rsplit_once('.') else {
		return Some(name);
	};
	matches!(
		ext,
		"d" | "exe" | "dll" | "pdb" | "lib" | "exp" | "rlib" | "rmeta" | "so" | "dylib" | "a" | "wasm" | "dwp"
	)
	.then_some(stem)
}

/// Unix programs carry no extension.
fn is_program(name: &str) -> bool {
	!is_cargo_marker(name)
		&& name
			.rsplit_once('.')
			.is_none_or(|(_, ext)| matches!(ext, "exe" | "dll" | "so" | "dylib" | "wasm"))
}

/// Cargo writes `my-app.exe` next to `my_app.pdb`.
fn normalized(stem: &str) -> String {
	stem.replace('-', "_")
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{ColdDataPolicy, analyze_rust_target_trim};

	const NOW: i64 = 1_800_000_000;
	const OLD: i64 = NOW - 60 * 86_400;

	fn dir(t: &mut ArenaTree, parent: NodeId, name: &str) -> NodeId {
		t.add_node(parent, name, 0, 0, OLD, NodeFlags::IS_DIR)
	}

	fn file(t: &mut ArenaTree, parent: NodeId, name: &str) -> NodeId {
		t.add_node(parent, name, 4096, 4096, OLD, NodeFlags::default())
	}

	fn profile(t: &mut ArenaTree, parent: NodeId, name: &str) -> NodeId {
		let p = dir(t, parent, name);
		t.add_node(p, ".cargo-lock", 0, 0, OLD, NodeFlags::default());
		let deps = dir(t, p, "deps");
		file(t, deps, "libx-0123456789abcdef.rlib");
		for f in ["my-app.d", "my-app.exe", "my_app.pdb"] {
			file(t, p, f);
		}
		p
	}

	fn project(t: &mut ArenaTree) -> NodeId {
		t.scanned_at_unix_secs = NOW;
		let root = t.add_node(NodeId::NONE, "app", 0, 0, OLD, NodeFlags::IS_DIR);
		file(t, root, "Cargo.toml");
		let target = dir(t, root, "target");
		file(t, target, ".rustc_info.json");
		target
	}

	#[test]
	fn nested_user_files_keep_mixed_units_out_of_every_scope() {
		let mut t = ArenaTree::with_capacity(64);
		let target = project(&mut t);
		let project = t.parent[target.0 as usize];
		let debug = profile(&mut t, target, "debug");
		let deps = t.children_of(debug).find(|&n| t.node_name(n) == "deps").unwrap();
		let notes = file(&mut t, deps, "client.pdf");
		let private_lib = file(&mut t, deps, "custom.rlib");
		let inc = dir(&mut t, debug, "incremental");
		let photo = file(&mut t, inc, "photo.jpg");
		let build = dir(&mut t, debug, "build");
		let krate = dir(&mut t, build, "demo-1234567890abcdef");
		let out = dir(&mut t, krate, "out");
		let backup = file(&mut t, out, "notes.zip");
		let fingerprints = dir(&mut t, debug, ".fingerprint");
		let report = file(&mut t, fingerprints, "report.json");
		finish(&mut t);
		let plan = analyze_rust_target_trim(&t, target, NOW, 7);
		for n in [notes, photo, backup, report, private_lib] {
			assert!(foreign_in_selection(&t, project).contains(&n));
			for nodes in [
				&plan.incremental_nodes,
				&plan.intermediate_nodes,
				&plan.full_clean_nodes,
				&plan.dormant_profile_nodes,
			] {
				assert!(!covered(&t, nodes, n));
			}
		}
	}
	#[test]
	fn an_empty_file_alone_in_examples_stays() {
		let mut t = ArenaTree::with_capacity(32);
		let target = project(&mut t);
		let debug = profile(&mut t, target, "debug");
		let examples = dir(&mut t, debug, EXAMPLES);
		let mine = t.add_node(examples, "remember-me", 0, 0, OLD, NodeFlags::default());
		finish(&mut t);
		for picked in [target, debug, examples] {
			assert_eq!(foreign_in_build(&t, picked), [mine]);
		}
	}

	fn finish(t: &mut ArenaTree) {
		t.rollup_subtree_sizes();
		t.refine_semantic_categories(NOW, ColdDataPolicy::default());
	}

	fn covered(t: &ArenaTree, nodes: &[NodeId], victim: NodeId) -> bool {
		nodes.iter().any(|&n| t.is_ancestor(n, victim, true))
	}

	#[test]
	fn user_files_under_target_are_never_offered_at_any_level() {
		let mut t = ArenaTree::with_capacity(64);
		let target = project(&mut t);
		let debug = profile(&mut t, target, "debug");
		let release = profile(&mut t, target, "release");
		let custom = profile(&mut t, target, "watch");
		let tmp = dir(&mut t, target, "tmp");
		let avatar = file(&mut t, tmp, "exported.unavatar");
		let shot = file(&mut t, target, "screenshot.png");
		let dll = file(&mut t, release, "ThirdParty.dll");
		let configs = dir(&mut t, release, "configs");
		let config = file(&mut t, configs, "mine.toml");
		finish(&mut t);

		let plan = analyze_rust_target_trim(&t, target, NOW, 7);
		for nodes in [
			&plan.incremental_nodes,
			&plan.dormant_profile_nodes,
			&plan.intermediate_nodes,
			&plan.full_clean_nodes,
		] {
			for victim in [avatar, shot, dll, config] {
				assert!(!covered(&t, nodes, victim), "{} was offered", t.node_name(victim));
			}
		}
		for profile in [debug, release, custom] {
			for child in t.children_of(profile).filter(|&c| t.allocated_bytes[c.0 as usize] > 0) {
				let gone = covered(&t, &plan.dormant_profile_nodes, child);
				assert_eq!(gone, t.node_name(child) == "deps", "{}", t.node_name(child));
			}
		}
		assert_eq!(plan.foreign_bytes, 4 * 4096);
		assert_eq!(plan.full_clean_bytes + plan.foreign_bytes, t.allocated_bytes[target.0 as usize]);
	}

	#[test]
	fn programs_stay_while_everything_they_do_not_need_goes() {
		let mut t = ArenaTree::with_capacity(64);
		let target = project(&mut t);
		let release = profile(&mut t, target, "release");
		file(&mut t, release, "libplugin.d");
		let plugin = file(&mut t, release, "plugin.dll");
		file(&mut t, release, "plugin.d");
		let build = dir(&mut t, release, "build");
		file(&mut t, build, "out.o");
		let symbols = t.add_node(release, "my_app.dwp", 64 << 20, 64 << 20, OLD, NodeFlags::default());
		finish(&mut t);
		let plan = analyze_rust_target_trim(&t, target, NOW, 7);
		let named = |nodes: &[NodeId]| {
			let mut names: Vec<_> = nodes.iter().map(|&n| t.node_name(n)).collect();
			names.sort_unstable();
			names
		};
		assert_eq!(named(&plan.intermediate_nodes), ["build", "deps", "my_app.dwp"]);
		assert_eq!(named(&plan.program_nodes), ["my-app.exe", "plugin.dll"]);
		assert!(!covered(&t, &plan.intermediate_nodes, plugin) && covered(&t, &plan.intermediate_nodes, symbols));
		// Nobody built here for weeks, so the automatic choice is the same, and it never takes the programs.
		assert_eq!(plan.dormant_profile_nodes, plan.intermediate_nodes);
		assert_eq!(plan.default_nodes().0, plan.intermediate_nodes);
	}

	#[test]
	fn built_examples_stay_with_the_programs_and_own_files_next_to_them_always() {
		let mut t = ArenaTree::with_capacity(64);
		let target = project(&mut t);
		let debug = profile(&mut t, target, "debug");
		let examples = dir(&mut t, debug, "examples");
		for f in ["demo.d", "demo.exe"] {
			file(&mut t, examples, f);
		}
		let symbols = t.add_node(examples, "demo.pdb", 64 << 20, 64 << 20, OLD, NodeFlags::default());
		let mine = file(&mut t, examples, "result.png");
		finish(&mut t);
		let plan = analyze_rust_target_trim(&t, target, NOW, 7);
		assert!(covered(&t, &plan.intermediate_nodes, symbols));
		assert!(plan.program_nodes.iter().any(|&n| t.node_name(n) == "demo.exe"));
		for &n in &plan.program_nodes {
			assert!(!covered(&t, &plan.intermediate_nodes, n), "{}", t.node_name(n));
		}
		assert!(!covered(&t, &plan.intermediate_nodes, mine) && !covered(&t, &plan.full_clean_nodes, mine));
		assert_eq!(foreign_in_build(&t, debug), [mine]);
	}

	#[test]
	fn own_files_are_noticed_when_the_scan_begins_inside_a_build_directory() {
		let mut t = ArenaTree::with_capacity(64);
		t.root_path = "C:/work/app/target/x86_64-pc-windows-msvc".into();
		t.scanned_at_unix_secs = NOW;
		let root = t.add_node(NodeId::NONE, "x86_64-pc-windows-msvc", 0, 0, OLD, NodeFlags::IS_DIR);
		profile(&mut t, root, "debug");
		let mine = file(&mut t, root, "mine.txt");
		finish(&mut t);
		assert_eq!(foreign_in_build(&t, root), [mine]);
	}

	#[test]
	fn own_files_that_look_like_build_output_are_told_apart() {
		let mut t = ArenaTree::with_capacity(96);
		let target = project(&mut t);
		let debug = profile(&mut t, target, "debug");
		for f in ["plugin.d", "plugin.dll", "plugin.dll.lib", "plugin.dll.exp"] {
			file(&mut t, debug, f);
		}
		let saved = file(&mut t, debug, "my_app.backup.pdb");
		let lone = file(&mut t, debug, "notes.d");
		let empty = t.add_node(debug, "remember-me", 0, 0, OLD, NodeFlags::default());
		dir(&mut t, debug, "no-files-here");
		let examples = dir(&mut t, debug, "examples");
		for f in ["demo.d", "demo.exe"] {
			file(&mut t, examples, f);
		}
		let saved_example = file(&mut t, examples, "demo.old.pdb");
		let own_folder = dir(&mut t, examples, "build");
		file(&mut t, own_folder, "notes.txt");
		let doc = dir(&mut t, target, "doc");
		file(&mut t, doc, "crates.js");
		let fonts = dir(&mut t, doc, "static.files");
		file(&mut t, fonts, "LICENSE-1a2b.md");
		let krate = dir(&mut t, doc, "app");
		file(&mut t, krate, "index.html");
		let paper = file(&mut t, krate, "paper.pdf");
		finish(&mut t);

		let mine = [saved, lone, empty, saved_example, own_folder, paper];
		let mut foreign = foreign_in_build(&t, target);
		foreign.sort_unstable_by_key(|n| n.0);
		assert_eq!(foreign, mine);
		let plan = analyze_rust_target_trim(&t, target, NOW, 7);
		for nodes in [&plan.intermediate_nodes, &plan.full_clean_nodes] {
			for victim in mine {
				assert!(!covered(&t, nodes, victim), "{} was offered", t.node_name(victim));
			}
		}
		let pages = t.children_of(doc).find(|&n| t.node_name(n) == "crates.js").unwrap();
		assert!(covered(&t, &plan.full_clean_nodes, pages));
	}

	#[test]
	fn own_files_are_noticed_wherever_in_target_the_scan_began() {
		for (path, name) in [
			("C:/work/app/target/debug", "debug"),
			("C:/work/app/target/x86_64-pc-windows-msvc", "x86_64-pc-windows-msvc"),
		] {
			let mut t = ArenaTree::with_capacity(64);
			t.root_path = path.into();
			t.scanned_at_unix_secs = NOW;
			let above = t.add_node(NodeId::NONE, name, 0, 0, OLD, NodeFlags::IS_DIR);
			let debug = if name == "debug" {
				for (f, flags) in [(".cargo-build-lock", NodeFlags::default()), ("deps", NodeFlags::IS_DIR)] {
					t.add_node(above, f, 0, 0, OLD, flags);
				}
				above
			} else {
				// A project unpacked into the build directory.
				file(&mut t, above, "Cargo.toml");
				profile(&mut t, above, "debug")
			};
			let examples = dir(&mut t, debug, "examples");
			let mine = file(&mut t, examples, "mine.txt");
			finish(&mut t);
			assert_eq!(foreign_in_build(&t, examples), [mine], "{path}");
			assert!(foreign_in_build(&t, above).contains(&mine), "{path}");
		}

		// `target` itself, with nothing but another platform's output in it.
		let mut t = ArenaTree::with_capacity(64);
		t.root_path = "C:/work/app/target".into();
		t.scanned_at_unix_secs = NOW;
		let target = t.add_node(NodeId::NONE, "target", 0, 0, OLD, NodeFlags::IS_DIR);
		let triple = dir(&mut t, target, "x86_64-pc-windows-msvc");
		profile(&mut t, triple, "debug");
		let mine = file(&mut t, target, "mine.txt");
		finish(&mut t);
		assert_eq!(foreign_in_build(&t, target), [mine]);
	}

	#[test]
	fn pure_target_is_removed_whole_and_nested_triples_are_recognized() {
		let mut t = ArenaTree::with_capacity(64);
		let target = project(&mut t);
		let triple = dir(&mut t, target, "x86_64-pc-windows-msvc");
		profile(&mut t, triple, "debug");
		finish(&mut t);
		let out = analyze_cargo_output(&t, target);
		assert_eq!(out.profiles[0].label, "x86_64-pc-windows-msvc/debug");
		assert_eq!(out.removable_nodes(target), vec![target]);
	}

	#[test]
	fn target_without_any_cargo_profile_offers_nothing() {
		let mut t = ArenaTree::with_capacity(16);
		let target = project(&mut t);
		let data = dir(&mut t, target, "debug");
		file(&mut t, data, "notes.txt");
		finish(&mut t);
		let plan = analyze_rust_target_trim(&t, target, NOW, 7);
		assert_eq!(plan.full_clean_nodes, [] as [NodeId; 0]);
		assert_eq!(plan.full_clean_bytes, 0);
	}
}

//! The chosen language holds for the whole program, so this runs in a process of its own.

use std::collections::HashMap;
use std::path::Path;

use unstorage_core::lang::use_japanese;
use unstorage_core::{ArenaTree, ColdDataPolicy, DiscoveryOptions, NodeFlags, NodeId, discover_insights};
use unstorage_scan::{discover_system_storage_report, resolve_wsl_distro_for_vhdx, validate_wsl_guest_delete_path};

fn is_japanese(text: &str) -> bool {
	text.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}'))
}

#[test]
fn findings_and_reasons_speak_the_chosen_language() {
	const GIB: u64 = 1 << 30;
	let files = [
		"Users/me/app/target/debug/deps/lib.rlib",
		"Users/me/web/node_modules/a.js",
		"Users/me/AppData/Local/Temp/old.tmp",
		"Users/me/AppData/Local/CrashDumps/a.dmp",
		"Users/me/AppData/Local/NVIDIA/DXCache/a.bin",
		"Users/me/AppData/LocalLow/Game/Saves/a.sav",
		"Users/me/Downloads/setup.exe",
		"Users/me/Downloads/film.mp4",
		"Users/me/Documents/Game/Screenshots/a.png",
		"Users/me/.cargo/registry/src/a.crate",
		"Users/me/.rustup/toolchains/1.80/a.dll",
		"Users/me/.rustup/toolchains/1.81/a.dll",
		"Users/me/models/a.safetensors",
		"Users/me/env/conda-meta/a.json",
		"Users/me/run/exp-1/a.log",
		"Users/me/run/exp-2/a.log",
		"Users/me/run/exp-3/a.log",
		"Users/me/run/exp-4/a.log",
		"Users/me/run/exp-5/a.log",
		"Windows.old/a.bin",
		"Windows/SoftwareDistribution/Download/a.cab",
		"Windows/MEMORY.DMP",
		"ProgramData/Package Cache/a.msi",
		"$Recycle.Bin/S-1/a.bin",
		"hiberfil.sys",
	];
	let mut tree = ArenaTree::with_capacity(100);
	let root = tree.add_node(NodeId::NONE, "C:", 0, 0, 1_000, NodeFlags::IS_DIR);
	let mut known = HashMap::new();
	for file in files.into_iter().chain(["Users/me/app/Cargo.toml", "Users/me/web/package.json"]) {
		let mut at = root;
		let mut path = String::new();
		let parts: Vec<&str> = file.split('/').collect();
		for (i, part) in parts.iter().enumerate() {
			path.push_str(part);
			path.push('/');
			let is_file = i + 1 == parts.len();
			let (bytes, flags) = if is_file {
				(4 * GIB, NodeFlags::default())
			} else {
				(0, NodeFlags::IS_DIR)
			};
			at = *known
				.entry(path.clone())
				.or_insert_with(|| tree.add_node(at, part, bytes, bytes, 1_000, flags));
		}
	}
	tree.root_path = "C:/".to_owned();
	tree.rollup_subtree_sizes();
	tree.refine_semantic_categories(1_000_000_000, ColdDataPolicy::default());
	for japanese in [true, false] {
		use_japanese(japanese);
		let found = discover_insights(&tree, DiscoveryOptions::default());
		assert!(found.len() >= 15, "{}", found.len());
		for i in &found {
			for text in [&i.factual_title, &i.detection_recipe, &i.suggested_action] {
				let own_words = text.split(" (").next().unwrap();
				assert_eq!(is_japanese(own_words), japanese, "{text}");
			}
		}
		for reason in [
			validate_wsl_guest_delete_path("/etc/hosts").unwrap_err(),
			resolve_wsl_distro_for_vhdx(Path::new("nowhere.vhdx")).unwrap_err(),
		] {
			assert!(is_japanese(&reason) == japanese || cfg!(not(windows)), "{reason}");
		}
		for drive in discover_system_storage_report().entries {
			assert_eq!(
				is_japanese(drive.display_name().split(' ').next().unwrap()),
				japanese && !drive.display_name().starts_with("WSL2")
			);
		}
	}
}

//! Finds versions of crates in Cargo's `build` folder that no recent build uses any more.
//!
//! Every change of a dependency, a feature, or a setting makes Cargo build a crate again under a new name, and nobody
//! removes the version before it. Cargo's own notes (`build/<crate>/<version>/fingerprint`) say which versions each
//! one was built from. Whatever was built lately stays, together with everything it was built from; the rest is old.
//! Taking away a version that is still needed is harmless: Cargo builds that one again.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use unstorage_core::say;

use serde_json::Value;

/// Versions built within this time before the last build stay.
const RECENT: Duration = Duration::from_hours(24);
/// Notes are a few kilobytes. Anything larger is something else.
const MAX_NOTE_BYTES: u64 = 4 << 20;

struct Version {
	folder: PathBuf,
	own: Vec<u64>,
	built_from: Vec<u64>,
	/// `None` when the notes cannot be read, which keeps the version.
	built_at: Option<SystemTime>,
}

/// Folders of old versions below `build`, which must be the `build` folder of one profile such as `target/debug`.
///
/// # Errors
/// Returns a reason when this is not such a folder or its notes have an unknown form. Then nothing may be removed.
pub fn find_old_builds(build: &Path) -> Result<Vec<PathBuf>, String> {
	let in_profile = build
		.parent()
		.is_some_and(|p| p.join(".cargo-lock").is_file() || p.join(".cargo-build-lock").is_file());
	if !in_profile || build.file_name().is_none_or(|n| n != "build") {
		return Err(say!(
			"`{}` は Cargo の build フォルダーではありません",
			"`{}` is not a build folder of Cargo",
			build.display()
		));
	}
	let versions = read_versions(build).map_err(|e| say!("`{}` を読めません: {e}", "cannot read `{}`: {e}", build.display()))?;
	old_versions(&versions)
		.map(|old| old.into_iter().map(|i| versions[i].folder.clone()).collect())
		.ok_or_else(|| {
			say!(
				"Cargo の控えの形が分からないため、古い版を見分けられません",
				"the records of Cargo have an unknown form, so old versions cannot be told apart"
			)
		})
}

fn read_versions(build: &Path) -> std::io::Result<Vec<Version>> {
	let mut found = Vec::new();
	for package in folders(build)? {
		for folder in folders(&package)? {
			let hashed = folder
				.file_name()
				.and_then(|n| n.to_str())
				.is_some_and(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()));
			if hashed {
				found.push(read_version(folder));
			}
		}
	}
	Ok(found)
}

fn folders(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
	let mut all = Vec::new();
	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		if entry.file_type()?.is_dir() {
			all.push(entry.path());
		}
	}
	Ok(all)
}

fn read_version(folder: PathBuf) -> Version {
	let mut version = Version {
		folder,
		own: Vec::new(),
		built_from: Vec::new(),
		built_at: None,
	};
	let mut newest = SystemTime::UNIX_EPOCH;
	let notes = fs::read_dir(version.folder.join("fingerprint")).into_iter().flatten().flatten();
	for path in notes.map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
		let Some((own, from, at)) = read_note(&path) else {
			return version;
		};
		version.own.push(own);
		version.built_from.extend(from);
		newest = newest.max(at);
	}
	if !version.own.is_empty() {
		version.built_at = Some(newest);
	}
	version
}

/// `<unit>.json` lists what the unit was built from; `<unit>` next to it holds the unit's own fingerprint.
fn read_note(path: &Path) -> Option<(u64, Vec<u64>, SystemTime)> {
	let meta = fs::metadata(path).ok()?;
	if meta.len() > MAX_NOTE_BYTES {
		return None;
	}
	let own = fs::read_to_string(path.with_extension("")).ok()?;
	let own = u64::from_str_radix(own.trim(), 16)
		.ok()
		.filter(|_| own.trim().len() == 16)?
		.swap_bytes();
	let note: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
	let from = note
		.get("deps")?
		.as_array()?
		.iter()
		.map(|d| d.get(3)?.as_u64())
		.collect::<Option<_>>()?;
	Some((own, from, meta.modified().ok()?))
}

/// Indices of old versions, or `None` when the notes do not fit together.
fn old_versions(versions: &[Version]) -> Option<Vec<usize>> {
	let last_build = versions.iter().filter_map(|v| v.built_at).max()?;
	let recent = last_build.checked_sub(RECENT)?;
	let mut by_fingerprint: HashMap<u64, Vec<usize>> = HashMap::new();
	for (i, version) in versions.iter().enumerate() {
		for &own in &version.own {
			by_fingerprint.entry(own).or_default().push(i);
		}
	}
	// A few versions may be gone already. If most are missing, the numbers mean something else than expected.
	let links = versions.iter().flat_map(|v| &v.built_from);
	let (total, known) = links.fold((0_usize, 0_usize), |(total, known), from| {
		(total + 1, known + usize::from(by_fingerprint.contains_key(from)))
	});
	if known * 4 < total * 3 {
		return None;
	}
	let mut used: Vec<bool> = versions.iter().map(|v| v.built_at.is_none_or(|at| at >= recent)).collect();
	let mut open: Vec<usize> = (0..versions.len()).filter(|&i| used[i]).collect();
	while let Some(i) = open.pop() {
		for from in versions[i].built_from.iter().filter_map(|f| by_fingerprint.get(f)).flatten() {
			if !std::mem::replace(&mut used[*from], true) {
				open.push(*from);
			}
		}
	}
	Some((0..versions.len()).filter(|&i| !used[i]).collect())
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	pub(crate) struct Profile(pub PathBuf);

	impl Profile {
		pub(crate) fn new(tag: &str) -> Self {
			let root = crate::test_dir().join(format!("unstorage-old-builds-{tag}-{}", std::process::id()));
			let _ = fs::remove_dir_all(&root);
			fs::create_dir_all(root.join("target/debug/build")).unwrap();
			fs::write(root.join("target/debug/.cargo-lock"), "").unwrap();
			Self(root)
		}

		pub(crate) fn build(&self) -> PathBuf {
			self.0.join("target").join("debug").join("build")
		}

		/// One version with the fingerprint `own`, built `days` ago from the versions `from`.
		pub(crate) fn add(&self, name: &str, own: u64, days: u64, from: &[u64]) -> PathBuf {
			let folder = self.build().join(name).join(format!("{own:016x}"));
			fs::create_dir_all(folder.join("fingerprint")).unwrap();
			fs::create_dir_all(folder.join("out")).unwrap();
			fs::write(folder.join("out").join("lib.rlib"), vec![0; 1000]).unwrap();
			let deps: Vec<Value> = from.iter().map(|&f| serde_json::json!([1, "dep", false, f])).collect();
			let note = folder.join("fingerprint").join(format!("lib-{name}.json"));
			fs::write(&note, serde_json::json!({ "rustc": 1, "deps": deps }).to_string()).unwrap();
			fs::write(note.with_extension(""), format!("{:016x}", own.swap_bytes())).unwrap();
			let at = SystemTime::now() - Duration::from_secs(days * 86_400);
			fs::File::options().write(true).open(&note).unwrap().set_modified(at).unwrap();
			folder
		}
	}

	impl Drop for Profile {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	#[test]
	fn everything_a_recent_build_was_made_from_stays_however_old() {
		let p = Profile::new("graph");
		p.add("base", 1, 90, &[]);
		p.add("middle", 2, 60, &[1]);
		p.add("app", 3, 0, &[2]);
		// The app before the last update, and the version of `middle` only that one used.
		let old_middle = p.add("middle", 4, 60, &[1]);
		let old_app = p.add("app", 5, 5, &[4]);
		let mut old = find_old_builds(&p.build()).unwrap();
		old.sort();
		let mut expected = [old_middle, old_app];
		expected.sort();
		assert_eq!(old, expected);
	}

	#[test]
	fn anything_unclear_stays() {
		let p = Profile::new("unclear");
		p.add("app", 1, 0, &[]);
		let odd = p.add("odd", 2, 30, &[]);
		fs::write(odd.join("fingerprint/lib-odd.json"), "{ not json").unwrap();
		let empty = p.build().join("empty").join("00000000000000aa");
		fs::create_dir_all(&empty).unwrap();
		fs::create_dir_all(p.build().join("mine").join("photos")).unwrap();
		assert_eq!(find_old_builds(&p.build()).unwrap(), Vec::<PathBuf>::new());

		// Links that lead nowhere: the notes mean something else.
		p.add("new", 7, 0, &[100, 101, 102]);
		p.add("old", 8, 30, &[103]);
		assert!(find_old_builds(&p.build()).is_err());
	}

	#[test]
	fn only_the_build_folder_of_a_profile_qualifies() {
		let p = Profile::new("place");
		p.add("app", 1, 0, &[]);
		assert!(find_old_builds(&p.0.join("target/debug")).is_err());
		fs::remove_file(p.0.join("target/debug/.cargo-lock")).unwrap();
		assert!(find_old_builds(&p.build()).is_err());
	}
}

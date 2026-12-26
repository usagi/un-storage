//! Non-destructive Steam library manifest (`appmanifest_*.acf` / `libraryfolders.vdf`) advisor.
//!
//! Safety Principles:
//! - Never deletes or modifies Steam files directly; generates launcher handoff guidance (`steam://nav/games`).
//! - Strictly distinguishes `LastPlayed == 0` (**Installed / Unplayed Backlog — never nag to uninstall as "abandoned"!**)
//!   from `LastPlayed > 0` titles that have genuinely been dormant past `min_dormant_days`.

use std::fs;
use std::path::{Path, PathBuf};
use unstorage_core::pick;

/// Play-history status parsed from Steam's `appmanifest_<appid>.acf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamPlayState {
	/// `LastPlayed == 0`: installed or preloaded, never launched yet (backlog / upcoming play).
	InstalledNeverLaunched,
	/// Recently played within the active threshold.
	Active { days_since_played: u32 },
	/// Played in the past and untouched for `>= min_dormant_days`.
	Dormant { days_since_played: u32 },
}

/// Summary of a single installed Steam title read from `appmanifest_<appid>.acf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamGameAdvice {
	pub app_id: String,
	pub name: String,
	pub library_path: PathBuf,
	pub size_on_disk_bytes: u64,
	pub last_played_unix_secs: i64,
	pub state: SteamPlayState,
	pub detection_recipe: &'static str,
}

/// Discovers installed Steam libraries on the machine (checking standard Windows & Linux Steam roots + `libraryfolders.vdf`)
/// and returns game-level storage summaries.
#[must_use]
pub fn discover_steam_games(now_unix_secs: i64, min_dormant_days: u32) -> Vec<SteamGameAdvice> {
	let mut steamapps_dirs = Vec::new();
	for root in candidate_steam_roots() {
		let primary = root.join("steamapps");
		if primary.is_dir() {
			let vdf = primary.join("libraryfolders.vdf");
			if let Ok(vdf_text) = fs::read_to_string(&vdf) {
				for extra in parse_library_folders_vdf(&vdf_text) {
					let extra_apps = extra.join("steamapps");
					if extra_apps.is_dir() && !steamapps_dirs.contains(&extra_apps) {
						steamapps_dirs.push(extra_apps);
					}
				}
			}
			if !steamapps_dirs.contains(&primary) {
				steamapps_dirs.push(primary);
			}
		}
	}

	let mut games = Vec::new();
	for dir in &steamapps_dirs {
		let Ok(entries) = fs::read_dir(dir) else {
			continue;
		};
		for entry in entries.flatten() {
			let fname = entry.file_name();
			let fname_str = fname.to_string_lossy();
			if fname_str.starts_with("appmanifest_")
				&& Path::new(fname_str.as_ref())
					.extension()
					.is_some_and(|ext| ext.eq_ignore_ascii_case("acf"))
				&& let Ok(text) = fs::read_to_string(entry.path())
				&& let Some(game) = parse_appmanifest_acf(&text, dir, now_unix_secs, min_dormant_days)
			{
				// Skip tiny redistributable runtimes (< 512 MiB)
				if game.size_on_disk_bytes >= 512 * 1024 * 1024 {
					games.push(game);
				}
			}
		}
	}

	games.sort_by_key(|g| std::cmp::Reverse(g.size_on_disk_bytes));
	games
}

/// Parses a single Valve `KeyValues` `appmanifest_<appid>.acf` text payload.
#[must_use]
pub fn parse_appmanifest_acf(acf_text: &str, steamapps_dir: &Path, now_unix_secs: i64, min_dormant_days: u32) -> Option<SteamGameAdvice> {
	let mut app_id = None;
	let mut name = None;
	let mut size_on_disk = None;
	let mut last_played = 0_i64;

	for line in acf_text.lines() {
		let Some((k, v)) = parse_kv_pair(line) else {
			continue;
		};
		match k {
			"appid" => app_id = Some(v.to_owned()),
			"name" => name = Some(v.to_owned()),
			"SizeOnDisk" => size_on_disk = v.parse::<u64>().ok(),
			"LastPlayed" => last_played = v.parse::<i64>().unwrap_or(0),
			_ => {}
		}
	}

	let app_id = app_id?;
	let name = name?;
	let size_on_disk_bytes = size_on_disk?;

	let state = if last_played <= 0 {
		SteamPlayState::InstalledNeverLaunched
	} else {
		let elapsed_secs = now_unix_secs.saturating_sub(last_played).max(0);
		let days = u32::try_from(elapsed_secs / 86_400).unwrap_or(u32::MAX);
		if days >= min_dormant_days {
			SteamPlayState::Dormant { days_since_played: days }
		} else {
			SteamPlayState::Active { days_since_played: days }
		}
	};

	Some(SteamGameAdvice {
		app_id,
		name,
		library_path: steamapps_dir.to_path_buf(),
		size_on_disk_bytes,
		last_played_unix_secs: last_played,
		state,
		detection_recipe: pick(
			"検出根拠: Steam 公式 appmanifest_*.acf の SizeOnDisk と LastPlayed 記録のみ（ゲームファイル変更なし）",
			"Found by: SizeOnDisk and LastPlayed in Steam's own appmanifest_*.acf (game files untouched)",
		),
	})
}

fn parse_library_folders_vdf(vdf_text: &str) -> Vec<PathBuf> {
	let mut paths = Vec::new();
	for line in vdf_text.lines() {
		if let Some((k, v)) = parse_kv_pair(line)
			&& k.eq_ignore_ascii_case("path")
		{
			let unescaped = v.replace(r"\\", r"\");
			paths.push(PathBuf::from(unescaped));
		}
	}
	paths
}

fn parse_kv_pair(line: &str) -> Option<(&str, &str)> {
	let trimmed = line.trim();
	if !trimmed.starts_with('"') {
		return None;
	}
	let key_tail = &trimmed[1..];
	let key_end = key_tail.find('"')?;
	let key = &key_tail[..key_end];
	let rest = key_tail[key_end + 1..].trim();
	if !rest.starts_with('"') {
		return None;
	}
	let val_tail = &rest[1..];
	let val_end = val_tail.find('"')?;
	let val = &val_tail[..val_end];
	Some((key, val))
}

fn candidate_steam_roots() -> Vec<PathBuf> {
	let mut roots = Vec::new();
	#[cfg(windows)]
	{
		roots.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
		roots.push(PathBuf::from(r"C:\Program Files\Steam"));
	}
	if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
		roots.push(xdg.join("Steam"));
	}
	if let Some(home) = std::env::var_os("HOME")
		.or_else(|| std::env::var_os("USERPROFILE"))
		.map(PathBuf::from)
	{
		roots.push(home.join(".local").join("share").join("Steam"));
		roots.push(home.join(".steam").join("steam"));
	}
	roots
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn distinguishes_unplayed_backlog_from_dormant_and_active_steam_games() {
		let now = 1_800_000_000_i64;
		let backlog_acf = r#"
"AppState"
{
	"appid"		"999001"
	"name"		"Upcoming Epic Game"
	"SizeOnDisk"		"120000000000"
	"LastPlayed"		"0"
}
"#;
		let dormant_acf = r#"
"AppState"
{
	"appid"		"999002"
	"name"		"Old Dormant Title"
	"SizeOnDisk"		"45000000000"
	"LastPlayed"		"1770000000"
}
"#;
		let backlog = parse_appmanifest_acf(backlog_acf, Path::new("R:/Steam/steamapps"), now, 180).unwrap();
		assert_eq!(backlog.state, SteamPlayState::InstalledNeverLaunched);

		let dormant = parse_appmanifest_acf(dormant_acf, Path::new("R:/Steam/steamapps"), now, 180).unwrap();
		assert!(matches!(dormant.state, SteamPlayState::Dormant { days_since_played } if days_since_played > 300));
	}
}

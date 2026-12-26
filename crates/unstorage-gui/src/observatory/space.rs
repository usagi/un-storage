//! Free space of each drive over time: one short line whenever the app looks at it, so that it can tell how long the
//! space lasts.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use unstorage_core::FreeSpace;

const KEPT_SECS: i64 = 120 * 86_400;
const KEPT_PER_VOLUME: usize = 1000;
/// Readings closer together say nothing new unless the free space changed noticeably.
const MIN_APART_SECS: i64 = 1800;

#[derive(Clone, Debug)]
pub(super) struct SpaceLog {
	path: PathBuf,
}

/// `C:` for anything on that drive, `/` for a whole Unix system. Other mounts cannot be told apart by their path.
pub(super) fn volume_of(root_path: &str) -> Option<String> {
	match root_path.as_bytes() {
		[letter, b':', ..] if letter.is_ascii_alphabetic() => Some(format!("{}:", char::from(letter.to_ascii_uppercase()))),
		b"/" => Some("/".to_owned()),
		_ => None,
	}
}

impl SpaceLog {
	pub(super) fn for_user() -> Option<Self> {
		super::persistence::app_data_dir().map(|d| Self::at(d.join("free-space.tsv")))
	}

	pub(super) const fn at(path: PathBuf) -> Self {
		Self { path }
	}

	/// Adds what is known now and returns everything known about `volume`, oldest first.
	pub(super) fn note(&self, volume: &str, total_bytes: u64, readings: &[FreeSpace]) -> Vec<FreeSpace> {
		let mut lines = self.load();
		let mut own: Vec<FreeSpace> = lines.iter().filter(|(v, _)| v == volume).map(|(_, r)| *r).collect();
		let before = own.clone();
		for &reading in readings.iter().filter(|r| r.at_unix_secs > 0) {
			let at = own.partition_point(|r| r.at_unix_secs <= reading.at_unix_secs);
			let known = own[..at].last().into_iter().chain(own.get(at)).any(|r| {
				(r.at_unix_secs - reading.at_unix_secs).abs() < MIN_APART_SECS
					&& r.free_bytes.abs_diff(reading.free_bytes) <= total_bytes / 400
			});
			if !known {
				own.insert(at, reading);
			}
		}
		let newest = own.last().map_or(0, |r| r.at_unix_secs);
		own.retain(|r| r.at_unix_secs >= newest - KEPT_SECS);
		own.drain(..own.len().saturating_sub(KEPT_PER_VOLUME));
		if own != before {
			lines.retain(|(v, _)| v != volume);
			lines.extend(own.iter().map(|r| (volume.to_owned(), *r)));
			// Without the log the app only stays silent about the future.
			let _ = self.save(&lines);
		}
		own
	}

	fn load(&self) -> Vec<(String, FreeSpace)> {
		let text = fs::read_to_string(&self.path).unwrap_or_default();
		text.lines()
			.filter_map(|line| {
				let mut parts = line.split('\t');
				let volume = parts.next()?.to_owned();
				let at_unix_secs = parts.next()?.parse().ok()?;
				let free_bytes = parts.next()?.parse().ok()?;
				Some((volume, FreeSpace { at_unix_secs, free_bytes }))
			})
			.collect()
	}

	fn save(&self, lines: &[(String, FreeSpace)]) -> std::io::Result<()> {
		let mut text = String::new();
		for (volume, r) in lines {
			let _ = writeln!(text, "{volume}\t{}\t{}", r.at_unix_secs, r.free_bytes);
		}
		fs::create_dir_all(self.path.parent().unwrap_or(Path::new(".")))?;
		let partial = self.path.with_extension("partial");
		fs::write(&partial, text)?;
		fs::rename(&partial, &self.path)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const GIB: u64 = 1 << 30;
	const HOUR: i64 = 3600;

	const fn reading(hours: i64, free_gib: u64) -> FreeSpace {
		FreeSpace {
			at_unix_secs: 1_800_000_000 + hours * HOUR,
			free_bytes: free_gib * GIB,
		}
	}

	#[test]
	fn volumes_are_named_by_drive() {
		assert_eq!(volume_of("c:\\"), Some("C:".into()));
		assert_eq!(volume_of("D:/work"), Some("D:".into()));
		assert_eq!(volume_of("/"), Some("/".into()));
		for other in ["/home", "", "\\\\server\\share"] {
			assert_eq!(volume_of(other), None, "{other}");
		}
	}

	#[test]
	fn readings_survive_a_restart_stay_apart_and_never_repeat() {
		let dir = std::env::temp_dir().join(format!("unstorage-space-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		let log = SpaceLog::at(dir.join("free-space.tsv"));
		let total = 1000 * GIB;
		assert_eq!(log.note("C:", total, &[reading(0, 500)]), [reading(0, 500)]);
		assert_eq!(log.note("D:", total, &[reading(1, 70)]), [reading(1, 70)]);
		// The same moment again, and an older reading that arrives late from a record.
		let all = SpaceLog::at(dir.join("free-space.tsv")).note("C:", total, &[reading(0, 500), reading(-9, 600)]);
		assert_eq!(all, [reading(-9, 600), reading(0, 500)]);
		// A cleanup shows up at once although hardly any time passed.
		let mut cleaned = reading(0, 800);
		cleaned.at_unix_secs += 60;
		assert_eq!(log.note("C:", total, &[cleaned]).last(), Some(&cleaned));
		assert_eq!(log.note("C:", total, &[reading(24 * 121, 10)]), [reading(24 * 121, 10)]);
		assert_eq!(log.note("D:", total, &[]), [reading(1, 70)]);
		let _ = fs::remove_dir_all(&dir);
	}
}

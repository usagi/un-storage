//! User-selected boundaries apply to paths, including new files created at those paths.
use std::{
	env, fs,
	io::{self, Write},
	path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
	ReadOnly,
	MoveOnly,
}

#[derive(Clone, Debug, Default)]
pub struct Protection {
	paths: Vec<(PathBuf, Rule)>,
	error: Option<String>,
}

fn location() -> io::Result<PathBuf> {
	#[cfg(windows)]
	let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
	#[cfg(not(windows))]
	let base = env::var_os("XDG_CONFIG_HOME")
		.map(PathBuf::from)
		.or_else(|| env::var_os("HOME").map(|v| PathBuf::from(v).join(".config")));
	Ok(base
		.filter(|p| p.is_absolute())
		.ok_or_else(|| io::Error::other("Configuration directory unavailable"))?
		.join("UNStorage/protection.json"))
}
fn key(p: &Path) -> PathBuf {
	#[cfg(windows)]
	{
		let raw = p.to_string_lossy().replace('/', "\\").to_lowercase();
		if let Some(unc) = raw.strip_prefix(r"\\?\unc\") {
			return PathBuf::from(format!(r"\\{unc}"));
		}
		PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(&raw))
	}
	#[cfg(not(windows))]
	p.to_path_buf()
}
fn valid(p: &Path) -> bool {
	p.is_absolute() && p.to_str().is_some() && !p.components().any(|c| c == Component::ParentDir)
}
impl Protection {
	#[must_use]
	pub fn load() -> Self {
		location().and_then(|p| Self::read(&p)).unwrap_or_else(|e| Self {
			paths: vec![],
			error: Some(e.to_string()),
		})
	}
	fn read(file: &Path) -> io::Result<Self> {
		let data = match fs::read(file) {
			Ok(b) => b,
			Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
			Err(e) => return Err(e),
		};
		let rows: Vec<(PathBuf, bool)> = serde_json::from_slice(&data)?;
		let mut s = Self::default();
		for (p, moving) in rows {
			if !valid(&p) || s.exact(&p).is_some() {
				return Err(io::ErrorKind::InvalidData.into());
			}
			s.paths.push((key(&p), if moving { Rule::MoveOnly } else { Rule::ReadOnly }));
		}
		Ok(s)
	}
	#[must_use]
	pub fn entries(&self) -> &[(PathBuf, Rule)] {
		&self.paths
	}
	#[must_use]
	pub fn inherited(&self, p: &Path) -> Option<&(PathBuf, Rule)> {
		let k = key(p);
		self.paths
			.iter()
			.filter(|(path, _)| k.starts_with(path))
			.max_by_key(|(path, r)| (*r == Rule::ReadOnly, path.components().count()))
	}
	#[must_use]
	pub fn exact(&self, p: &Path) -> Option<Rule> {
		let k = key(p);
		self.paths.iter().find_map(|(path, r)| (*path == k).then_some(*r))
	}
	#[must_use]
	pub fn blocks(&self, p: &Path, moving: bool) -> bool {
		if self.error.is_some() {
			return true;
		}
		if self.paths.is_empty() {
			return false;
		}
		let k = key(p);
		self.paths
			.iter()
			.any(|(path, r)| (!moving || *r == Rule::ReadOnly) && (k.starts_with(path) || path.starts_with(&k)))
	}
	#[must_use]
	pub fn active(&self) -> bool {
		self.error.is_some() || !self.paths.is_empty()
	}
	#[must_use]
	pub fn error(&self) -> Option<&str> {
		self.error.as_deref()
	}
	/// # Errors
	/// Rejects an ambiguous path or concurrent change. Never replace unreadable rules.
	pub fn set(p: &Path, previous: Option<Rule>, next: Option<Rule>) -> io::Result<Self> {
		Self::update(&location()?, p, previous, next)
	}
	fn update(file: &Path, p: &Path, previous: Option<Rule>, next: Option<Rule>) -> io::Result<Self> {
		if !valid(p) {
			return Err(io::ErrorKind::InvalidInput.into());
		}
		fs::create_dir_all(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
		let lock = fs::File::options()
			.create(true)
			.truncate(false)
			.write(true)
			.open(file.with_extension("lock"))?;
		lock.try_lock()?;
		let mut current = Self::read(file)?;
		if current.exact(p) != previous {
			return Err(io::Error::other("Protection changed. Refresh the scan."));
		}
		let k = key(p);
		current.paths.retain(|(path, _)| *path != k);
		if let Some(rule) = next {
			current.paths.push((k, rule));
		}
		let rows: Vec<_> = current.paths.iter().map(|(p, r)| (p, *r == Rule::MoveOnly)).collect();
		let data = serde_json::to_vec(&rows)?;
		let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
		let mut f = fs::File::options().create_new(true).write(true).open(&tmp)?;
		let result = f.write_all(&data).and_then(|()| f.sync_all());
		drop(f);
		if let Err(e) = result.and_then(|()| fs::rename(&tmp, file)) {
			let _ = fs::remove_file(tmp);
			return Err(e);
		}
		Ok(current)
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn nested_protection_round_trip() {
		let dir = env::temp_dir().join(format!(
			"storage-policy-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap()
				.as_nanos()
		));
		let file = dir.join("policy.json");
		let photos = dir.join("写真");
		let raw = photos.join("raw");
		let moves = Some(Rule::MoveOnly);
		let locked = Some(Rule::ReadOnly);
		let rules = Protection::update(&file, &photos, None, moves).unwrap();
		assert!(rules.blocks(&raw, false) && !rules.blocks(&raw, true));
		let rules = Protection::update(&file, &raw, None, locked).unwrap();
		assert_eq!(rules.inherited(&raw.join("future")).map(|(_, r)| *r), locked);
		assert!(rules.blocks(&photos, true) && rules.blocks(&raw.join("future"), true));
		assert!(!rules.blocks(&dir.join("写真2"), false));
		assert!(Protection::update(&file, &raw, None, None).is_err());
		let rules = Protection::update(&file, &raw, locked, None).unwrap();
		assert!(!rules.blocks(&photos, true) && rules.blocks(&photos, false));
		fs::write(&file, b"bad").unwrap();
		assert!(Protection::update(&file, &photos, moves, None).is_err());
		assert_eq!(fs::read(&file).unwrap(), b"bad");
		fs::remove_dir_all(dir).unwrap();
	}
}

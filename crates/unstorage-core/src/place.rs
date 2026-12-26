//! Folders that hold a user's or the system's things as a whole and never go in one piece.
//!
//! The answer comes from the real path, so it is the same whether the scan began at the drive, at `Users`, or deeper.

/// Names along `path` without drive decoration such as `\\?\`.
pub(crate) fn parts(path: &str) -> Vec<&str> {
	path.split(['/', '\\']).filter(|p| !matches!(*p, "" | "?" | ".")).collect()
}

/// Whether `path` is a drive, a system folder, a user's home, or one of the folders every home is made of.
#[must_use]
pub fn is_fixed_place(path: &str) -> bool {
	let lower = path.to_lowercase();
	let all = parts(&lower);
	let below = match all.first() {
		Some(drive) if drive.ends_with(':') => &all[1..],
		_ if path.starts_with('/') => &all[..],
		_ => return false,
	};
	match *below {
		[] | ["users" | "home", _] => true,
		[top] => matches!(
			top,
			"users"
				| "windows"
				| "program files"
				| "program files (x86)"
				| "programdata"
				| "perflogs"
				| "documents and settings"
				| "config.msi"
				| "home"
				| "root"
				| "usr"
				| "var"
				| "etc"
				| "opt"
				| "lib"
				| "lib64"
				| "bin"
				| "sbin"
		),
		["users" | "home", _, name] => {
			matches!(
				name,
				"appdata" | "desktop" | "documents" | "pictures" | "music" | "videos" | ".config" | ".local"
			) || name == "onedrive"
				|| name.starts_with("onedrive -")
		}
		["users" | "home", _, "appdata", name] => matches!(name, "local" | "roaming" | "locallow"),
		["users" | "home", _, ".local", name] => name == "share",
		["users" | "home", _, drive, name] if drive.starts_with("onedrive") => {
			matches!(name, "desktop" | "documents" | "pictures")
		}
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn homes_and_their_pillars_are_fixed_and_what_lies_in_them_is_not() {
		for fixed in [
			"C:/",
			r"C:\Users",
			r"\\?\C:\Users\someone",
			"C:/Users/someone/Documents",
			"D:/Users/someone/AppData/Local",
			"C:/Users/someone/OneDrive/Desktop",
			"/",
			"/home/someone",
			"/home/someone/.local/share",
		] {
			assert!(is_fixed_place(fixed), "{fixed}");
		}
		for free in [
			"C:/work",
			"C:/Users/someone/Documents/old",
			"C:/Users/someone/AppData/Local/app",
			"C:/work/Documents",
			"/srv/data",
			"someone/Documents",
		] {
			assert!(!is_fixed_place(free), "{free}");
		}
	}
}

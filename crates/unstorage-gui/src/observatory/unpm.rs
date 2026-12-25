//! `UNPackageManager` (`UNPM`) runtime bridge and `.unpm-transaction` startup guard
//! (`100% #![forbid(unsafe_code)]`), plus cross-platform OS File Manager & URL launcher helpers.

use std::{io::ErrorKind, path::Path, process::Command};

use super::i18n::{self, Msg};

/// Product ID registered in `unpm-catalog.toml`.
pub const PRODUCT_ID: &str = "un-storage";

/// Per U.N. Series `RELEASE.md`, aborts startup before writing user settings or opening devices
/// when an interrupted Windows update marker (`.unpm-transaction`) is present next to the executable.
///
/// # Errors
/// Returns an error notice when `.unpm-transaction` exists or cannot be confirmed absent.
pub fn verify_startup_transaction_clean() -> Result<(), String> {
	#[cfg(windows)]
	{
		if let Ok(exe) = std::env::current_exe()
			&& let Some(dir) = exe.parent()
		{
			let marker = dir.join(".unpm-transaction");
			match marker.symlink_metadata() {
				Err(e) if e.kind() == ErrorKind::NotFound => {}
				Ok(_) | Err(_) => return Err(i18n::msg(Msg::UnpmInterrupted).to_owned()),
			}
		}
	}
	Ok(())
}

/// Probes whether a verified bundled `un-packagemanager` + `un-package.json` resides alongside this binary.
#[must_use]
pub fn has_bundled_manager() -> bool {
	un_packagemanager::bundled(PRODUCT_ID, false).unwrap_or(false)
}

/// Verifies SHA-256 and launches the bundled `un-packagemanager` interactive updater.
///
/// # Errors
/// Returns an error if `UNPackageManager` is not bundled or fails SHA-256 verification.
pub fn launch_bundled_manager() -> Result<String, String> {
	match un_packagemanager::bundled(PRODUCT_ID, true) {
		Ok(true) => Ok(i18n::msg(Msg::UnpmLaunched).to_owned()),
		Ok(false) => Err("UNPackageManager is not bundled in this standalone directory.".to_owned()),
		Err(e) => Err(format!("UNPM error: {e}")),
	}
}

/// Opens the OS File Manager (Windows Explorer with `/select,` or `xdg-open` on parent directory on GNU/Linux).
///
/// # Errors
/// Returns an error if `target_path` is a guest virtual path, does not exist on disk, or process launch fails.
pub fn reveal_in_file_manager(target_path: &str) -> Result<(), String> {
	if target_path.contains("::/") {
		return Err(if i18n::is_ja() {
			"仮想ディスク (.vhdx) 内部のパスはホストのファイラーで直接開けません".to_owned()
		} else {
			"Guest path inside .vhdx cannot be opened directly in host file manager.".to_owned()
		});
	}
	let path = Path::new(target_path);
	if !path.exists() {
		return Err(format!("Path not found on disk: {target_path}"));
	}

	#[cfg(windows)]
	{
		let win_path = target_path.replace('/', "\\");
		Command::new("explorer")
			.arg(format!("/select,{win_path}"))
			.spawn()
			.map_err(|e| e.to_string())?;
		Ok(())
	}
	#[cfg(not(windows))]
	{
		let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
		Command::new("xdg-open").arg(dir).spawn().map_err(|e| e.to_string())?;
		Ok(())
	}
}

/// Opens an official launcher URI (such as `steam://nav/games`) via the OS handler without shell interpolation.
///
/// # Errors
/// Returns an error if the URI scheme is unapproved or OS handler spawn fails.
pub fn open_external_uri(uri: &str) -> Result<(), String> {
	if !uri.starts_with("steam://") && uri != "ms-settings:storagesense" {
		return Err("Refusing unapproved external URI scheme.".to_owned());
	}
	#[cfg(windows)]
	{
		Command::new("explorer").arg(uri).spawn().map_err(|e| e.to_string())?;
		Ok(())
	}
	#[cfg(not(windows))]
	{
		Command::new("xdg-open").arg(uri).spawn().map_err(|e| e.to_string())?;
		Ok(())
	}
}

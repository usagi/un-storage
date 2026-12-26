//! Unified **U.N. Storage** native desktop Observatory & Cleanup Workbench (`UNUIT` + `JA/EN` i18n + `UNPM`).

mod capabilities;
pub mod i18n;
mod persistence;
mod records;
mod space;
mod survey;
pub mod unpm;

use std::ffi::OsString;

/// Launches the unified desktop workbench using `std::env::args_os().skip(1)`.
///
/// # Errors
/// Returns a user-facing error message if an interrupted `.unpm-transaction` requires recovery
/// or if window/font initialization fails.
pub fn run_from_env() -> Result<(), String> {
	run_from_args(std::env::args_os().skip(1))
}

/// Launches the unified desktop workbench from an explicit argument iterator.
/// Supports optional `--survey` (preserved as a compatibility alias), `--proposals <path.json>`,
/// and `[snapshot_or_dir] [earlier_snapshot.unsnap]`.
///
/// # Errors
/// Returns a user-facing error message if `.unpm-transaction` blocks startup or window creation fails.
pub fn run_from_args<I: IntoIterator<Item = OsString>>(args: I) -> Result<(), String> {
	i18n::init();
	unpm::verify_startup_transaction_clean()?;
	let collected: Vec<OsString> = args.into_iter().collect();
	survey::run_with_args(&collected).map_err(|e| e.to_string())
}

//! Standalone binary entry point for `observatory` (delegates to the unified `unstorage_gui::observatory` workbench).

#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> Result<(), Box<dyn std::error::Error>> {
	unstorage_gui::observatory::run_from_env().map_err(std::convert::Into::into)
}

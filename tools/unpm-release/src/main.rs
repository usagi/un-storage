//! Offline `UNPackageManager` (`UNPM`) release packager using `unpm-build` 2.1.1.
//!
//! Kept outside the main workspace so `unpm-build` packaging dependencies never enter
//! the application `Cargo.lock`.
//!
//! Usage:
//! - Windows x64 ZIP:
//!   `cargo run --manifest-path tools/unpm-release/Cargo.toml -- windows <stage_dir> <out_dir> <manager_exe> <manager_sha256> <manager_version> <product_version>`
//!   When publishing a Windows release ZIP, merge/append the `UNPM-NOTICES.md` corresponding to the bundled
//!   `un-packagemanager.exe` version into the staged `THIRD_PARTY_NOTICES.md` per `RELEASE.md`.
//! - GNU/Linux `x86_64` tar.gz:
//!   `cargo run --manifest-path tools/unpm-release/Cargo.toml -- linux <stage_dir> <out_dir> <product_version>`

use std::path::PathBuf;
use unpm_build::{LinuxPackage, Manager, Package};

const PRODUCT_ID: &str = "un-storage";
const REPOSITORY: &str = "usagi/un-storage";
const WINDOWS_FILES: &[&str] = &[
	"unstorage.exe",
	"unstorage.com",
	"LICENSE",
	"LICENSE.unuit",
	"THIRD_PARTY_NOTICES.md",
	"README.md",
	"README.ja.md",
];
const LINUX_FILES: &[&str] = &[
	"unstorage",
	"LICENSE",
	"LICENSE.unuit",
	"THIRD_PARTY_NOTICES.md",
	"README.md",
	"README.ja.md",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut args = std::env::args().skip(1);
	let platform = args.next().ok_or("expected platform: `windows` or `linux`")?;

	match platform.as_str() {
		"windows" => {
			let stage = PathBuf::from(args.next().ok_or("expected staging directory")?);
			let out = PathBuf::from(args.next().ok_or("expected output directory")?);
			let exe = PathBuf::from(args.next().ok_or("expected manager executable path")?);
			let sha = args.next().ok_or("expected pinned manager SHA-256")?;
			let manager_version = args.next().ok_or("expected manager version")?.parse()?;
			let version = args.next().ok_or("expected product version")?.parse()?;
			if args.next().is_some() {
				return Err("unexpected extra argument after product version".into());
			}
			let pkg = Package {
				id: PRODUCT_ID,
				repository: REPOSITORY,
				target: "x86_64-pc-windows-msvc",
				version,
				manager: Manager {
					exe: &exe,
					version: manager_version,
					sha256: &sha,
				},
				files: WINDOWS_FILES,
			};
			let asset = pkg.build(&stage, &out)?;
			println!("{} {} {}", asset.tag, asset.path.display(), asset.sha256);
		}
		"linux" => {
			let stage = PathBuf::from(args.next().ok_or("expected staging directory")?);
			let out = PathBuf::from(args.next().ok_or("expected output directory")?);
			let version = args.next().ok_or("expected product version")?.parse()?;
			if args.next().is_some() {
				return Err("unexpected extra argument after product version".into());
			}
			let pkg = LinuxPackage {
				id: PRODUCT_ID,
				version,
				files: LINUX_FILES,
				executables: &["unstorage"],
			};
			let asset = pkg.build(&stage, &out)?;
			pkg.verify(&asset.path)?;
			println!("{} {} {}", asset.tag, asset.path.display(), asset.sha256);
		}
		other => return Err(format!("unsupported platform `{other}` (expected `windows` or `linux`)").into()),
	}
	Ok(())
}

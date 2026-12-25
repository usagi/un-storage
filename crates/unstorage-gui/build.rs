//! Embeds `assets/un-storage.ico` into `observatory.exe` on Windows MSVC targets when `observatory` is enabled.

use std::{env, path::PathBuf, process::Command};

fn main() {
	let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
	let ico_path = manifest_dir.join("../../assets/un-storage.ico");
	println!("cargo:rerun-if-changed={}", ico_path.display());
	println!("cargo:rerun-if-env-changed=RC");

	if env::var_os("CARGO_FEATURE_OBSERVATORY").is_none()
		|| env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-msvc")
		|| !ico_path.is_file()
	{
		return;
	}

	let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
	let script = out.join("observatory_icon.rc");
	let resource = out.join("observatory_icon.res");
	let ico_norm = ico_path.to_string_lossy().replace('\\', "/");
	std::fs::write(&script, format!("1 ICON \"{ico_norm}\"\r\n")).expect("write observatory_icon.rc");

	let rc = resolve_rc_exe();
	let status = Command::new(rc)
		.args(["/nologo", "/fo"])
		.arg(&resource)
		.arg(&script)
		.status()
		.expect("Windows SDK rc.exe required to compile EXE icon resource");
	assert!(status.success(), "rc.exe failed compiling un-storage.ico");
	println!("cargo:rustc-link-arg-bin=observatory={}", resource.display());
}

fn resolve_rc_exe() -> PathBuf {
	if let Some(explicit) = env::var_os("RC") {
		return PathBuf::from(explicit);
	}
	if let Some(base) = env::var_os("ProgramFiles(x86)") {
		let kits = PathBuf::from(base).join("Windows Kits/10/bin");
		if let Ok(dirs) = kits.read_dir()
			&& let Some(path) = dirs.flatten().map(|e| e.path().join("x64/rc.exe")).filter(|p| p.is_file()).max()
		{
			return path;
		}
	}
	PathBuf::from("rc.exe")
}

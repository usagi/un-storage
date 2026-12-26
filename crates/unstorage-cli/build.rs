//! Embeds `assets/un-storage.ico` and `VS_VERSION_INFO` metadata into `unstorage.exe`
//! on Windows MSVC targets using the Windows SDK `rc.exe`.

use std::{env, path::PathBuf, process::Command};

fn main() {
	let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
	let ico_path = manifest_dir.join("../../assets/un-storage.ico");
	println!("cargo:rerun-if-changed={}", ico_path.display());
	println!("cargo:rerun-if-env-changed=RC");

	if env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-msvc") || !ico_path.is_file() {
		return;
	}

	let ver = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
	let maj = env::var("CARGO_PKG_VERSION_MAJOR").expect("CARGO_PKG_VERSION_MAJOR");
	let min = env::var("CARGO_PKG_VERSION_MINOR").expect("CARGO_PKG_VERSION_MINOR");
	let pat = env::var("CARGO_PKG_VERSION_PATCH").expect("CARGO_PKG_VERSION_PATCH");
	let ver_quad_comma = format!("{maj},{min},{pat},0");
	let ver_quad_dot = format!("{maj}.{min}.{pat}.0");

	let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
	let script = out.join("unstorage_icon.rc");
	let resource = out.join("unstorage_icon.res");
	let ico_norm = ico_path.to_string_lossy().replace('\\', "/");
	let rc_body = format!(
		"1 ICON \"{ico_norm}\"\r\n\
		1 VERSIONINFO\r\n\
		FILEVERSION {ver_quad_comma}\r\n\
		PRODUCTVERSION {ver_quad_comma}\r\n\
		FILEFLAGSMASK 0x3fL\r\n\
		FILEFLAGS 0x0L\r\n\
		FILEOS 0x40004L\r\n\
		FILETYPE 0x1L\r\n\
		FILESUBTYPE 0x0L\r\n\
		BEGIN\r\n\
		  BLOCK \"StringFileInfo\"\r\n\
		  BEGIN\r\n\
		    BLOCK \"040904B0\"\r\n\
		    BEGIN\r\n\
		      VALUE \"CompanyName\", \"USAGI.NETWORK\\0\"\r\n\
		      VALUE \"FileDescription\", \"U.N. Storage — Disk Cleanup & Space Analyzer\\0\"\r\n\
		      VALUE \"FileVersion\", \"{ver_quad_dot}\\0\"\r\n\
		      VALUE \"InternalName\", \"unstorage\\0\"\r\n\
		      VALUE \"LegalCopyright\", \"Copyright (c) 2026 USAGI.NETWORK / Usagi Ito\\0\"\r\n\
		      VALUE \"OriginalFilename\", \"unstorage.exe\\0\"\r\n\
		      VALUE \"ProductName\", \"U.N. Storage\\0\"\r\n\
		      VALUE \"ProductVersion\", \"{ver}\\0\"\r\n\
		    END\r\n\
		  END\r\n\
		  BLOCK \"VarFileInfo\"\r\n\
		  BEGIN\r\n\
		    VALUE \"Translation\", 0x0409, 1200\r\n\
		  END\r\n\
		END\r\n"
	);
	std::fs::write(&script, rc_body).expect("write unstorage_icon.rc");

	let rc = resolve_rc_exe();
	let status = Command::new(rc)
		.args(["/nologo", "/fo"])
		.arg(&resource)
		.arg(&script)
		.status()
		.expect("Windows SDK rc.exe required to compile EXE resource");
	assert!(status.success(), "rc.exe failed compiling unstorage resource");
	println!("cargo:rustc-link-arg-bin=unstorage={}", resource.display());
	if env::var_os("CARGO_FEATURE_CONSOLE").is_some() {
		println!("cargo:rustc-link-arg-bin=unstorage-console={}", resource.display());
	}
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

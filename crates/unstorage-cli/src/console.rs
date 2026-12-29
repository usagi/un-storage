//! `unstorage.com`: lets terminals wait for `unstorage.exe`.
//!
//! The app is built without a console so that it opens no black window. Shells therefore start it and go on at once.
//! `unstorage` typed into a terminal finds the `.com` file first; it runs the app next to it, passes the output on,
//! and ends with the same exit code. Commands that open the window return right away.

use std::env;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

/// Set for the app: standard input ends together with this program.
const LIFELINE: &str = "UNSTORAGE_LIFELINE";
const COMMANDS: [&str; 15] = [
	"scan",
	"volumes",
	"vhdx",
	"inspect",
	"ecosystem",
	"diff",
	"export",
	"suggest",
	"plan",
	"custody",
	"mcp",
	"mcp-tools",
	"layout-check",
	"version",
	"help",
];

fn opens_window(first: Option<&OsStr>) -> bool {
	let Some(first) = first else {
		return true;
	};
	first
		.to_str()
		.is_some_and(|a| matches!(a, "gui" | "--survey" | "--overview" | "--candidates" | "--proposals"))
		|| !first.to_str().is_some_and(|a| COMMANDS.contains(&a)) && Path::new(first).exists()
}

/// Copies as it arrives, so that progress shows up in time.
fn pass_on(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
	let mut buffer = [0; 8192];
	loop {
		let n = from.read(&mut buffer)?;
		if n == 0 {
			return Ok(());
		}
		to.write_all(&buffer[..n])?;
		to.flush()?;
	}
}

fn application_path(launcher: &Path) -> io::Result<std::path::PathBuf> {
	if !launcher.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("com")) {
		return Err(io::Error::new(
			io::ErrorKind::InvalidInput,
			"Install the launcher as unstorage.com next to unstorage.exe",
		));
	}
	Ok(launcher.with_extension("exe"))
}

fn run() -> io::Result<u8> {
	let app = application_path(&env::current_exe()?)?;
	let args: Vec<_> = env::args_os().skip(1).collect();
	let mut command = Command::new(&app);
	command.args(&args);
	let started = |c: &mut Command| c.spawn().map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", app.display())));
	if opens_window(args.first().map(AsRef::as_ref)) {
		command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
		started(&mut command)?;
		return Ok(0);
	}
	command.stdout(Stdio::piped()).stderr(Stdio::piped());
	// The MCP server talks over standard input. For everything else its end tells the app that nobody waits any more,
	// for example after Ctrl+C.
	if args.first().is_some_and(|a| a == "mcp") {
		command.stdin(Stdio::inherit());
	} else {
		command.stdin(Stdio::piped()).env(LIFELINE, "1");
	}
	let mut child = started(&mut command)?;
	let (out, err) = (child.stdout.take(), child.stderr.take());
	let lifeline = child.stdin.take();
	std::thread::scope(|s| {
		s.spawn(|| err.map(|from| pass_on(from, io::stderr())));
		// A closed reader, such as `| head`, ends the app through its closed pipe.
		out.map(|from| pass_on(from, io::stdout()));
	});
	let status = child.wait()?;
	drop(lifeline);
	Ok(status.code().map_or(1, |c| u8::try_from(c).unwrap_or(1)))
}

fn main() -> ExitCode {
	match run() {
		Ok(code) => ExitCode::from(code),
		Err(e) => {
			eprintln!("{e}");
			ExitCode::FAILURE
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn launcher_never_starts_its_own_executable() {
		for name in ["unstorage-console.exe", "unstorage.EXE", "unstorage-console"] {
			assert!(application_path(Path::new(name)).is_err());
		}
		assert_eq!(
			application_path(Path::new("bin/unstorage.COM")).unwrap(),
			Path::new("bin/unstorage.exe")
		);
	}

	#[test]
	fn only_the_window_is_not_waited_for() {
		let here = env::current_dir().unwrap();
		for window in [None, Some("gui"), Some("--survey"), here.to_str()] {
			assert!(opens_window(window.map(OsStr::new)), "{window:?}");
		}
		for wait in ["scan", "mcp", "--help", "-V", "no-such-command-or-folder"] {
			assert!(!opens_window(Some(OsStr::new(wait))), "{wait}");
		}
	}
}

//! Runs the file table scan, asking for administrator approval when the app does not have it.
//!
//! The approved copy of this program does one thing: it reads the table of the given drive and sends the finished tree
//! back over a loopback connection. It writes no file, so approval cannot be turned into changes on disk, and it stops
//! as soon as the connection closes.

use std::ffi::OsStr;
use std::io::{self, BufWriter, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use unstorage_core::{ArenaTree, ColdDataPolicy, load_unsnap, save_unsnap};

use crate::{FileTableUse, ScanProgress, ScanStage, current_unix_secs, mft};

/// First argument of the approved copy.
pub const FILE_TABLE_COMMAND: &str = "file-table";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const KEY_LEN: usize = 32;
const TICK: Duration = Duration::from_millis(100);
/// Time from approval until the approved copy must have connected.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// Windows writes changes to the table with a delay. Whatever changed within this time counts as changed since the scan.
const WRITE_DELAY_SECS: i64 = 60;

/// Exit code of the launcher; must match its script.
const NOT_NTFS: i32 = 2;

const PROGRESS: u8 = b'P';
const TREE: u8 = b'T';
const FAILED: u8 = b'E';

/// Drive letter when `root` is a whole drive such as `C:\`.
pub(crate) fn drive_letter(root: &str) -> Option<char> {
	match root.as_bytes() {
		[letter, b':'] | [letter, b':', b'\\' | b'/'] if letter.is_ascii_alphabetic() => Some(char::from(letter.to_ascii_uppercase())),
		_ => None,
	}
}

fn scan_here(letter: char, cold_policy: ColdDataPolicy, progress: &ScanProgress) -> io::Result<ArenaTree> {
	let volume = mft::Drive::open(letter)?;
	progress.set_stage(ScanStage::ReadingFileTable);
	let scanned_at = current_unix_secs() - WRITE_DELAY_SECS;
	mft::scan(&volume, &format!("{letter}:\\"), scanned_at, cold_policy, progress)
}

/// Scans a whole NTFS drive from its file table.
///
/// # Errors
/// Returns `Interrupted` on cancellation. Any other error means the caller should walk the directories instead.
pub(crate) fn scan(letter: char, usage: FileTableUse, cold_policy: ColdDataPolicy, progress: &ScanProgress) -> io::Result<ArenaTree> {
	match scan_here(letter, cold_policy, progress) {
		Err(e) if e.kind() == io::ErrorKind::PermissionDenied => match usage {
			FileTableUse::AskForApproval | FileTableUse::Require => progress.set_stage(ScanStage::WaitingForApproval),
			FileTableUse::WithoutAsking if elevates_silently() => progress.set_stage(ScanStage::ReadingFileTable),
			_ => return Err(e),
		},
		done => return done,
	}
	let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
	listener.set_nonblocking(true)?;
	let key = new_key();
	let mut launcher = launch(letter, listener.local_addr()?.port(), &key)?;
	let mut approved = None;
	loop {
		if progress.check().is_err() {
			let _ = launcher.kill();
			let _ = launcher.wait();
			return Err(io::ErrorKind::Interrupted.into());
		}
		match listener.accept() {
			Ok((stream, _)) => {
				if let Some(result) = receive(stream, &key, progress) {
					let _ = launcher.wait();
					return result;
				}
			}
			Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(TICK),
			Err(e) => return Err(e),
		}
		if let Some(status) = launcher.try_wait()? {
			match status.code() {
				Some(0) => {}
				Some(NOT_NTFS) => return Err(io::Error::new(io::ErrorKind::Unsupported, "not a local NTFS drive")),
				_ => {
					return Err(io::Error::new(
						io::ErrorKind::PermissionDenied,
						"administrator approval was not given",
					));
				}
			}
			if approved.get_or_insert_with(Instant::now).elapsed() > CONNECT_LIMIT {
				return Err(io::ErrorKind::TimedOut.into());
			}
		}
	}
}

/// Whether Windows grants this user administrator rights without showing anything. Any doubt counts as no.
fn elevates_silently() -> bool {
	const POLICY: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
	let run = |program: &str, args: &[&str]| {
		let system = std::env::var_os("SystemRoot")?;
		let out = Command::new(Path::new(&system).join("System32").join(program))
			.args(args)
			.creation_flags(CREATE_NO_WINDOW)
			.stdin(Stdio::null())
			.output()
			.ok()?;
		out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
	};
	run("reg.exe", &["query", POLICY]).is_some_and(|policy| grants_without_dialog(&policy))
		&& run("whoami.exe", &["/groups", "/fo", "csv", "/nh"]).is_some_and(|groups| groups.contains("\"S-1-5-32-544\""))
}

/// Reads the output of `reg query` for the approval settings. A missing value means the Windows default, which asks.
fn grants_without_dialog(policy: &str) -> bool {
	let value = |name: &str| {
		policy.lines().find_map(|line| {
			let mut parts = line.split_whitespace();
			(parts.next()? == name && parts.next()? == "REG_DWORD")
				.then(|| u32::from_str_radix(parts.next()?.trim_start_matches("0x"), 16).ok())
				.flatten()
		})
	};
	// Mode 2 is administrator protection, which asks no matter what the other setting says.
	value("ConsentPromptBehaviorAdmin") == Some(0) && value("TypeOfAdminApprovalMode") != Some(2)
}

fn launch(letter: char, port: u16, key: &str) -> io::Result<std::process::Child> {
	// The kind of drive is checked first, so that nobody is asked for an approval that cannot help.
	const SCRIPT: &str = "$ErrorActionPreference = 'Stop'
try { $d = [IO.DriveInfo]::new($env:UNSTORAGE_DRIVE); $ok = $d.DriveFormat -eq 'NTFS' -and $d.DriveType -in 'Fixed', 'Removable' } catch { $ok = $false }
if (-not $ok) { exit 2 }
try { Start-Process -FilePath $env:UNSTORAGE_EXE -ArgumentList $env:UNSTORAGE_ARGS -Verb RunAs -WindowStyle Hidden } catch { exit 1 }";
	let system = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
	Command::new(Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
		.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
		.env("UNSTORAGE_DRIVE", letter.to_string())
		.env("UNSTORAGE_EXE", std::env::current_exe()?)
		.env("UNSTORAGE_ARGS", format!("{FILE_TABLE_COMMAND} {letter} {port} {key}"))
		.creation_flags(CREATE_NO_WINDOW)
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()
}

/// Two randomly seeded hashes: enough to tell our own helper from a stray local connection.
fn new_key() -> String {
	use std::hash::{BuildHasher as _, RandomState};
	let part = || RandomState::new().hash_one((std::process::id(), Instant::now()));
	format!("{:016x}{:016x}", part(), part())
}

/// Blocks in short steps so that cancelling closes the connection, which stops the other side.
struct Patient<'a> {
	stream: TcpStream,
	progress: &'a ScanProgress,
}

impl Read for Patient<'_> {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		loop {
			self.progress.check()?;
			match self.stream.read(buf) {
				Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
				// Readers retry this kind on their own, which would hide it from the loop above.
				Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
				done => return done,
			}
		}
	}
}

/// Returns `None` when the connection does not come from the copy started here.
fn receive(stream: TcpStream, key: &str, progress: &ScanProgress) -> Option<io::Result<ArenaTree>> {
	stream.set_nonblocking(false).ok()?;
	stream.set_read_timeout(Some(TICK)).ok()?;
	let greeting_until = Instant::now() + Duration::from_secs(2);
	let mut input = Patient { stream, progress };
	let mut greeting = [0_u8; KEY_LEN];
	let mut got = 0;
	while got < KEY_LEN {
		match input.stream.read(&mut greeting[got..]) {
			Ok(0) => return None,
			Ok(n) => got += n,
			Err(_) if Instant::now() < greeting_until && progress.check().is_ok() => {}
			Err(_) => return None,
		}
	}
	(greeting == key.as_bytes()).then(|| {
		read_messages(&mut input, progress).map_err(|e| {
			if progress.check().is_err() {
				io::ErrorKind::Interrupted.into()
			} else {
				e
			}
		})
	})
}

fn read_messages(input: &mut Patient<'_>, progress: &ScanProgress) -> io::Result<ArenaTree> {
	progress.set_stage(ScanStage::ReadingFileTable);
	loop {
		let mut kind = [0_u8; 1];
		read_all(input, &mut kind)?;
		match kind[0] {
			PROGRESS => {
				let mut count = [0_u8; 8];
				read_all(input, &mut count)?;
				progress
					.entries
					.store(usize::try_from(u64::from_le_bytes(count)).unwrap_or(usize::MAX), Ordering::Relaxed);
			}
			TREE => {
				progress.assembling.store(true, Ordering::Relaxed);
				return load_unsnap(Uninterrupted(input)).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()));
			}
			_ => return Err(io::Error::other("the file table could not be read")),
		}
	}
}

/// `Read::read_exact` and `read_to_end` retry `Interrupted` forever, so cancellation has to look like another error.
struct Uninterrupted<'a, 'b>(&'a mut Patient<'b>);

impl Read for Uninterrupted<'_, '_> {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		self.0.read(buf).map_err(|e| {
			if e.kind() == io::ErrorKind::Interrupted {
				io::ErrorKind::ConnectionAborted.into()
			} else {
				e
			}
		})
	}
}

fn read_all(input: &mut Patient<'_>, buf: &mut [u8]) -> io::Result<()> {
	Uninterrupted(input).read_exact(buf)
}

/// Entry point of the approved copy: `file-table <drive letter> <port> <key>`.
///
/// # Errors
/// Returns an error for malformed arguments or when the connection is lost.
pub fn serve_file_table<S: AsRef<OsStr>>(args: &[S]) -> io::Result<()> {
	let text = |i: usize| args.get(i).and_then(|a| a.as_ref().to_str());
	let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
	let letter = text(0).and_then(|s| drive_letter(&format!("{s}:"))).ok_or_else(invalid)?;
	let port: u16 = text(1).and_then(|p| p.parse().ok()).ok_or_else(invalid)?;
	let key = text(2)
		.filter(|k| k.len() == KEY_LEN && k.bytes().all(|b| b.is_ascii_hexdigit()))
		.ok_or_else(invalid)?;
	let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
	let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
	send(stream, key, |progress| scan_here(letter, ColdDataPolicy::default(), progress))
}

fn send(stream: TcpStream, key: &str, scan: impl FnOnce(&ScanProgress) -> io::Result<ArenaTree> + Send) -> io::Result<()> {
	let mut out = BufWriter::with_capacity(256 * 1024, stream);
	out.write_all(key.as_bytes())?;
	out.flush()?;
	let progress = ScanProgress::default();
	let result = std::thread::scope(|scope| {
		let work = scope.spawn(|| scan(&progress));
		while !work.is_finished() {
			std::thread::sleep(TICK);
			let count = progress.entries.load(Ordering::Relaxed) as u64;
			let told = out
				.write_all(&[PROGRESS])
				.and_then(|()| out.write_all(&count.to_le_bytes()))
				.and_then(|()| out.flush());
			if told.is_err() {
				progress.cancelled.store(true, Ordering::Relaxed);
			}
		}
		work.join().unwrap_or_else(|_| Err(io::Error::other("scan failed")))
	});
	match result {
		Ok(tree) => {
			out.write_all(&[TREE])?;
			save_unsnap(&tree, &mut out).map_err(|e| io::Error::other(e.to_string()))?;
		}
		Err(_) => out.write_all(&[FAILED])?,
	}
	out.flush()
}

#[cfg(test)]
mod tests {
	use super::*;
	use unstorage_core::{NodeFlags, NodeId};

	fn tree() -> ArenaTree {
		let mut t = ArenaTree::with_capacity(2);
		t.root_path = "X:\\".to_owned();
		let root = t.add_node(NodeId::NONE, "X:\\", 0, 0, 1, NodeFlags::IS_DIR);
		t.add_node(root, "file.bin", 10, 4096, 1, NodeFlags::default());
		t.rollup_subtree_sizes();
		t
	}

	fn exchange(
		sent_key: &str,
		progress: &ScanProgress,
		scan: impl FnOnce(&ScanProgress) -> io::Result<ArenaTree> + Send,
	) -> Option<io::Result<ArenaTree>> {
		let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
		let address = listener.local_addr().unwrap();
		std::thread::scope(|s| {
			s.spawn(|| send(TcpStream::connect(address).unwrap(), sent_key, scan));
			receive(listener.accept().unwrap().0, &"a".repeat(KEY_LEN), progress)
		})
	}

	#[test]
	fn only_whole_drives_have_a_letter() {
		assert_eq!(drive_letter("c:\\"), Some('C'));
		assert_eq!(drive_letter("D:"), Some('D'));
		for other in ["", "C", "C:\\Users", "\\\\server\\share", "/", "あ:\\", "1:\\"] {
			assert_eq!(drive_letter(other), None, "{other}");
		}
	}

	#[test]
	fn only_a_computer_that_never_asks_counts_as_silent() {
		let policy = |admin: &str, mode: &str| {
			format!(
				"\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\r\n    ConsentPromptBehaviorUser    REG_DWORD    0x0\r\n    EnableLUA    REG_DWORD    0x1\r\n{admin}{mode}"
			)
		};
		let admin = |v: u32| format!("    ConsentPromptBehaviorAdmin    REG_DWORD    0x{v:x}\r\n");
		let mode = |v: u32| format!("    TypeOfAdminApprovalMode    REG_DWORD    0x{v:x}\r\n");
		assert!(grants_without_dialog(&policy(&admin(0), &mode(1))));
		assert!(grants_without_dialog(&policy(&admin(0), "")));
		for asks in [
			policy(&admin(5), &mode(1)),
			policy(&admin(0), &mode(2)),
			policy("", ""),
			String::new(),
		] {
			assert!(!grants_without_dialog(&asks), "{asks}");
		}
	}

	#[test]
	fn the_tree_and_progress_arrive() {
		let progress = ScanProgress::default();
		let got = exchange(&"a".repeat(KEY_LEN), &progress, |p| {
			p.entries.store(7, Ordering::Relaxed);
			std::thread::sleep(TICK * 3);
			Ok(tree())
		});
		let got = got.unwrap().unwrap();
		assert_eq!((got.len(), got.allocated_bytes[0]), (2, 4096));
		assert_eq!(progress.entries.load(Ordering::Relaxed), 7);
	}

	#[test]
	fn strangers_failures_and_cancellation_are_told_apart() {
		let progress = ScanProgress::default();
		assert!(exchange(&"b".repeat(KEY_LEN), &progress, |_| Ok(tree())).is_none());
		let failed = exchange(&"a".repeat(KEY_LEN), &progress, |_| Err(io::ErrorKind::NotFound.into()));
		assert_ne!(failed.unwrap().unwrap_err().kind(), io::ErrorKind::Interrupted);

		let began = Instant::now();
		let cancelled = std::thread::scope(|s| {
			s.spawn(|| {
				std::thread::sleep(TICK * 3);
				progress.cancelled.store(true, Ordering::Relaxed);
			});
			exchange(&"a".repeat(KEY_LEN), &progress, |p| {
				// The other side notices through the closed connection.
				while p.check().is_ok() {
					std::thread::sleep(TICK);
					assert!(began.elapsed() < Duration::from_secs(20));
				}
				Err(io::ErrorKind::Interrupted.into())
			})
		});
		assert_eq!(cancelled.unwrap().unwrap_err().kind(), io::ErrorKind::Interrupted);
	}

	#[test]
	fn the_approved_copy_accepts_nothing_but_a_drive() {
		for args in [&["C", "x", "k"][..], &["C:\\Users", "1", "k"], &["C", "1", "short"], &[]] {
			assert_eq!(serve_file_table(args).unwrap_err().kind(), io::ErrorKind::InvalidInput);
		}
	}
}

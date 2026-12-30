//! Persistent user settings (`settings.json`), append-only execution log (`history.jsonl`),
//! and 100% Safe Rust single-instance window activation guard (`instance.port`).

use std::{
	env,
	fs::{self, OpenOptions},
	io::{BufRead, BufReader, Write},
	net::{SocketAddr, TcpListener, TcpStream},
	path::{Path, PathBuf},
	thread,
	time::Duration,
};

use serde_json::Value;

const ACTIVATE_MESSAGE: &[u8] = b"UNSTORAGE_ACTIVATE\n";

/// Persistent desktop preferences saved in `settings.json`.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct AppSettings {
	pub theme: usize,
	pub visual_tier: u8,
	pub archive_dest: Option<PathBuf>,
	pub auto_compact_vhdx: bool,
	pub prefer_direct_delete: bool,
	pub exclude_dot_dirs: bool,
	pub keep_records: bool,
	/// Ask for administrator approval to read whole NTFS drives from their file table.
	pub fast_drive_scan: bool,
	pub layout: (bool, bool, u8, u16),
	pub win_width: Option<f32>,
	pub win_height: Option<f32>,
	pub win_x: Option<i32>,
	pub win_y: Option<i32>,
}

const REMOVAL_DEFAULTS_REVISION: u64 = 2;

impl Default for AppSettings {
	fn default() -> Self {
		Self {
			// 3 = System (OS Auto: Dark -> Annular Eclipse, Light -> Midnight Sun)
			theme: 3,
			visual_tier: 3,
			archive_dest: None,
			auto_compact_vhdx: false,
			prefer_direct_delete: false,
			exclude_dot_dirs: true,
			keep_records: true,
			fast_drive_scan: true,
			layout: (true, false, 0, 0),
			win_width: None,
			win_height: None,
			win_x: None,
			win_y: None,
		}
	}
}

/// One item record written to `runs/run-<timestamp>.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExecutedItemLog {
	pub status: String,
	pub action: String,
	pub path: String,
	pub bytes: u64,
	pub error: Option<String>,
}

/// One factual execution record appended to `history.jsonl`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ExecutionLogEntry {
	pub timestamp_unix: i64,
	pub root_path: String,
	pub ok_count: usize,
	pub failed_count: usize,
	pub freed_bytes: u64,
	pub trash_bytes: u64,
	pub held_bytes: u64,
	pub archive_bytes: u64,
	pub vhdx_before: Option<u64>,
	pub vhdx_after: Option<u64>,
	pub free_before: Option<u64>,
	pub free_after: Option<u64>,
	pub first_error: Option<String>,
	pub sample_paths: Vec<String>,
	pub cleared_paths: Vec<String>,
	pub detail_log_path: Option<String>,
}

/// Outcome of attempting to acquire the single-instance lock.
pub(super) enum InstanceStatus {
	Primary(SingleInstanceGuard),
	ActivatedExisting,
}

/// Holds the loopback TCP port file for the primary window instance; cleans up on drop.
pub(super) struct SingleInstanceGuard {
	port_file: PathBuf,
}

impl Drop for SingleInstanceGuard {
	fn drop(&mut self) {
		let _ = fs::remove_file(&self.port_file);
	}
}

/// Resolves the per-user configuration directory for `UNStorage`.
#[must_use]
pub(super) fn app_config_dir() -> Option<PathBuf> {
	#[cfg(windows)]
	let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
	#[cfg(not(windows))]
	let base = env::var_os("XDG_CONFIG_HOME")
		.map(PathBuf::from)
		.or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
	Some(base?.join("UNStorage"))
}

/// Resolves the per-user data directory for `UNStorage` execution history logs.
#[must_use]
pub(super) fn app_data_dir() -> Option<PathBuf> {
	#[cfg(windows)]
	let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
	#[cfg(not(windows))]
	let base = env::var_os("XDG_DATA_HOME")
		.map(PathBuf::from)
		.or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")));
	Some(base?.join("UNStorage"))
}

#[must_use]
pub(super) fn load_settings() -> AppSettings {
	let Some(dir) = app_config_dir() else {
		return AppSettings::default();
	};
	load_settings_from(&dir.join("settings.json"))
}

#[must_use]
pub(super) fn load_settings_from(path: &Path) -> AppSettings {
	let Ok(raw) = fs::read_to_string(path) else {
		return AppSettings::default();
	};
	let Ok(val) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
		return AppSettings::default();
	};
	let mut s = AppSettings::default();
	if let Some(v) = val.get("theme").and_then(Value::as_u64) {
		s.theme = usize::try_from(v.min(3)).unwrap_or(3);
	}
	if let Some(v) = val.get("visual_tier").and_then(Value::as_u64) {
		s.visual_tier = u8::try_from(v.clamp(1, 3)).unwrap_or(3);
	}
	if let Some(v) = val.get("archive_dest").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) {
		s.archive_dest = Some(PathBuf::from(v));
	}
	// Older files stored the former defaults (direct deletion, automatic compaction) without the user choosing them.
	if val.get("removal_defaults").and_then(Value::as_u64) == Some(REMOVAL_DEFAULTS_REVISION) {
		if let Some(v) = val.get("auto_compact_vhdx").and_then(Value::as_bool) {
			s.auto_compact_vhdx = v;
		}
		if let Some(v) = val.get("prefer_direct_delete").and_then(Value::as_bool) {
			s.prefer_direct_delete = v;
		}
	}
	if let Some(layout) = val.get("explorer_layout").and_then(|v| serde_json::from_value(v.clone()).ok()) {
		s.layout = layout;
	}
	if let Some(v) = val.get("fast_drive_scan").and_then(Value::as_bool) {
		s.fast_drive_scan = v;
	}
	if let Some(v) = val.get("keep_records").and_then(Value::as_bool) {
		s.keep_records = v;
	}
	if let Some(v) = val.get("exclude_dot_dirs").and_then(Value::as_bool) {
		s.exclude_dot_dirs = v;
	}
	if let Some(v) = val.get("win_width").and_then(Value::as_f64).filter(|&x| x >= 960.0) {
		#[allow(clippy::cast_possible_truncation)]
		{
			s.win_width = Some(v as f32);
		}
	}
	if let Some(v) = val.get("win_height").and_then(Value::as_f64).filter(|&x| x >= 560.0) {
		#[allow(clippy::cast_possible_truncation)]
		{
			s.win_height = Some(v as f32);
		}
	}
	if let Some(v) = val.get("win_x").and_then(Value::as_i64) {
		s.win_x = i32::try_from(v).ok();
	}
	if let Some(v) = val.get("win_y").and_then(Value::as_i64) {
		s.win_y = i32::try_from(v).ok();
	}
	s
}

pub(super) fn save_settings(settings: &AppSettings) {
	if let Some(dir) = app_config_dir() {
		let _ = save_settings_to(&dir.join("settings.json"), settings);
	}
}

pub(super) fn save_settings_to(path: &Path, settings: &AppSettings) -> Result<(), String> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent).map_err(|e| e.to_string())?;
	}
	let mut map = serde_json::Map::new();
	map.insert("theme".to_owned(), Value::from(settings.theme.min(3)));
	map.insert("visual_tier".to_owned(), Value::from(settings.visual_tier.clamp(1, 3)));
	if let Some(dst) = &settings.archive_dest {
		map.insert("archive_dest".to_owned(), Value::from(dst.to_string_lossy().into_owned()));
	}
	map.insert("removal_defaults".to_owned(), Value::from(REMOVAL_DEFAULTS_REVISION));
	map.insert("auto_compact_vhdx".to_owned(), Value::from(settings.auto_compact_vhdx));
	map.insert("prefer_direct_delete".to_owned(), Value::from(settings.prefer_direct_delete));
	map.insert("explorer_layout".to_owned(), serde_json::json!(settings.layout));
	map.insert("fast_drive_scan".to_owned(), Value::from(settings.fast_drive_scan));
	map.insert("keep_records".to_owned(), Value::from(settings.keep_records));
	map.insert("exclude_dot_dirs".to_owned(), Value::from(settings.exclude_dot_dirs));
	if let Some(w) = settings.win_width {
		map.insert("win_width".to_owned(), Value::from(f64::from(w)));
	}
	if let Some(h) = settings.win_height {
		map.insert("win_height".to_owned(), Value::from(f64::from(h)));
	}
	if let Some(x) = settings.win_x {
		map.insert("win_x".to_owned(), Value::from(x));
	}
	if let Some(y) = settings.win_y {
		map.insert("win_y".to_owned(), Value::from(y));
	}
	let json = serde_json::to_string_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
	let tmp = path.with_extension("json.tmp");
	fs::write(&tmp, json).map_err(|e| e.to_string())?;
	if fs::rename(&tmp, path).is_err() {
		let _ = fs::remove_file(path);
		fs::rename(&tmp, path).map_err(|e| e.to_string())?;
	}
	Ok(())
}

pub(super) fn write_run_detail_log(timestamp_unix: i64, items: &[ExecutedItemLog]) -> Option<String> {
	if items.is_empty() {
		return None;
	}
	let dir = app_data_dir()?;
	write_run_detail_log_to(&dir, timestamp_unix, items)
		.ok()
		.map(|p| p.to_string_lossy().into_owned())
}

pub(super) fn write_run_detail_log_to(base_dir: &Path, timestamp_unix: i64, items: &[ExecutedItemLog]) -> Result<PathBuf, String> {
	let runs_dir = base_dir.join("runs");
	fs::create_dir_all(&runs_dir).map_err(|e| e.to_string())?;
	let mut path = runs_dir.join(format!("run-{timestamp_unix}.jsonl"));
	let mut seq = 1_u32;
	while path.exists() {
		path = runs_dir.join(format!("run-{timestamp_unix}-{seq}.jsonl"));
		seq = seq.saturating_add(1);
	}
	let mut file = OpenOptions::new()
		.create_new(true)
		.write(true)
		.open(&path)
		.map_err(|e| e.to_string())?;
	write_items(&mut file, items)?;
	Ok(path)
}

fn write_items(file: &mut fs::File, items: &[ExecutedItemLog]) -> Result<(), String> {
	for item in items {
		let mut map = serde_json::Map::new();
		map.insert("status".to_owned(), Value::from(item.status.as_str()));
		map.insert("action".to_owned(), Value::from(item.action.as_str()));
		map.insert("path".to_owned(), Value::from(item.path.as_str()));
		map.insert("bytes".to_owned(), Value::from(item.bytes));
		if let Some(err) = &item.error {
			map.insert("error".to_owned(), Value::from(err.as_str()));
		}
		let line = serde_json::to_string(&Value::Object(map)).map_err(|e| e.to_string())?;
		writeln!(file, "{line}").map_err(|e| e.to_string())?;
	}
	Ok(())
}

const UNFINISHED: &str = "part";
const STARTED: &str = "started";

/// Log of a running cleanup. Every line reaches the file at once, so it tells how far a run came that ended early.
/// A cleanup never waits for its log: on a full drive, freeing space matters more.
#[derive(Debug)]
pub(super) struct RunLog {
	path: PathBuf,
	file: Option<fs::File>,
}

impl RunLog {
	pub fn start(timestamp_unix: i64) -> Self {
		app_data_dir().map_or_else(
			|| Self {
				path: PathBuf::new(),
				file: None,
			},
			|dir| Self::start_in(&dir, timestamp_unix),
		)
	}

	pub fn start_in(base_dir: &Path, timestamp_unix: i64) -> Self {
		let runs = base_dir.join("runs");
		let path = runs.join(format!("run-{timestamp_unix}.{UNFINISHED}"));
		let file = fs::create_dir_all(&runs).and_then(|()| OpenOptions::new().create_new(true).write(true).open(&path));
		Self { path, file: file.ok() }
	}

	/// Notes what is about to be touched.
	pub fn begin(&mut self, path: &str) {
		self.push(&ExecutedItemLog {
			status: STARTED.to_owned(),
			action: "pending".to_owned(),
			path: path.to_owned(),
			bytes: 0,
			error: None,
		});
	}

	pub fn push(&mut self, item: &ExecutedItemLog) {
		if let Some(file) = &mut self.file
			&& write_items(file, std::slice::from_ref(item)).is_err()
		{
			self.file = None;
		}
	}

	/// Closes the log and returns its path, or `None` when a part of it could not be written.
	pub fn finish(self) -> Option<String> {
		let complete = self.file.is_some();
		drop(self.file);
		let done = finished_name(&self.path);
		fs::rename(&self.path, &done).ok()?;
		complete.then(|| done.to_string_lossy().into_owned())
	}
}

fn finished_name(unfinished: &Path) -> PathBuf {
	let mut done = unfinished.with_extension("jsonl");
	let stem = unfinished.file_stem().unwrap_or_default().to_string_lossy().into_owned();
	let mut seq = 1_u32;
	while done.exists() {
		done.set_file_name(format!("{stem}-{seq}.jsonl"));
		seq = seq.saturating_add(1);
	}
	done
}

/// Enters runs that ended with the app, not by themselves, into the history. Returns how many there were.
pub(super) fn recover_interrupted_runs(base_dir: &Path, reason: &str) -> usize {
	let runs = fs::read_dir(base_dir.join("runs"))
		.into_iter()
		.flatten()
		.flatten()
		.map(|e| e.path());
	let mut found = 0;
	for path in runs.filter(|p| p.extension().is_some_and(|e| e == UNFINISHED)) {
		let mut entry = ExecutionLogEntry {
			timestamp_unix: path
				.file_stem()
				.and_then(|s| s.to_str()?.strip_prefix("run-")?.parse().ok())
				.unwrap_or(0),
			first_error: Some(reason.to_owned()),
			..ExecutionLogEntry::default()
		};
		let text = fs::read_to_string(&path).unwrap_or_default();
		let mut open = None;
		for item in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
			let field = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
			let bytes = item.get("bytes").and_then(Value::as_u64).unwrap_or(0);
			if entry.sample_paths.len() < 12 && field("status") != STARTED {
				entry.sample_paths.push(field("path"));
			}
			match field("status").as_str() {
				STARTED => {
					open = Some(field("path"));
					continue;
				}
				"ok" => entry.ok_count += 1,
				_ => entry.failed_count += 1,
			}
			open = None;
			match field("action").as_str() {
				"delete_direct" | "compact_vhdx" => entry.freed_bytes += bytes,
				"hold_custody" => entry.held_bytes += bytes,
				"move_to_trash" => entry.trash_bytes += bytes,
				"move_to_archive" => entry.archive_bytes += bytes,
				_ => {}
			}
		}
		if let Some(cut_off) = open {
			entry.failed_count += 1;
			entry.sample_paths.insert(0, cut_off);
		}
		let done = finished_name(&path);
		if fs::rename(&path, &done).is_ok() {
			entry.detail_log_path = Some(done.to_string_lossy().into_owned());
			let _ = append_execution_log_to(&base_dir.join("history.jsonl"), &entry);
			found += 1;
		}
	}
	found
}

/// Returns whether the entry was saved.
pub(super) fn append_execution_log(entry: &ExecutionLogEntry) -> bool {
	app_data_dir().is_some_and(|dir| append_execution_log_to(&dir.join("history.jsonl"), entry).is_ok())
}

pub(super) fn append_execution_log_to(path: &Path, entry: &ExecutionLogEntry) -> Result<(), String> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent).map_err(|e| e.to_string())?;
	}
	let mut map = serde_json::Map::new();
	map.insert("timestamp_unix".to_owned(), Value::from(entry.timestamp_unix));
	map.insert("root_path".to_owned(), Value::from(entry.root_path.as_str()));
	map.insert("ok_count".to_owned(), Value::from(entry.ok_count));
	map.insert("failed_count".to_owned(), Value::from(entry.failed_count));
	map.insert("freed_bytes".to_owned(), Value::from(entry.freed_bytes));
	map.insert("trash_bytes".to_owned(), Value::from(entry.trash_bytes));
	map.insert("held_bytes".to_owned(), Value::from(entry.held_bytes));
	map.insert("archive_bytes".to_owned(), Value::from(entry.archive_bytes));
	if let Some(v) = entry.vhdx_before {
		map.insert("vhdx_before".to_owned(), Value::from(v));
	}
	if let Some(v) = entry.vhdx_after {
		map.insert("vhdx_after".to_owned(), Value::from(v));
	}
	if let Some(v) = entry.free_before {
		map.insert("free_before".to_owned(), Value::from(v));
	}
	if let Some(v) = entry.free_after {
		map.insert("free_after".to_owned(), Value::from(v));
	}
	if let Some(err) = &entry.first_error {
		map.insert("first_error".to_owned(), Value::from(err.as_str()));
	}
	if !entry.cleared_paths.is_empty() {
		map.insert(
			"cleared_paths".into(),
			Value::Array(entry.cleared_paths.iter().take(256).map(|s| Value::from(s.as_str())).collect()),
		);
	}
	let samples: Vec<Value> = entry.sample_paths.iter().take(12).map(|p| Value::from(p.as_str())).collect();
	map.insert("sample_paths".to_owned(), Value::Array(samples));
	if let Some(detail_path) = &entry.detail_log_path {
		map.insert("detail_log_path".to_owned(), Value::from(detail_path.as_str()));
	}
	let line = serde_json::to_string(&Value::Object(map)).map_err(|e| e.to_string())?;
	let mut file = OpenOptions::new().create(true).append(true).open(path).map_err(|e| e.to_string())?;
	writeln!(file, "{line}").map_err(|e| e.to_string())
}

#[must_use]
pub(super) fn load_execution_logs(limit: usize) -> Vec<ExecutionLogEntry> {
	let Some(dir) = app_data_dir() else {
		return Vec::new();
	};
	load_execution_logs_from(&dir.join("history.jsonl"), limit)
}

#[must_use]
pub(super) fn load_execution_logs_from(path: &Path, limit: usize) -> Vec<ExecutionLogEntry> {
	let Ok(file) = fs::File::open(path) else {
		return Vec::new();
	};
	let mut items = Vec::new();
	for line in BufReader::new(file).lines().map_while(Result::ok) {
		let trimmed = line.trim();
		if trimmed.is_empty() {
			continue;
		}
		let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
			continue;
		};
		let entry = ExecutionLogEntry {
			timestamp_unix: val.get("timestamp_unix").and_then(Value::as_i64).unwrap_or(0),
			root_path: val.get("root_path").and_then(Value::as_str).unwrap_or("").to_owned(),
			ok_count: val
				.get("ok_count")
				.and_then(Value::as_u64)
				.and_then(|v| usize::try_from(v).ok())
				.unwrap_or(0),
			failed_count: val
				.get("failed_count")
				.and_then(Value::as_u64)
				.and_then(|v| usize::try_from(v).ok())
				.unwrap_or(0),
			freed_bytes: val.get("freed_bytes").and_then(Value::as_u64).unwrap_or(0),
			trash_bytes: val.get("trash_bytes").and_then(Value::as_u64).unwrap_or(0),
			held_bytes: val.get("held_bytes").and_then(Value::as_u64).unwrap_or(0),
			archive_bytes: val.get("archive_bytes").and_then(Value::as_u64).unwrap_or(0),
			vhdx_before: val.get("vhdx_before").and_then(Value::as_u64),
			vhdx_after: val.get("vhdx_after").and_then(Value::as_u64),
			free_before: val.get("free_before").and_then(Value::as_u64),
			free_after: val.get("free_after").and_then(Value::as_u64),
			first_error: val.get("first_error").and_then(Value::as_str).map(str::to_owned),
			cleared_paths: val
				.get("cleared_paths")
				.and_then(Value::as_array)
				.map_or_default(|v| v.iter().take(256).filter_map(Value::as_str).map(str::to_owned).collect()),
			sample_paths: val
				.get("sample_paths")
				.and_then(Value::as_array)
				.map_or_default(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect()),
			detail_log_path: val.get("detail_log_path").and_then(Value::as_str).map(str::to_owned),
		};
		items.push(entry);
	}
	items.reverse();
	items.truncate(limit);
	items
}

/// Acquires the single-instance loopback socket guard. Only call from the interactive GUI binary entry point!
pub(super) fn acquire_single_instance<F>(on_activate: F) -> InstanceStatus
where
	F: Fn() + Send + 'static,
{
	let Some(dir) = app_config_dir() else {
		return InstanceStatus::Primary(SingleInstanceGuard { port_file: PathBuf::new() });
	};
	let _ = fs::create_dir_all(&dir);
	let port_file = dir.join("instance.port");

	if let Ok(port_str) = fs::read_to_string(&port_file)
		&& let Ok(port) = port_str.trim().parse::<u16>()
		&& port > 0
	{
		let addr = SocketAddr::from(([127, 0, 0, 1], port));
		if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) {
			let _ = stream.set_write_timeout(Some(Duration::from_millis(150)));
			if stream.write_all(ACTIVATE_MESSAGE).is_ok() {
				return InstanceStatus::ActivatedExisting;
			}
		}
	}

	if let Ok(listener) = TcpListener::bind("127.0.0.1:0")
		&& let Ok(addr) = listener.local_addr()
	{
		let _ = fs::write(&port_file, addr.port().to_string());
		thread::spawn(move || {
			for stream in listener.incoming().flatten() {
				let mut buf = String::new();
				let mut reader = BufReader::new(stream);
				if reader.read_line(&mut buf).is_ok() && buf.trim() == "UNSTORAGE_ACTIVATE" {
					on_activate();
				}
			}
		});
	}
	InstanceStatus::Primary(SingleInstanceGuard { port_file })
}

/// Formats a Unix timestamp in seconds as `YYYY-MM-DD HH:MM` on the user's clock.
#[must_use]
pub(super) fn format_timestamp_compact(unix_secs: i64) -> String {
	chrono::DateTime::from_timestamp(unix_secs, 0).map_or_else(
		|| "—".to_owned(),
		|at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
	)
}

/// Settings and records only. Custody payloads are accounted for separately.
pub(super) fn local_usage() -> Option<u64> {
	let mut pending = vec![app_config_dir()?, app_data_dir()?];
	if pending[0] == pending[1] {
		pending.pop();
	}
	let mut total = 0u64;
	let mut budget = 4096usize;
	while let Some(path) = pending.pop() {
		let entries = match fs::read_dir(&path) {
			Ok(entries) => entries,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
			Err(_) => return None,
		};
		for entry in entries {
			budget = budget.checked_sub(1)?;
			let entry = entry.ok()?;
			let ty = entry.file_type().ok()?;
			if ty.is_file() {
				total = total.saturating_add(entry.metadata().ok()?.len());
			} else if ty.is_dir() && entry.file_name() == "runs" {
				pending.push(entry.path());
			}
		}
	}
	Some(total)
}

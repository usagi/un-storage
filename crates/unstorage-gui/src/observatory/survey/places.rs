use super::*;
use library::tr;
use serde::{Deserialize, Serialize};
use std::{fs, time::Duration};
use unstorage_scan::organize::folder_identity;

type Identity = (u64, u64);
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
	path: PathBuf,
	id: Identity,
	hourly: bool,
}

#[derive(Default)]
pub(super) struct Places {
	saved: Vec<Place>,
	viewer: Option<Arc<ArenaTree>>,
	history: Vec<Record>,
	next: Option<Instant>,
	busy: Option<Arc<Meter>>,
	status: String,
	results: HashMap<Identity, String>,
}
pub(super) struct Completion(HashMap<Identity, String>);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
	Home,
	Add(Id),
	Detail(usize),
	Remove(usize),
	Schedule(usize),
	Scan(usize),
	Read(usize),
	Browse(Id, usize),
	History(usize),
}

pub(super) fn stamp(t: i64) -> String {
	chrono::DateTime::from_timestamp(t, 0).map_or_default(|v| v.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
}
pub(super) fn periods(records: &[Record], now: i64) -> [(&'static str, Option<usize>); 3] {
	[
		(tr("前回", "Previous"), records.iter().position(|r| r.scanned_at < now)),
		(tr("約7日前", "Around 7 days ago"), desk::baseline(records, now, 7)),
		(tr("約30日前", "Around 30 days ago"), desk::baseline(records, now, 30)),
	]
}
fn detached() -> String {
	tr("未接続または場所が変わりました", "Disconnected or replaced").into()
}
pub(super) fn verify(p: &Path, id: Identity) -> Result<(), String> {
	if folder_identity(p).ok() == Some(id) {
		Ok(())
	} else {
		Err(detached())
	}
}
pub(super) fn connected(r: &Record, t: &ArenaTree) -> Option<Identity> {
	let id = folder_identity(Path::new(&t.root_path)).ok()?;
	(r.scanned_at == t.scanned_at_unix_secs && RecordStore::for_user()?.bound(id).owns(&t.root_path, r)).then_some(id)
}
pub(super) fn comparison(d: &Data) -> String {
	let method = if d.compared.is_some() || !d.t.measured_sizes {
		tr("推定", "Estimated")
	} else {
		tr("占有量", "Allocated")
	};
	format!(
		"{} → {} · {method} · {}",
		stamp(d.earlier.unwrap_or_default()),
		stamp(d.t.scanned_at_unix_secs),
		tr("未走査は不明", "Unscanned = unknown")
	)
}
fn config() -> Result<PathBuf, String> {
	super::super::persistence::app_config_dir()
		.map(|d| d.join("places-v1.json"))
		.ok_or_else(|| tr("設定先なし", "Settings unavailable").into())
}
fn read(path: &Path) -> Result<Vec<Place>, String> {
	let meta = match fs::symlink_metadata(path) {
		Ok(m) => m,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
		Err(e) => return Err(e.to_string()),
	};
	let invalid = tr("場所の設定が不正です", "Invalid place settings");
	if !meta.is_file() || meta.len() > 131_072 {
		return Err(invalid.into());
	}
	let items: Vec<Place> = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
	if items.len() > 16 || items.iter().any(|p| !p.path.is_absolute()) {
		return Err(invalid.into());
	}
	Ok(items)
}
impl Places {
	pub(super) fn restore(&mut self) {
		match config().and_then(|p| read(&p)) {
			Ok(v) => self.saved = v,
			Err(e) => self.status = e,
		}
	}
	fn save(&mut self, p: &Path, items: Vec<Place>) -> Result<(), String> {
		let writer = library::journal::Journal::at(p.to_owned())?;
		if read(p)? != self.saved {
			return Err(tr("設定変更あり。再起動してください", "Settings changed. Restart to reload").into());
		}
		let bytes = serde_json::to_vec(&items).map_err(|e| e.to_string())?;
		if items.len() > 16 || bytes.len() > 131_072 {
			return Err(tr("場所の保存上限です（最大16件）", "Place limit reached (up to 16)").into());
		}
		writer.write(&bytes)?;
		self.cancel();
		self.saved = items;
		self.status.clear();
		Ok(())
	}
	pub(super) fn cancel(&mut self) {
		if let Some(m) = &self.busy {
			m.scan.cancelled.store(true, Relaxed);
		}
		self.next = None;
		self.results.clear();
	}
	pub(super) fn completed(&mut self, done: Completion) {
		if self.busy.take().is_some_and(|m| m.check().is_ok()) {
			self.results = done.0;
			self.next = Some(Instant::now() + Duration::from_secs(60));
		}
	}
}
impl Drop for Places {
	fn drop(&mut self) {
		self.cancel();
	}
}

#[cfg(windows)]
fn system(cmd: &str) -> std::process::Command {
	use std::os::windows::process::CommandExt as _;
	let mut c = std::process::Command::new(
		PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default())
			.join("System32")
			.join(cmd),
	);
	c.creation_flags(0x0800_0000);
	c
}
#[cfg(windows)]
fn unmetered() -> bool {
	system(r"WindowsPowerShell\v1.0\powershell.exe").args(["-NoProfile","-NonInteractive","-Command",r#"$ErrorActionPreference='Stop';$p=[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime]::GetInternetConnectionProfile(); if ($p){$p.GetConnectionCost().NetworkCostType.ToString()}else{"Offline"}"#]).output().is_ok_and(|o|o.status.success()&&matches!(String::from_utf8_lossy(&o.stdout).trim(),"Unrestricted"|"Offline"))
}
#[cfg(windows)]
fn local(p: &Path) -> bool {
	let Some(std::path::Component::Prefix(prefix)) = p.components().next() else {
		return false;
	};
	let std::path::Prefix::Disk(letter) = prefix.kind() else {
		return false;
	};
	system("mountvol.exe")
		.args([&format!("{}:\\", char::from(letter)), "/L"])
		.output()
		.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains(r"\\?\Volume{"))
}
#[cfg(any(not(windows), test))]
fn active_unmetered(report: &str) -> bool {
	let mut connected = false;
	for device in report.trim().split("\n\n") {
		let Some((state, cost)) = device.split_once('\n') else {
			return false;
		};
		if state.starts_with("GENERAL.STATE:100 ") {
			connected = true;
			if !matches!(cost, "GENERAL.METERED:no" | "GENERAL.METERED:no (guessed)") {
				return false;
			}
		} else if !state.starts_with("GENERAL.STATE:") {
			return false;
		}
	}
	connected
}
#[cfg(not(windows))]
fn unmetered() -> bool {
	std::process::Command::new("nmcli")
		.env("LC_ALL", "C")
		.args(["-t", "-f", "GENERAL.STATE,GENERAL.METERED", "device", "show"])
		.output()
		.is_ok_and(|o| o.status.success() && active_unmetered(&String::from_utf8_lossy(&o.stdout)))
}
#[cfg(not(windows))]
fn local(p: &Path) -> bool {
	std::process::Command::new("findmnt")
		.args(["-no", "FSTYPE", "-T"])
		.arg(p)
		.output()
		.is_ok_and(|o| {
			o.status.success()
				&& matches!(
					String::from_utf8_lossy(&o.stdout).trim(),
					"ext4" | "btrfs" | "xfs" | "vfat" | "exfat" | "ntfs3" | "f2fs" | "zfs"
				)
		})
}
fn scheduled(p: &Place, store: RecordStore, m: &Meter, network: impl FnOnce() -> bool, now: i64) -> Result<String, String> {
	let store = store.bound(p.id);
	if let Some(r) = store.list(&p.path.to_string_lossy()).first() {
		let age = now.saturating_sub(r.scanned_at);
		if age < 0 {
			return Err(tr("時計を確認してください", "Check system clock").into());
		}
		if age < 3600 {
			return Ok(format!("{} {}", tr("次回", "Next"), stamp(r.scanned_at.saturating_add(3600))));
		}
	}
	m.check()?;
	if !network() {
		return Err(tr("従量制接続または判定不能", "Metered or unknown connection").into());
	}
	if !local(&p.path) {
		return Err(tr("未接続またはローカル判定不能", "Offline or local drive not confirmed").into());
	}
	verify(&p.path, p.id)?;
	store.can_save()?;
	m.check()?;
	let tree = data::open_any_target(&p.path, m, FileTableUse::Never)?;
	verify(&p.path, p.id)?;
	m.check()?;
	store.keep(&tree)?;
	Ok(format!("{} {}", tr("保存", "Saved"), stamp(tree.scanned_at_unix_secs)))
}
impl State {
	pub(super) fn poll_places(&mut self, bus: &EventLoopProxy<Answer>) -> Option<Instant> {
		let s = &mut self.places;
		if !self.keep_records || s.busy.is_some() || !s.saved.iter().any(|p| p.hourly) {
			return None;
		}
		if let Some(next) = s.next
			&& next > Instant::now()
		{
			return Some(next);
		}
		if self.job.is_some() || self.refresh.is_some() {
			return None;
		}
		let targets: Vec<_> = s.saved.iter().filter(|p| p.hourly).cloned().collect();
		let meter = Arc::new(Meter::default());
		s.busy = Some(meter.clone());
		let bus = bus.clone();
		std::thread::spawn(move || {
			let mut results = HashMap::new();

			for p in targets {
				if meter.check().is_err() {
					break;
				}
				let result = RecordStore::for_user()
					.ok_or_else(|| tr("保存先なし", "Store unavailable").to_owned())
					.and_then(|store| scheduled(&p, store, &meter, unmetered, chrono::Utc::now().timestamp()));
				results.insert(p.id, result.unwrap_or_else(|e| e));
			}
			let _ = bus.send_event(Ok(Output::Scheduled(Completion(results))));
		});
		None
	}
}

type Rows = Vec<(String, Action)>;
fn row(label: impl Into<String>, op: Op) -> (String, Action) {
	(label.into(), Action::Places(op))
}
fn back() -> (String, Action) {
	row(tr("← よく使う場所・記録", "← Places and records"), Op::Home)
}
impl Places {
	pub(super) fn dismiss(&mut self) {
		self.viewer = None;
	}
	fn records(&mut self, rows: &mut Rows, list: Vec<Record>) {
		self.history = list;
		if self.history.is_empty() {
			rows.push(row(tr("まだ記録はありません", "No records yet"), Op::Home));
		}
		for (i, r) in self.history.iter().enumerate() {
			rows.push(row(
				format!(
					"{} · {} · {}",
					tr("閲覧のみ", "Read only"),
					stamp(r.scanned_at),
					size(r.allocated_bytes)
				),
				Op::Read(i),
			));
		}
	}
	fn browse(&self, id: Id, start: usize) -> Rows {
		const PAGE: usize = 100;
		let Some(t) = &self.viewer else { return vec![back()] };
		let mut rows = vec![back()];
		if id.0 as usize >= t.len() {
			return rows;
		}
		rows.push(row(
			format!(
				"{} · {} · {}",
				tr("閲覧のみ", "Read only"),
				stamp(t.scanned_at_unix_secs),
				if id == Id(0) { t.root_path.clone() } else { t.node_path(id) }
			),
			Op::Browse(id, start),
		));
		if id != Id(0) {
			rows.push(row(tr("↑ 親フォルダー", "↑ Parent"), Op::Browse(t.parent[id.0 as usize], 0)));
		}

		if start > 0 {
			rows.push(row(tr("← 前の100件", "← Previous 100"), Op::Browse(id, start.saturating_sub(PAGE))));
		}
		for (i, n) in t
			.children_of(id)
			.filter(|n| !t.flags[n.0 as usize].contains(Flags::IS_SENSITIVE_DIR))
			.skip(start)
			.take(PAGE + 1)
			.enumerate()
		{
			if i == PAGE {
				rows.push(row(tr("次の100件 →", "Next 100 →"), Op::Browse(id, start + PAGE)));
				break;
			}
			let k = n.0 as usize;
			let f = t.flags[k];
			let dir = f.contains(Flags::IS_DIR);
			let usage = if f.contains(Flags::ACCESS_DENIED) {
				tr("未走査", "Unknown").to_owned()
			} else {
				format!(
					"{} · {} {}",
					size(t.logical_bytes[k]),
					if t.measured_sizes {
						tr("占有", "Allocated")
					} else {
						tr("推定", "Est.")
					},
					size(t.allocated_bytes[k])
				)
			};
			rows.push(row(
				format!("{}{}   {usage}", if dir { "▸ " } else { "" }, t.node_name(n)),
				if dir { Op::Browse(n, 0) } else { Op::Browse(id, start) },
			));
		}
		rows
	}
}
impl State {
	fn menu_places(&mut self, rows: Rows) {
		self.modal = ModalKind::None;
		self.editing = Some(Action::Commands);
		self.set_input_text("");
		self.desk.offset = 0;
		self.desk.rows = rows;
	}
	pub(super) fn show_record_view(&mut self, t: Arc<ArenaTree>) {
		self.places.viewer = Some(t);
		self.menu_places(self.places.browse(Id(0), 0));
	}
	fn home_places(&mut self) -> Rows {
		let mut rows = vec![];
		if !self.places.status.is_empty() {
			rows.push(row(self.places.status.clone(), Op::Home));
		}
		if let Some(d) = &self.data
			&& d.source_id.is_some()
		{
			for n in std::iter::once(Id(0)).chain(
				self.chosen()
					.filter(|&n| n != Id(0) && d.t.flags[n.0 as usize].contains(Flags::IS_DIR)),
			) {
				rows.push(row(format!("＋ {}   {}", tr("場所を保存", "Save place"), d.path(n)), Op::Add(n)));
			}
		}
		for (i, p) in self.places.saved.iter().enumerate() {
			let label = if !p.hourly {
				tr("手動", "Manual")
			} else if self.keep_records {
				tr("毎時", "Hourly")
			} else {
				tr("記録停止中", "Paused")
			};
			rows.push(row(
				format!(
					"{label} · {} · {}",
					p.path.display(),
					self.places.results.get(&p.id).map_or_else(
						|| if p.hourly && self.keep_records {
							tr("確認中", "Checking")
						} else {
							tr("記録を見る", "View records")
						},
						String::as_str
					)
				),
				Op::Detail(i),
			));
		}
		if let Some(d) = &self.data {
			for (label, index) in periods(&self.records, d.t.scanned_at_unix_secs) {
				if let Some(i) = index {
					rows.push((format!("{label} · {}", stamp(self.records[i].scanned_at)), Action::CompareRecord(i)));
				} else {
					rows.push(row(format!("{label} · {}", tr("該当記録なし", "No matching record")), Op::Home));
				}
			}
			for (i, r) in self.records.iter().enumerate() {
				rows.push((
					format!(
						"{} · {} · {}",
						tr("この時点と比較", "Compare with"),
						stamp(r.scanned_at),
						size(r.allocated_bytes)
					),
					Action::CompareRecord(i),
				));
			}
		}
		self.places.history = RecordStore::for_user().and_then(|s| s.latest_per_root().ok()).unwrap_or_default();
		for (i, r) in self.places.history.iter().enumerate() {
			let label = self
				.data
				.as_ref()
				.and_then(|d| {
					let store = RecordStore::for_user()?.bound(d.source_id?);
					store.owns(&d.t.root_path, r).then(|| d.t.root_path.clone())
				})
				.or_else(|| {
					self.places.saved.iter().find_map(|p| {
						let name = p.path.to_string_lossy();
						RecordStore::for_user()?.bound(p.id).owns(&name, r).then(|| name.into_owned())
					})
				})
				.unwrap_or_else(|| size(r.allocated_bytes));
			rows.push(row(
				format!("{} · {} · {label}", tr("記録一覧", "History"), stamp(r.scanned_at)),
				Op::History(i),
			));
		}
		rows.push((tr("← コマンド", "← Commands").into(), Action::Commands));
		rows
	}
	pub(super) fn place_action(&mut self, op: Op, bus: &EventLoopProxy<Answer>) {
		if !matches!(op, Op::Browse(..)) {
			self.places.dismiss();
		}
		if let Err(e) = self.place_request(op, bus) {
			self.places.status = e;
			let rows = self.home_places();
			self.menu_places(rows);
		}
	}
	fn place_request(&mut self, op: Op, bus: &EventLoopProxy<Answer>) -> Result<(), String> {
		let mut rows = vec![back()];
		let mut saved = self.places.saved.clone();
		match op {
			Op::Home => rows = self.home_places(),
			Op::Browse(id, start) => rows = self.places.browse(id, start),
			Op::History(i) => {
				let r = self.places.history.get(i).ok_or_else(detached)?;
				self.places.records(&mut rows, RecordStore::siblings(r));
			}
			Op::Read(i) => {
				let r = self.places.history.get(i).ok_or_else(detached)?.clone();
				self.start(bus, stamp(r.scanned_at), move |m| {
					data::load(&r.path, m).map(|t| Output::ArchiveView(Arc::new(t)))
				});
				return Ok(());
			}
			Op::Add(n) => {
				let d = self.data.as_ref().ok_or_else(detached)?;
				verify(Path::new(&d.t.root_path), d.source_id.ok_or_else(detached)?)?;
				let path = PathBuf::from(d.path(n));
				if !path.is_absolute() || split_virtual_guest_path(&d.path(n)).is_some() {
					return Err(detached());
				}
				let id = folder_identity(&path)?;
				let i = if let Some(i) = saved.iter().position(|p| p.id == id) {
					i
				} else {
					saved.push(Place { path, id, hourly: false });
					self.places.save(&config()?, saved)?;
					self.places.saved.len() - 1
				};
				return self.place_request(Op::Detail(i), bus);
			}
			Op::Remove(i) => {
				if i >= saved.len() {
					return Err(detached());
				}
				saved.remove(i);
				self.places.save(&config()?, saved)?;
				rows = self.home_places();
			}
			Op::Schedule(i) => {
				let p = saved.get_mut(i).ok_or_else(detached)?;
				p.hourly = !p.hourly;
				self.places.save(&config()?, saved)?;
				return self.place_request(Op::Detail(i), bus);
			}
			Op::Detail(i) => {
				let p = saved.get(i).ok_or_else(detached)?;
				rows.push(row(
					format!("{}   {}", tr("接続を確認して走査", "Verify and scan"), p.path.display()),
					Op::Scan(i),
				));
				rows.push(row(
					if p.hourly {
						tr("毎時記録を停止", "Disable hourly scans")
					} else {
						tr("起動中に毎時記録する", "Enable hourly scans while open")
					},
					Op::Schedule(i),
				));
				if !self.keep_records {
					rows.push(row(tr("設定で自動記録が停止中", "Recording paused in settings"), Op::Home));
				}
				if let Some(status) = self.places.results.get(&p.id) {
					rows.push(row(status.clone(), Op::Detail(i)));
				}
				rows.push(row(
					tr("場所の登録を解除（記録は保持）", "Forget place, keep records"),
					Op::Remove(i),
				));
				self.places.records(
					&mut rows,
					RecordStore::for_user()
						.ok_or_else(detached)?
						.bound(p.id)
						.list(&p.path.to_string_lossy()),
				);
			}
			Op::Scan(i) => {
				if self.blocks_record_switch() {
					return Err(tr("バスケットと更新状況を確認してください", "Check basket and pending refresh").into());
				}
				let p = saved.get(i).ok_or_else(detached)?.clone();
				let (exclude, keep) = (self.exclude_dot_dirs, self.keep_records);
				self.start(bus, p.path.display().to_string(), move |m| {
					verify(&p.path, p.id)?;
					let d = scan_target(&p.path, m, FileTableUse::WithoutAsking, exclude, keep)?;
					if d.source_id != Some(p.id) {
						return Err(detached());
					}
					Ok(Output::Tree(d))
				});
				return Ok(());
			}
		}
		self.menu_places(rows);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn inactive_devices_do_not_block_but_active_metered_or_unknown_do() {
		let wifi = "GENERAL.STATE:30 (disconnected)\nGENERAL.METERED:unknown";
		let wired = "GENERAL.STATE:100 (connected)\nGENERAL.METERED:no (guessed)";
		assert!(active_unmetered(&format!("{wired}\n\n{wifi}\n")));
		assert!(!active_unmetered(wifi));
		for cost in ["yes", "yes (guessed)", "unknown"] {
			assert!(!active_unmetered(&format!(
				"{wired}\n\nGENERAL.STATE:100 (connected)\nGENERAL.METERED:{cost}"
			)));
		}
	}
	#[test]
	fn calendar_requires_nearby_earlier_records() {
		let records = [0, 1, 8, 32].map(|age| Record {
			scanned_at: 10_000_000 - age * 86400,
			path: PathBuf::new(),
			allocated_bytes: 0,
		});
		assert_eq!(periods(&records, 10_000_000).map(|(_, i)| i), [Some(1), Some(2), Some(3)]);
		assert_eq!(periods(&records[..2], 10_000_000).map(|(_, i)| i), [Some(1), None, None]);
	}
	#[test]
	fn scheduled_records_stay_with_their_original_folder() {
		let dir = super::super::tests::test_dir().join(format!("places-{}", std::process::id()));
		fs::create_dir_all(&dir).unwrap();
		let path = dir.join("media");
		fs::create_dir(&path).unwrap();
		let p = Place {
			id: folder_identity(&path).unwrap(),
			path: path.clone(),
			hourly: true,
		};
		fs::create_dir(path.join("photos")).unwrap();
		fs::write(path.join("photos").join("photo.jpg"), b"photo").unwrap();
		let config = dir.join("places.json");
		let mut state = Places::default();
		state.save(&config, vec![p.clone()]).unwrap();
		assert_eq!(read(&config).unwrap(), state.saved);
		assert!(Places::default().save(&config, vec![]).is_err());
		let store = RecordStore::at(dir.join("history"));
		let m = Meter::default();
		let run = |ok, now| scheduled(&p, store.clone(), &m, || ok, now);
		assert!(run(false, 1).is_err());
		assert!(store.latest().is_none());
		run(true, chrono::Utc::now().timestamp()).unwrap();
		let r = store.latest().unwrap();
		let t = data::load(&r.path, &m).unwrap();
		assert!(store.clone().bound(p.id).owns(&t.root_path, &r));
		assert!(!store.owns(&t.root_path, &r));
		assert!(store.clone().bound(p.id).keep(&t).is_err());
		assert!(run(true, r.scanned_at - 1).is_err());
		run(false, r.scanned_at + 3599).unwrap();
		assert!(run(false, r.scanned_at + 3600).is_err());
		fs::rename(&path, dir.join("old")).unwrap();
		fs::create_dir(&path).unwrap();
		assert!(run(true, r.scanned_at + 3600).is_err());
		assert_eq!(store.clone().bound(folder_identity(&path).unwrap()).list(&t.root_path).len(), 0);
		let mut s = State::default();
		s.show_record_view(Arc::new(t));
		assert!(s.data.is_none());
		assert!(s.desk.rows.iter().all(|(_, a)| matches!(a, Action::Places(_))));
		let child = s
			.desk
			.rows
			.iter()
			.find_map(|(_, a)| match a {
				Action::Places(Op::Browse(n, 0)) if *n != Id(0) => Some(*n),
				_ => None,
			})
			.unwrap();
		assert!(s.places.browse(child, 0).iter().any(|(label, _)| label.contains("photo.jpg")));
		state.save(&config, vec![]).unwrap();
		assert_eq!(store.latest(), Some(r));
		fs::remove_dir_all(dir).unwrap();
	}
	#[test]
	fn inaccessible_files_are_not_reported_as_removed() {
		let tree = |time, with_child| {
			let mut t = ArenaTree::with_capacity(2);
			t.root_path = "work".into();
			t.scanned_at_unix_secs = time;
			let root = t.add_node(Id::NONE, "work", 0, 0, time, Flags::IS_DIR);
			if with_child {
				t.add_node(root, "private", 4096, 4096, time, Flags::ACCESS_DENIED);
			}
			t.rollup_subtree_sizes();
			t
		};
		let d = Data::new(Arc::new(tree(2, false)), Some(&tree(1, true)), &Meter::default()).unwrap();
		assert_eq!(d.delta(Id(0)), 0);
		assert_eq!(d.vanished.len(), 0);
	}
}

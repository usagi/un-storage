use super::*;
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read, Write};
use unstorage_core::{
	ClassificationEvidence, DiscoveryInsight, DiscoveryOptions, EcosystemOptions, EcosystemReport, analyze_ecosystems, discover_insights,
};
use unstorage_scan::{
	DetailedStorageEntry, FileTableUse, ScanStage, SystemStorageReport, discover_system_storage_report, expand_vhdx_node_in_tree,
};

use super::super::i18n::{self, Msg};
use super::super::records::estimated_total;

#[derive(Default)]
pub(in crate::observatory) struct Meter {
	pub scan: ScanProgress,
	pub done: AtomicUsize,
	pub total: AtomicUsize,
	pub phase: AtomicUsize,
}

impl Meter {
	pub fn check(&self) -> Result<(), String> {
		if self.scan.cancelled.load(Relaxed) {
			Err(i18n::msg(Msg::JobCancelledKeep).into())
		} else {
			Ok(())
		}
	}

	pub fn phase(&self, p: usize, total: usize) {
		self.done.store(0, Relaxed);
		self.total.store(total, Relaxed);
		self.phase.store(p, Relaxed);
	}

	pub fn description(&self) -> String {
		let n = self.done.load(Relaxed);
		let total = self.total.load(Relaxed);
		if self.scan.cancelled.load(Relaxed) {
			return i18n::msg(Msg::JobCancelling).into();
		}
		match (self.scan.stage(), self.scan.assembling.load(Relaxed)) {
			(ScanStage::WaitingForApproval, _) => return i18n::msg(Msg::ScanWaitingApproval).into(),
			(ScanStage::ReadingFileTable, false) => {
				let n = super::disc::grouped(self.scan.entries.load(Relaxed));
				return i18n::fmt(Msg::ScanFileTableFmt, &[("n", &n)]);
			}
			_ => {}
		}
		match self.phase.load(Relaxed) {
			0 if !self.scan.assembling.load(Relaxed) => i18n::fmt(
				Msg::JobPhaseScanFmt,
				&[
					("dirs", &self.scan.folders.load(Relaxed).to_string()),
					("entries", &self.scan.entries.load(Relaxed).to_string()),
					("bytes", &size(self.scan.provisional_bytes.load(Relaxed))),
					("pending", &self.scan.pending.load(Relaxed).to_string()),
					("denied", &self.scan.denied.load(Relaxed).to_string()),
				],
			),
			0 => {
				let a = self.scan.assembled.load(Relaxed);
				let all = self.scan.entries.load(Relaxed) + 1;
				if a >= all {
					i18n::msg(Msg::JobPhaseRollup).into()
				} else {
					i18n::fmt(Msg::JobPhaseAssembleFmt, &[("done", &a.to_string()), ("total", &all.to_string())])
				}
			}
			1 if n == total => i18n::msg(Msg::JobPhaseLoadUnpack).into(),
			1 => i18n::fmt(Msg::JobPhaseLoadFmt, &[("done", &size(n as u64)), ("total", &size(total as u64))]),
			2 => i18n::fmt(Msg::JobPhaseCompareFmt, &[("done", &n.to_string()), ("total", &total.to_string())]),
			3 => i18n::fmt(Msg::JobPhaseSearchFmt, &[("done", &n.to_string()), ("total", &total.to_string())]),
			4 => i18n::fmt(Msg::JobPhaseSortFmt, &[("total", &total.to_string())]),
			5 => i18n::fmt(Msg::JobPhaseSaveFmt, &[("total", &total.to_string())]),
			7 => i18n::msg(Msg::JobPhaseVhdx).into(),
			8 => i18n::fmt(Msg::JobPhaseExecFmt, &[("done", &n.to_string()), ("total", &total.to_string())]),
			_ => i18n::fmt(Msg::JobPhaseIndexFmt, &[("done", &n.to_string()), ("total", &total.to_string())]),
		}
	}
}

struct Reader<'a>(std::fs::File, &'a Meter);

impl Read for Reader<'_> {
	fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
		self.1.check().map_err(std::io::Error::other)?;
		let n = self.0.read(b)?;
		self.1.done.fetch_add(n, Relaxed);
		Ok(n)
	}
}

pub(super) fn load(path: &Path, m: &Meter) -> Result<ArenaTree, String> {
	let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
	m.phase(
		1,
		usize::try_from(file.metadata().map_err(|e| e.to_string())?.len()).unwrap_or(usize::MAX),
	);
	let t = unstorage_core::load_unsnap(Reader(file, m)).map_err(|e| e.to_string())?;
	m.check()?;
	if t.is_empty() {
		return Err("Empty .unsnap record".into());
	}
	Ok(t)
}

/// Opens a directory (parallel scan), `.unsnap` snapshot, or `.vhdx` image (9P-free `ext4` + slack inspection).
pub(super) fn open_any_target(path: &Path, m: &Meter, file_table: FileTableUse) -> Result<ArenaTree, String> {
	if path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("unsnap")) {
		return load(path, m);
	}
	if path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vhdx")) {
		m.phase(7, 1);
		let mut tree = scan_with_progress(path, &ScanOptions::default(), &m.scan)
			.map_err(|e| e.to_string())?
			.tree;
		m.check()?;
		expand_vhdx_node_in_tree(&mut tree, Id(0), path, None).map_err(|e| e.to_string())?;
		m.check()?;
		return Ok(tree);
	}
	if path.is_dir() {
		let tree = scan_with_progress(
			path,
			&ScanOptions {
				file_table,
				..ScanOptions::default()
			},
			&m.scan,
		)
		.map_err(|e| e.to_string())?
		.tree;
		return Ok(tree);
	}
	Err(format!("Unsupported target path: {}", path.display()))
}

pub(super) fn save(t: &ArenaTree, path: &Path, m: &Meter) -> Result<String, String> {
	if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("unsnap")) {
		return Err(if i18n::is_ja() {
			"保存先には .unsnap 拡張子を指定してください".into()
		} else {
			"Destination path must end with .unsnap".into()
		});
	}
	m.phase(5, t.len());
	let mut buf = Vec::new();
	unstorage_core::save_unsnap(t, &mut buf).map_err(|e| e.to_string())?;
	m.check()?;
	let mut file = std::fs::File::create_new(path).map_err(|e| {
		if i18n::is_ja() {
			format!("保存できません（既存の記録は上書きしません） · {e}")
		} else {
			format!("Cannot save (existing .unsnap is never overwritten) · {e}")
		}
	})?;
	if let Err(e) = file.write_all(&buf).and_then(|()| file.sync_all()) {
		drop(file);
		let _ = std::fs::remove_file(path);
		return Err(e.to_string());
	}
	Ok(i18n::fmt(
		Msg::NoticeSavedFmt,
		&[("size", &size(buf.len() as u64)), ("path", &path.display().to_string())],
	))
}

#[derive(Clone)]
pub(super) struct QuickFolder {
	pub label: String,
	pub path: PathBuf,
}

#[derive(Default, Clone)]
pub(super) struct LauncherInventory {
	pub storage: SystemStorageReport,
	pub quick_folders: Vec<QuickFolder>,
}

pub(super) fn discover_launcher_inventory() -> LauncherInventory {
	let storage = discover_system_storage_report();
	let mut quick_folders = Vec::new();
	let home = std::env::var_os("USERPROFILE")
		.or_else(|| std::env::var_os("HOME"))
		.map(PathBuf::from);
	if let Some(h) = &home {
		for (ja, name, known) in [
			("ダウンロード", "Downloads", dirs::download_dir()),
			("デスクトップ", "Desktop", dirs::desktop_dir()),
			("ドキュメント", "Documents", dirs::document_dir()),
			("ピクチャ", "Pictures", dirs::picture_dir()),
			("ビデオ", "Videos", dirs::video_dir()),
			("ミュージック", "Music", dirs::audio_dir()),
			("プロジェクト", "projects", None),
		] {
			let p = known.unwrap_or_else(|| h.join(name));
			let name = if i18n::is_ja() { ja } else { name };
			if p != *h && p.is_dir() && !quick_folders.iter().any(|q: &QuickFolder| q.path == p) {
				quick_folders.push(QuickFolder {
					label: name.to_owned(),
					path: p,
				});
			}
		}
	}
	#[cfg(windows)]
	if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
		&& local.is_dir()
	{
		quick_folders.push(QuickFolder {
			label: format!("AppData\\Local  ({})", local.display()),
			path: local,
		});
	}
	LauncherInventory { storage, quick_folders }
}

pub(super) fn ordered_launcher_volumes(report: &SystemStorageReport) -> Vec<&DetailedStorageEntry> {
	let mut list: Vec<&DetailedStorageEntry> = report.entries.iter().collect();
	list.sort_by_key(|d| match d.backing {
		unstorage_scan::VolumeBackingKind::PhysicalLocal | unstorage_scan::VolumeBackingKind::SameDisk => 0_u8,
		unstorage_scan::VolumeBackingKind::VirtualDiskFile => 1_u8,
		unstorage_scan::VolumeBackingKind::CloudOrVirtualMount => 2_u8,
	});
	list
}

/// Suggests an archive destination folder on a *different* physical local drive with the most free space (>= 10 GiB).
pub(super) fn suggest_default_archive_root(report: &SystemStorageReport, current_root: &str) -> Option<PathBuf> {
	let cur_norm = current_root.replace('\\', "/");
	let cur_drive = cur_norm
		.as_bytes()
		.get(..2)
		.filter(|b| b[1] == b':')
		.map(|b| char::from(b[0].to_ascii_uppercase()));

	report
		.entries
		.iter()
		.filter(|d| {
			d.backing == unstorage_scan::VolumeBackingKind::PhysicalLocal
				&& d.counted_in_physical_total
				&& d.entry.free_bytes >= (10_u64 << 30)
		})
		.filter(|d| {
			let p_str = d.entry.path.to_string_lossy();
			if let Some(cd) = cur_drive
				&& let Some(b0) = p_str.as_bytes().first()
				&& p_str.as_bytes().get(1) == Some(&b':')
			{
				return char::from(b0.to_ascii_uppercase()) != cd;
			}
			!cur_norm.starts_with(&p_str.replace('\\', "/"))
		})
		.max_by_key(|d| d.entry.free_bytes)
		.map(|best| best.entry.path.join("UNStorage-Archive"))
}

pub(in crate::observatory) struct Data {
	pub source_id: Option<(u64, u64)>,
	#[cfg(windows)]
	pub cursor: Option<unstorage_scan::usn::Cursor>,
	pub protection: unstorage_core::protection::Protection,
	pub t: Arc<ArenaTree>,
	pub before: Vec<u64>,
	pub added_bytes: u64,
	pub expanded_bytes: u64,
	/// Sizes to hold against `before` when they are not the ones shown.
	pub compared: Option<Vec<u64>>,
	/// See [`Record::allocated_bytes`].
	pub estimated_total: u64,
	pub vanished: Vec<(Id, String, u64)>,
	pub removed: Arc<HashMap<(Id, String), u64>>,
	pub denied: usize,
	pub hidden: Vec<bool>,
	pub earlier: Option<i64>,
	pub ecosystem: EcosystemReport,
	pub insights: Vec<DiscoveryInsight>,
}

impl Data {
	pub fn new(t: Arc<ArenaTree>, old: Option<&ArenaTree>, m: &Meter) -> Result<Self, String> {
		Self::new_with_options(t, old, m, true)
	}

	pub fn new_with_options(t: Arc<ArenaTree>, old: Option<&ArenaTree>, m: &Meter, exclude_dot_dirs: bool) -> Result<Self, String> {
		let mut hidden = vec![false; t.len()];
		let mut denied = 0;
		m.phase(6, t.len());
		for (i, f) in t.flags.iter().enumerate() {
			if i % 16384 == 0 {
				m.check()?;
				m.done.store(i, Relaxed);
			}
			if f.contains(Flags::ACCESS_DENIED) {
				denied += 1;
			}
			hidden[i] = f.contains(Flags::IS_SENSITIVE_DIR) || (i > 0 && hidden[t.parent[i].0 as usize]);
		}
		m.check()?;
		let ecosystem = analyze_ecosystems(
			&t,
			EcosystemOptions {
				max_hotspots: 12,
				..EcosystemOptions::default()
			},
		);
		let insights = discover_insights(
			&t,
			DiscoveryOptions {
				limit: 200,
				exclude_dot_dirs,
				..DiscoveryOptions::default()
			},
		);

		let mut d = Self {
			source_id: None,
			#[cfg(windows)]
			cursor: None,
			protection: unstorage_core::protection::Protection::load(),
			added_bytes: 0,
			expanded_bytes: 0,
			estimated_total: estimated_total(&t),
			t,
			before: vec![],
			compared: None,
			vanished: vec![],
			removed: Arc::default(),
			denied,
			hidden,
			earlier: None,
			ecosystem,
			insights,
		};
		if let Some(old) = old {
			d.compare(old, m)?;
		}
		Ok(d)
	}

	#[must_use]
	pub fn with_recomputed_insights(&self, exclude_dot_dirs: bool) -> Arc<Self> {
		let insights = discover_insights(
			&self.t,
			DiscoveryOptions {
				limit: 200,
				exclude_dot_dirs,
				..DiscoveryOptions::default()
			},
		);
		Arc::new(Self {
			source_id: self.source_id,
			#[cfg(windows)]
			cursor: self.cursor,
			protection: unstorage_core::protection::Protection::load(),
			t: self.t.clone(),
			before: self.before.clone(),
			added_bytes: self.added_bytes,
			expanded_bytes: self.expanded_bytes,
			compared: self.compared.clone(),
			estimated_total: self.estimated_total,
			vanished: self.vanished.clone(),
			removed: self.removed.clone(),
			denied: self.denied,
			hidden: self.hidden.clone(),
			earlier: self.earlier,
			ecosystem: self.ecosystem.clone(),
			insights,
		})
	}

	/// The same tree compared with `old`; everything already known about the tree is reused.
	pub fn with_earlier(&self, old: &ArenaTree, m: &Meter) -> Result<Self, String> {
		let mut next = Self {
			source_id: self.source_id,
			#[cfg(windows)]
			cursor: self.cursor,
			protection: self.protection.clone(),
			added_bytes: 0,
			expanded_bytes: 0,
			t: self.t.clone(),
			before: vec![],
			compared: None,
			estimated_total: self.estimated_total,
			vanished: vec![],
			removed: Arc::default(),
			denied: self.denied,
			hidden: self.hidden.clone(),
			earlier: None,
			ecosystem: self.ecosystem.clone(),
			insights: self.insights.clone(),
		};
		next.compare(old, m)?;
		Ok(next)
	}

	fn compare(&mut self, old: &ArenaTree, m: &Meter) -> Result<(), String> {
		self.compare_branch(old, m, vec![], Id(0))
	}
	pub(super) fn compare_branch(&mut self, old: &ArenaTree, m: &Meter, mut prev: Vec<Id>, branch: Id) -> Result<(), String> {
		let t = &self.t;
		if t.root_path != old.root_path || old.scanned_at_unix_secs > t.scanned_at_unix_secs {
			return Err(if i18n::is_ja() {
				"同じ走査範囲の、現在より前の記録を指定してください".into()
			} else {
				"Specify an earlier .unsnap snapshot of the exact same scan root.".into()
			});
		}
		// Sizes counted in different ways would show changes where nothing changed, so both are estimated then.
		let mixed = t.measured_sizes != old.measured_sizes;
		let was_bytes = if mixed && old.measured_sizes {
			Cow::Owned(old.estimated_allocated_bytes())
		} else {
			Cow::Borrowed(&old.allocated_bytes)
		};
		self.compared = (mixed && t.measured_sizes).then(|| t.estimated_allocated_bytes());
		let now_bytes = self.compared.as_ref().unwrap_or(&t.allocated_bytes);
		self.earlier = Some(old.scanned_at_unix_secs);
		self.before = vec![0; t.len()];
		self.before[0] = was_bytes[0];
		let retained = prev.len();
		prev.resize(t.len(), Id::NONE);
		prev[0] = Id(0);
		let mut table = HashMap::new();
		let mut unknown = Vec::new();
		let mut removed = HashMap::new();
		let mut uncertain = vec![false; t.len()];
		m.phase(2, t.len());

		for i in 0..t.len() {
			if i % 8192 == 0 {
				m.check()?;
				m.done.store(i, Relaxed);
			}
			let parent = Id(u32::try_from(i).map_err(|e| e.to_string())?);
			if i < retained {
				self.before[i] = was_bytes[prev[i].0 as usize];
				if parent != branch {
					continue;
				}
			}
			if !prev[i].is_some() || self.hidden[i] || !old.first_child[prev[i].0 as usize].is_some() {
				continue;
			}
			table.clear();
			for n in old.children_of(prev[i]) {
				table.insert(old.node_name(n), n);
			}
			for n in t.children_of(parent) {
				if let Some(v) = table.remove(t.node_name(n)) {
					let (was, now) = (old.flags[v.0 as usize], t.flags[n.0 as usize]);
					if was.union(now).contains(Flags::ACCESS_DENIED) {
						// Readable in only one of the two scans: nothing is known about what changed there.
						uncertain[n.0 as usize] = true;
						unknown.push((n, was_bytes[v.0 as usize]));
						continue;
					}
					prev[n.0 as usize] = v;
					self.before[n.0 as usize] = was_bytes[v.0 as usize];
				}
			}
			for (name, v) in table.drain() {
				if old.flags[v.0 as usize].contains(Flags::IS_SENSITIVE_DIR)
					|| old.flags[v.0 as usize].contains(Flags::ACCESS_DENIED)
					|| t.flags[i].contains(Flags::ACCESS_DENIED)
				{
					let mut at = parent;
					while at.is_some() {
						let pos = at.0 as usize;
						self.before[pos] = self.before[pos].saturating_sub(was_bytes[v.0 as usize]);
						at = t.parent[pos];
					}
				} else {
					self.vanished.push((parent, name.to_owned(), was_bytes[v.0 as usize]));
					super::breakdown::record_removed(&mut removed, old, &was_bytes, parent, v, m)?;
				}
			}
			if table.capacity() > 8192 {
				table = HashMap::new();
			}
		}
		if !unknown.is_empty() {
			for (n, was) in unknown {
				let now = now_bytes[n.0 as usize];
				self.before[n.0 as usize] = now;
				let mut at = t.parent[n.0 as usize];
				while at.is_some() {
					let before = &mut self.before[at.0 as usize];
					*before = before.saturating_sub(was).saturating_add(now);
					at = t.parent[at.0 as usize];
				}
			}
			for i in 1..t.len() {
				if uncertain[t.parent[i].0 as usize] {
					uncertain[i] = true;
					self.before[i] = now_bytes[i];
				}
			}
		}
		for i in retained..t.len() {
			if i % 16384 == 0 {
				m.check()?;
			}
			if !self.hidden[i] && !t.flags[i].contains(Flags::IS_DIR) {
				let delta = now_bytes[i].saturating_sub(self.before[i]);
				let sum = if prev[i].is_some() {
					&mut self.expanded_bytes
				} else {
					&mut self.added_bytes
				};
				*sum = sum.saturating_add(delta);
			}
		}
		self.removed = Arc::new(removed);
		self.vanished.sort_unstable_by_key(|item| std::cmp::Reverse(item.2));
		Ok(())
	}

	pub fn name(&self, id: Id) -> &str {
		if self.hidden[id.0 as usize] {
			if i18n::is_ja() { "[非表示]" } else { "[Redacted]" }
		} else if self.t.category[id.0 as usize] == ReclaimCategory::VirtualDiskSlack && self.t.node_name(id) == "[vhdx-unreclaimed-slack]"
		{
			i18n::msg(Msg::StateVhdxSlack)
		} else {
			self.t.node_name(id)
		}
	}

	pub fn path(&self, id: Id) -> String {
		if self.hidden[id.0 as usize] {
			if i18n::is_ja() { "[非表示]".into() } else { "[Redacted]".into() }
		} else if id == Id(0) && !self.t.root_path.is_empty() {
			self.t.root_path.clone()
		} else {
			self.t.node_path(id)
		}
	}

	/// Size of `id` counted the same way as `before`.
	pub fn now(&self, id: Id) -> u64 {
		self.compared.as_ref().unwrap_or(&self.t.allocated_bytes)[id.0 as usize]
	}

	pub fn delta(&self, id: Id) -> i128 {
		let i = id.0 as usize;
		i128::from(self.now(id)) - i128::from(self.before.get(i).copied().unwrap_or(0))
	}

	/// How much of `id` a cleanup can take. Less than its size where temporary files are still in use.
	pub fn removable(&self, id: Id) -> u64 {
		unstorage_core::removable_bytes(&self.t, id)
	}

	pub fn dir(&self, id: Id) -> bool {
		!self.hidden[id.0 as usize] && self.t.flags[id.0 as usize].contains(Flags::IS_DIR)
	}

	pub fn is_unexpanded_vhdx(&self, id: Id) -> bool {
		let idx = id.0 as usize;
		if self.hidden[idx] || self.t.first_child[idx].is_some() || self.t.flags[idx].contains(Flags::IS_DIR) {
			return false;
		}
		self.t.evidence[idx] == ClassificationEvidence::VhdxVirtualDisk
			|| Path::new(self.t.node_name(id))
				.extension()
				.is_some_and(|e| e.eq_ignore_ascii_case("vhdx"))
	}

	/// Everything whose name holds `q`, in the given order.
	#[cfg(test)]
	pub fn search(&self, q: &str, col: usize, desc: bool, m: &Meter) -> Result<Vec<Id>, String> {
		self.search_in(q, col, desc, m, &super::breakdown::Scope::default())
	}

	// Store one decision per interned name, only when cheaper than matching rows directly.
	pub(super) fn matching_symbols(&self, count: usize, m: &Meter, matches_name: impl Fn(&str) -> bool) -> Result<Vec<bool>, String> {
		let t = &self.t;
		let mut hits = Vec::new();
		// A small folder must not pay for matching every name on the drive.
		if count >= t.segments.len() {
			hits.resize(t.segments.len(), false);
			m.phase(3, hits.len() + count);
			for (symbol, name) in t.segments.iter() {
				if symbol.0 % 8192 == 0 {
					m.done.store(symbol.0 as usize, Relaxed);
					m.check()?;
				}
				hits[symbol.0 as usize] = matches_name(name);
			}
		} else {
			m.phase(3, count);
		}
		Ok(hits)
	}
	pub(super) fn search_in(&self, q: &str, col: usize, desc: bool, m: &Meter, scope: &super::breakdown::Scope) -> Result<Vec<Id>, String> {
		let t = &self.t;
		let filters = super::filters::Filters::parse(q)?;
		let count = t.descendant_count[scope.root.0 as usize] as usize;
		let matches_name = |name: &str| scope.accepts_name(name) && filters.matches_name(&name.to_lowercase());
		let hits = self.matching_symbols(count, m, matches_name)?;
		let mut out = Vec::new();
		for (step, n) in super::breakdown::descendants(t, scope.root).enumerate() {
			let i = n.0 as usize;
			let s = t.name[i];
			if step % 16384 == 0 {
				m.check()?;
				m.done.store(step + hits.len(), Relaxed);
			}
			if !self.hidden[i]
				&& hits.get(s.0 as usize).copied().unwrap_or_else(|| matches_name(t.node_name(n)))
				&& (!scope.grouped() || super::breakdown::is_file(self, n))
				&& filters.accepts(self, n)
			{
				out.push(n);
			}
		}
		m.check()?;
		m.phase(4, out.len());
		self.order_checked(&mut out, col, desc, m)?;
		m.check()?;
		Ok(out)
	}

	/// Sorts by name, size, date or growth. Upper and lower case count as the same.
	pub fn order(&self, v: &mut [Id], col: usize, desc: bool) {
		v.sort_unstable_by(self.comparator(col, desc));
	}
	pub(super) fn order_checked(&self, v: &mut [Id], col: usize, desc: bool, m: &Meter) -> Result<(), String> {
		sort_checked(v, m, self.comparator(col, desc))
	}
	fn comparator(&self, col: usize, desc: bool) -> impl Fn(&Id, &Id) -> std::cmp::Ordering {
		let t = &self.t;
		let lower = |n: Id| self.name(n).chars().flat_map(char::to_lowercase);
		move |&a, &b| {
			let (i, j) = (a.0 as usize, b.0 as usize);
			let cmp = match col {
				0 => lower(a).cmp(lower(b)),
				4 => t.mtime_unix_secs[i].cmp(&t.mtime_unix_secs[j]),
				5 => self.delta(a).cmp(&self.delta(b)),
				_ => t.allocated_bytes[i].cmp(&t.allocated_bytes[j]),
			};
			(if desc { cmp.reverse() } else { cmp }).then(i.cmp(&j))
		}
	}
}

/// Limit the delay between cancellation checks without changing comparisons mid-sort.
pub(super) fn sort_checked(ids: &mut [Id], m: &Meter, compare: impl Fn(&Id, &Id) -> std::cmp::Ordering) -> Result<(), String> {
	let mut span = 131_072;
	for chunk in ids.chunks_mut(span) {
		m.check()?;
		chunk.sort_unstable_by(&compare);
	}
	let mut buffer = Vec::new();
	while span < ids.len() {
		for run in ids.chunks_mut(span * 2) {
			m.check()?;
			if run.len() <= span || !compare(&run[span - 1], &run[span]).is_gt() {
				continue;
			}
			buffer.clear();
			buffer.extend_from_slice(&run[..span]);
			let (mut i, mut j) = (0, span);
			while i < span {
				let k = i + j - span;
				if k % 16384 == 0 {
					m.check()?;
				}
				if j == run.len() || !compare(&buffer[i], &run[j]).is_gt() {
					run[k] = buffer[i];
					i += 1;
				} else {
					run[k] = run[j];
					j += 1;
				}
			}
		}
		span *= 2;
	}
	m.check()
}

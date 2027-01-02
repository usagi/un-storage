use super::*;
use library::tr;
pub(super) struct Hit {
	pub record: Record,
	pub label: String,
	pub available: bool,
}
#[derive(Default)]
pub(super) struct Finder {
	key: Option<(usize, String, breakdown::Scope, bool)>,
	pub meter: Option<Arc<Meter>>,
	pub label: String,
	pub records: Option<(String, Vec<Hit>, usize)>,
}
fn count(d: &Data, q: &str, scope: &breakdown::Scope, files: bool, m: &Meter, mut preview: impl FnMut(&str)) -> Result<String, String> {
	let f = filters::Filters::parse(q)?;
	let matches = |name: &str| scope.accepts_name(name) && f.matches_name(&name.to_lowercase());
	let symbols = d.matching_symbols(d.t.descendant_count[scope.root.0 as usize] as usize, m, matches)?;
	let mut total = 0u64;
	let mut hits = 0;
	let mut folders = 0;
	for (i, n) in breakdown::descendants(&d.t, scope.root).enumerate() {
		if i % 4096 == 0 {
			m.check()?;
		}
		let j = n.0 as usize;
		if d.hidden[j] || files && (d.dir(n) || State::is_vhdx_slack_node(d, n)) || scope.grouped() && !breakdown::is_file(d, n) {
			continue;
		}
		if symbols.get(d.t.name[j].0 as usize).copied().unwrap_or_else(|| matches(d.name(n))) && f.accepts(d, n) {
			if hits == 0 && folders == 0 {
				preview(d.name(n));
			}
			if d.dir(n) {
				folders += 1;
			} else {
				total = total.saturating_add(d.t.allocated_bytes[j]);
				hits += 1;
			}
		}
	}
	Ok(format!(
		"{} {} · {}   {} {}",
		disc::grouped(hits),
		tr("ファイル", "files"),
		size(total),
		folders,
		tr("フォルダー", "folders")
	))
}
impl State {
	pub(super) fn preview_query(&mut self, bus: &EventLoopProxy<Answer>) {
		let q = self.input.value().trim();
		if self.editing != Some(Action::Find) || self.finder.records.as_ref().is_some_and(|(query, _, _)| query != q) {
			self.finder.records = None;
		}
		let key = self
			.data
			.as_ref()
			.filter(|_| self.editing == Some(Action::Find) && !q.is_empty())
			.map(|d| (Arc::as_ptr(d) as usize, q.to_owned(), self.find_scope.clone(), self.browsing()));
		if self.finder.key == key {
			return;
		}
		if let Some(old) = self.finder.meter.take() {
			old.scan.cancelled.store(true, Relaxed);
		}
		self.finder.key.clone_from(&key);
		self.finder.label.clear();
		let (Some((_, query, scope, files)), Some(d)) = (key, self.data.clone()) else {
			return;
		};
		self.finder.label = "…".into();
		let m = Arc::new(Meter::default());
		self.finder.meter = Some(m.clone());
		let tx = bus.clone();
		std::thread::spawn(move || {
			std::thread::sleep(std::time::Duration::from_millis(55));
			if m.check().is_ok() {
				let result = count(&d, &query, &scope, files, &m, |name| {
					let _ = tx.send_event(Ok(Output::Live(m.clone(), format!("{name} · …"))));
				})
				.unwrap_or_else(|e| e);
				if m.check().is_ok() {
					let _ = tx.send_event(Ok(Output::Live(m, result)));
				}
			}
		});
	}
	pub(super) fn search_records(&mut self, bus: &EventLoopProxy<Answer>) {
		let q = self.input.value().trim().to_owned();
		if let Err(e) = filters::Filters::parse(&q) {
			self.finder.label = e;
			return;
		}
		let exclude = self.exclude_dot_dirs;
		self.start(bus, tr("保存記録を検索", "Searching records").into(), move |m| {
			let store = RecordStore::for_user().ok_or_else(|| tr("記録なし", "No records").to_owned())?;
			let mut hits = vec![];
			for record in store.latest_per_root().map_err(|e| e.to_string())? {
				m.check()?;
				let result = data::load(&record.path, m)
					.and_then(|t| Data::new_with_options(Arc::new(t), None, m, exclude))
					.and_then(|d| {
						let summary = count(&d, &q, &breakdown::Scope::default(), true, m, |_| {})?;
						let stamp = chrono::DateTime::from_timestamp(record.scanned_at, 0).map_or_else(String::new, |t| {
							t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()
						});
						Ok(format!("{stamp}   {summary}   {}", d.t.root_path))
					});
				m.check()?;
				hits.push(Hit {
					record,
					available: result.is_ok(),
					label: result.unwrap_or_else(|e| e),
				});
			}
			Ok(Output::Across(q, hits))
		});
	}
	pub(super) fn blocks_record_switch(&self) -> bool {
		!self.basket.items().is_empty() || !self.basket.mcp_proposals().is_empty() || self.refresh.is_some() || self.fresh.is_some()
	}
	pub(super) fn open_hit(&mut self, i: usize, bus: &EventLoopProxy<Answer>) {
		if self.blocks_record_switch() {
			return;
		}
		let Some((q, hits, _)) = &self.finder.records else { return };
		let Some(hit) = hits.get(i).filter(|h| h.available) else { return };
		let record = hit.record.clone();
		let exclude = self.exclude_dot_dirs;
		let query = q.clone();
		self.start(bus, hit.label.clone(), move |m| {
			let t = Arc::new(data::load(&record.path, m)?);
			let Some(id) = places::connected(&record, &t) else {
				return Ok(Output::ArchiveView(t));
			};
			let mut loaded = Data::new_with_options(t, None, m, exclude)?;
			loaded.source_id = Some(id);
			let data = Arc::new(loaded);
			let table = library::record_results(&data, query, m)?;
			m.check()?;
			Ok(Output::QuickFiles(data, Box::new(table)))
		});
	}
}

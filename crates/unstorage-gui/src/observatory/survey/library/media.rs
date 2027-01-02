//! Local, bounded media review. Similarity never feeds the exact-copy policy.
use super::*;
use image::RgbaImage;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::observatory::survey) enum Lens {
	All,
	Similar,
	Burst,
	Videos,
	Long,
	Sessions,
	Year,
	Month,
	Day,
}
use Lens::{All, Burst, Day, Long, Month, Sessions, Similar, Videos, Year};
#[derive(Default)]
pub(super) struct Board {
	pub groups: Vec<Group>,
	pub group: usize,
	pub wanted: Vec<Id>,
	pub cache: HashMap<Id, Option<Preview>>,
	pub capacity: usize,
	pub large: bool,
	pub compare: Vec<Id>,
	pub zoom: u32,
	focus: Option<(f32, f32)>,
	panned: bool,
	pub skipped: usize,
	pub decoder: bool,
}
pub(super) struct Group {
	label: String,
	start: usize,
	end: usize,
	bytes: u64,
}
pub(super) struct Preview {
	frames: Vec<RgbaImage>,
	details: String,
	seconds: f64,
	taken: Option<chrono::NaiveDateTime>,
}
pub(in crate::observatory::survey) struct Loaded(pub Arc<()>, pub Id, pub(super) Option<Preview>);
pub(super) fn movie(d: &Data, n: Id) -> bool {
	matches!(category(d, n), Some("Videos"))
		|| matches!(
			ext(d, n).to_ascii_lowercase().as_str(),
			"m4v" | "mts" | "m2ts" | "flv" | "avi" | "mkv" | "webm" | "mov" | "mp4"
		)
}
pub(super) fn media(d: &Data, n: Id) -> bool {
	movie(d, n)
		|| matches!(
			ext(d, n).to_ascii_lowercase().as_str(),
			"jpg" | "jpeg" | "png" | "webp" | "heic" | "heif" | "avif" | "nef" | "cr2" | "arw" | "dng"
		)
}
pub(super) fn decode(d: &Data, n: Id, detail: bool) -> Option<Preview> {
	let path = PathBuf::from(d.path(n));
	let mark = FileMark::scanned(&d.t, n).ok()?;
	let item = if movie(d, n) || matches!(ext(d, n).to_ascii_lowercase().as_str(), "avif" | "heic" | "heif") {
		let clip = video::decode(&path, !movie(d, n))?;
		Preview {
			frames: clip.frames,
			details: clip.details,
			seconds: clip.duration,
			taken: None,
		}
	} else {
		let (img, w, h, taken, camera) = photos::photo(d, n, detail)?;
		let detail = sharpness(&img);
		Preview {
			frames: vec![img],
			details: format!("{w}×{h}  {camera}  {} {detail}", tr("輪郭", "Edge")),
			seconds: 0.,
			taken,
		}
	};
	mark.check(&path).ok()?;
	Some(item)
}
fn sharpness(img: &RgbaImage) -> u64 {
	let gray = image::imageops::grayscale(&image::imageops::thumbnail(img, 160, 120));
	let l = |x, y| i32::from(gray.get_pixel(x, y)[0]);
	let mut sum = 0u64;
	for y in 1..119 {
		for x in 1..159 {
			let diff = l(x, y) * 4 - l(x - 1, y) - l(x + 1, y) - l(x, y - 1) - l(x, y + 1);
			sum += u64::from(diff.unsigned_abs().pow(2));
		}
	}
	sum / (158 * 118)
}
fn signature(img: &RgbaImage) -> (u64, [u8; 3]) {
	let small = image::imageops::thumbnail(img, 9, 8);
	let mut bits = 0;
	let mut sums = [0u32; 3];

	for row in small.rows() {
		let mut last = None;
		for pix in row {
			let mut lum = 0;
			for (sum, &v) in sums.iter_mut().zip(&pix.0) {
				*sum += u32::from(v);
				lum += u32::from(v);
			}
			if let Some(prev) = last {
				bits = (bits << 1) | u64::from(lum > prev);
			}
			last = Some(lum);
		}
	}
	(bits, sums.map(|s| (s / 72) as u8))
}
#[derive(Clone)]
struct Sample {
	hashes: Vec<(u64, [u8; 3])>,
	time: i64,
	duration: f64,
}
impl Sample {
	fn close(&self, other: &Self, burst: bool) -> bool {
		self.hashes.len() == other.hashes.len()
			&& (self.duration == 0.) == (other.duration == 0.)
			&& (self.duration - other.duration).abs() <= 1.5
			&& (!burst || self.time.abs_diff(other.time) <= 8)
			&& self.hashes.iter().zip(&other.hashes).all(|((a, x), (b, y))| {
				(a ^ b).count_ones() <= if burst { 15 } else { 7 } && x.iter().zip(y).all(|(l, r)| l.abs_diff(*r) < 28)
			})
	}
}
fn date(d: &Data, n: Id, taken: Option<chrono::NaiveDateTime>) -> Option<chrono::NaiveDateTime> {
	let stamp = d.t.mtime_unix_secs[n.0 as usize];
	taken.or_else(|| {
		(stamp > 0).then_some(
			chrono::DateTime::from_timestamp(stamp, 0)?
				.with_timezone(&chrono::Local)
				.naive_local(),
		)
	})
}
pub(super) fn build(d: &Data, t: &mut Table, lens: Lens, m: &Meter) -> Result<(), String> {
	let b = &mut t.board;
	b.decoder = video::available();
	let mut groups = std::collections::BTreeMap::<String, Vec<Id>>::new();
	let mut samples = Vec::<Sample>::new();
	let mut buckets = HashMap::<(usize, u8), Vec<usize>>::new();
	m.phase(3, t.rows.len());
	if matches!(lens, All | Videos) {
		t.rows
			.sort_unstable_by_key(|n| std::cmp::Reverse(d.t.mtime_unix_secs[n.0 as usize]));
		return m.check();
	}
	if matches!(lens, Similar | Burst) && t.rows.len() > 100_000 {
		return Err(tr(
			"類似比較は10万件までです。対象フォルダーを絞ってください。",
			"Choose a smaller folder for similarity (100,000 files maximum).",
		)
		.into());
	}
	let mut sessions = Vec::new();
	for (i, n) in std::mem::take(&mut t.rows).into_iter().enumerate() {
		m.check()?;
		m.done.store(i, Relaxed);
		let label = match lens {
			Year | Month | Day => {
				let path = PathBuf::from(d.path(n));
				let taken = if !movie(d, n) && FileMark::scanned(&d.t, n).is_ok() {
					rules::taken_time(&path)
				} else {
					None
				};
				date(d, n, taken).map_or_else(
					|| "—".into(),
					|v| {
						v.format(match lens {
							Year => "%Y",
							Month => "%Y-%m",
							_ => "%Y-%m-%d",
						})
						.to_string()
					},
				)
			}
			Long => {
				let path = PathBuf::from(d.path(n));
				let seconds = FileMark::scanned(&d.t, n).ok().and_then(|mark| {
					let v = video::duration(&path)?;
					mark.check(&path).ok()?;
					Some(v)
				});
				match seconds {
					Some(v) if v >= 1800. => t.rows.push(n),
					None => b.skipped += 1,
					_ => {}
				}
				continue;
			}
			Sessions => {
				sessions.push(n);
				continue;
			}
			_ => {
				let Some(preview) = decode(d, n, false) else {
					b.skipped += 1;
					continue;
				};
				let sample = Sample {
					hashes: preview.frames.iter().map(signature).collect(),
					time: date(d, n, preview.taken).map_or(0, |v| v.and_utc().timestamp()),
					duration: preview.seconds,
				};
				if lens == Burst && sample.time == 0 {
					continue;
				}
				let hash = sample.hashes[0].0;
				let keys = (0..8).map(|k| (k, (hash >> (k * 8)) as u8));
				let found = keys
					.clone()
					.filter_map(|k| buckets.get(&k))
					.flat_map(|ids| ids.iter().rev().take(64))
					.find(|&&j| sample.close(&samples[j], lens == Burst));
				let id = if let Some(&j) = found {
					j
				} else {
					let j = samples.len();
					for k in keys {
						buckets.entry(k).or_default().push(j);
					}
					samples.push(sample);
					j
				};
				format!("#{}", id + 1)
			}
		};
		groups.entry(label).or_default().push(n);
	}
	if lens == Long {
		t.rows.sort_unstable_by_key(|n| std::cmp::Reverse(d.t.logical_bytes[n.0 as usize]));
		return Ok(());
	}
	sessions.sort_unstable_by_key(|&n| (parent(d, n).0, d.t.mtime_unix_secs[n.0 as usize]));
	let mut session = String::new();
	let mut previous = None;
	for n in sessions {
		let stamp = d.t.mtime_unix_secs[n.0 as usize];
		if stamp <= 0 {
			b.skipped += 1;
			continue;
		}
		if !previous.is_some_and(|(p, s)| p == parent(d, n) && stamp.abs_diff(s) <= 3600) {
			session = format!("{} · {} #{}", presentation::cell(d, n, 3), d.name(parent(d, n)), n.0);
		}
		groups.entry(session.clone()).or_default().push(n);
		previous = Some((parent(d, n), stamp));
	}
	for (label, ids) in groups.into_iter().rev() {
		if matches!(lens, Similar | Burst | Sessions) && ids.len() < 2 {
			continue;
		}
		let bytes = ids.iter().fold(0u64, |s, n| s.saturating_add(d.t.logical_bytes[n.0 as usize]));
		let start = t.rows.len();
		t.rows.extend(ids);
		b.groups.push(Group {
			label,
			start,
			end: t.rows.len(),
			bytes,
		});
	}
	Ok(())
}

impl Files {
	pub(in crate::observatory::survey) fn comparison(&self) -> Option<&[Id]> {
		let ids = &self.current.board.compare;
		(!ids.is_empty()).then_some(ids.as_slice())
	}
	pub(in crate::observatory::survey) fn receive_media(&mut self, Loaded(token, n, preview): Loaded) {
		self.loading = false;
		let b = &mut self.current.board;
		if Arc::ptr_eq(&token, &self.token) && b.wanted.contains(&n) {
			b.cache.insert(n, preview);
		}
	}
	pub(in crate::observatory::survey) fn preview_bytes(&self) -> usize {
		self.current
			.board
			.cache
			.values()
			.flatten()
			.flat_map(|p| &p.frames)
			.map(|f| f.as_raw().len())
			.sum::<usize>()
			+ self.current.gallery.bytes()
	}
	pub(in crate::observatory::survey) fn purge(&mut self) {
		self.token = Arc::new(());
		self.current.board.cache.clear();
		self.current.gallery.clear();
	}
}
impl State {
	pub(super) fn request_media(&mut self, bus: &EventLoopProxy<Answer>) {
		let b = &self.files.current.board;
		let Some(&n) = b.wanted.iter().find(|n| !b.cache.contains_key(n)) else {
			return;
		};
		let Some(d) = self.data.clone() else {
			return;
		};
		let detail = !b.compare.is_empty();
		let token = self.files.token.clone();
		let tx = bus.clone();
		match std::thread::Builder::new().name("media-preview".into()).spawn(move || {
			let item = decode(&d, n, detail);
			let _ = tx.send_event(Ok(Output::Media(Loaded(token, n, item))));
		}) {
			Ok(_) => self.files.loading = true,
			Err(e) => self.notice = e.to_string(),
		}
	}
	pub(super) fn board_action(&mut self, cmd: Cmd) {
		let b = &mut self.files.current.board;
		match cmd {
			Cmd::Scale => b.large = !b.large,
			Cmd::Zoom => {
				b.zoom = (b.zoom + 1) % 3;
				if b.zoom == 0 {
					b.focus = None;
				}
			}
			Cmd::Inspect => {
				if b.compare.is_empty() {
					let mut ids: Vec<_> = self
						.rows
						.iter()
						.copied()
						.filter(|n| self.selection.many.contains(n) || self.selected == Some(*n))
						.take(5)
						.collect();
					if !(2..=4).contains(&ids.len()) {
						self.notice = tr("Ctrl で 2〜4 件選択してください", "Ctrl-select 2–4 items").into();
						return;
					}
					b.cache.clear();
					self.files.token = Arc::new(());
					b.compare.append(&mut ids);
				} else {
					b.cache.clear();
					self.files.token = Arc::new(());
					b.compare.clear();
					b.zoom = 0;
					b.focus = None;
				}
			}
			Cmd::Page(delta) => {
				let step = if let Some(gr) = b.groups.get(b.group) {
					b.capacity.min(if delta > 0 {
						gr.end.saturating_sub(self.offset)
					} else {
						(self.offset.saturating_sub(gr.start)).max(1)
					})
				} else {
					self.page
				};
				self.offset = if delta < 0 {
					self.offset.saturating_sub(step)
				} else {
					self.offset.saturating_add(step)
				};
				self.reveal = false;
			}
			Cmd::Group(delta) => {
				b.cache.clear();
				self.files.token = Arc::new(());
				b.compare.clear();
				if let Some(group) = b.groups.get(b.group.saturating_add_signed(delta)) {
					self.offset = group.start;
					self.selected = None;
					self.selection = list::Selection::default();
					self.reveal = false;
				}
			}
			_ => {}
		}
	}
}

impl State {
	pub(in crate::observatory::survey) fn focus_frame(&mut self, index: usize, x: f32, y: f32, drag: bool) {
		let Some(&(rect, Action::Files(Cmd::Focus(hit)))) = self.hits.get(index) else {
			return;
		};
		let b = &mut self.files.current.board;
		if hit != index || b.compare.is_empty() || rect.w <= 0. || rect.h <= 0. {
			return;
		}
		if !drag && b.panned {
			return;
		}
		if drag && (b.zoom == 0 || (x == 0. && y == 0.)) {
			return;
		}
		let scale = (1 << b.zoom) as f32;
		let (cx, cy) = b.focus.unwrap_or((0.5, 0.5));
		let offset = |at: f32, start: f32, width: f32| if drag { -at / width } else { (at - start) / width - 0.5 };
		if !drag {
			b.zoom = (b.zoom + 1).min(2);
		}
		let limit = 0.5 / (1 << b.zoom) as f32;
		let clamp = |v: f32| v.clamp(limit, 1. - limit);
		b.focus = Some((
			clamp(cx + offset(x, rect.x, rect.w) / scale),
			clamp(cy + offset(y, rect.y, rect.h) / scale),
		));
		b.panned = drag;
	}
	pub(in crate::observatory::survey) fn begin_pan(&mut self) {
		self.files.current.board.panned = false;
	}
	pub(super) fn draw_board(&mut self, c: &mut Canvas<'_>, w: f32, bottom: f32, d: &Data, lens: Lens, p: Palette) {
		let root = self.files.root();
		let comparing = !self.files.current.board.compare.is_empty();
		let mut x = 22.;
		for (kind, label, width) in [
			(All, tr("すべて", "All"), 58.),
			(Year, tr("年", "Year"), 54.),
			(Month, tr("月", "Month"), 62.),
			(Day, tr("日", "Day"), 52.),
			(Similar, tr("類似候補", "Similar"), 88.),
			(Burst, tr("連写", "Burst"), 66.),
			(Videos, tr("動画", "Video"), 68.),
			(Long, tr("30分以上", "30 min+"), 90.),
			(Sessions, tr("収録単位", "Sessions"), 96.),
		] {
			self.tool(
				c,
				area(x, 134., width, 28.),
				Cmd::Open(root, Mode::Media(kind)),
				label,
				lens == kind,
				p,
			);
			x += width + 4.;
		}
		self.tool(
			c,
			area(x, 134., 96., 28.),
			Cmd::Inspect,
			if comparing {
				tr("一覧", "Grid")
			} else {
				tr("比較 2–4", "Compare")
			},
			comparing,
			p,
		);
		let b = &self.files.current.board;
		let large = b.large;
		let zoom = b.zoom;
		self.tool(
			c,
			area(x + 100., 134., 76., 28.),
			if comparing { Cmd::Zoom } else { Cmd::Scale },
			if comparing {
				["1×", "2×", "4×"][zoom as usize]
			} else if large {
				tr("小さく", "Small")
			} else {
				tr("大きく", "Large")
			},
			large,
			p,
		);
		let h = (bottom - 206.).max(92.);
		let cols = if comparing {
			2
		} else {
			((w - 52.) / if large { 352. } else { 224. }) as usize
		}
		.clamp(1, 6);
		let rows = if comparing {
			self.files.current.board.compare.len().div_ceil(2)
		} else {
			(h / if large { 232. } else { 156. }) as usize
		}
		.clamp(1, 3);
		let capacity = cols * rows;
		self.page = if self.files.current.board.groups.is_empty() { capacity } else { 1 };
		if std::mem::take(&mut self.reveal) {
			self.reveal_selected();
		}
		self.clamp();
		let b = &mut self.files.current.board;
		b.capacity = capacity;
		let mut end = self.rows.len();
		let mut info = match lens {
			Similar | Burst => tr(
				"見た目の候補 · 完全一致は「重複を探す」",
				"Visual candidates · Use Duplicates for exact matches",
			),
			Year | Month | Day => tr("撮影日優先 · なければ更新日", "Taken, otherwise modified"),
			Sessions => tr("同じ場所 · 更新間隔 1時間以内", "Same folder · modified within 1 h"),
			_ => tr("Ctrl で 2〜4 件を選んで比較", "Ctrl-select 2–4 items to compare"),
		}
		.to_string();
		if !b.groups.is_empty() {
			b.group = b.groups.partition_point(|g| g.start <= self.offset).saturating_sub(1);
			let gr = &b.groups[b.group];
			end = gr.end;
			info = format!(
				"{} / {}   {}   ·   {}   {}    {info}",
				b.group + 1,
				b.groups.len(),
				gr.label,
				gr.end - gr.start,
				size(gr.bytes)
			);
		}
		if comparing {
			info = tr(
				"画像をクリックして同じ位置を拡大 · ドラッグで一緒に移動",
				"Click a detail to zoom together · Drag to pan both views",
			)
			.into();
		}
		if b.skipped > 0 {
			info = format!("{} {}   {info}", tr("未解析", "Skipped"), b.skipped);
		}
		if !b.decoder
			&& (matches!(lens, Videos | Long | Sessions | Similar)
				|| lens == All && self.rows.iter().skip(self.offset).take(capacity).any(|&n| movie(d, n)))
		{
			info = format!(
				"{}   {info}",
				tr("動画には FFmpeg が必要 · 取扱説明書参照", "Videos need FFmpeg · See manual")
			);
		}
		b.wanted = if comparing {
			b.compare.clone()
		} else {
			self.rows[self.offset..end.min(self.offset + capacity)].to_vec()
		};
		b.cache.retain(|id, _| b.wanted.contains(id));
		let prev = b.group > 0;
		let next = b.group + 1 < b.groups.len();
		text(c, 24., 170., w - 270., 13., p.mint, info, 0.);
		for (i, (cmd, label, enabled)) in [
			(Cmd::Group(-1), "‹", prev),
			(Cmd::Group(1), "›", next),
			(Cmd::Page(-1), "←", self.offset > 0),
			(Cmd::Page(1), "→", self.offset + capacity < end || next),
		]
		.into_iter()
		.enumerate()
		{
			if enabled && !comparing {
				self.tool(c, area(w - 238. + i as f32 * 53., 166., 49., 28.), cmd, label, false, p);
			}
		}
		let width = (w - 46.) / cols as f32;
		let height = h / rows as f32;
		let b = &self.files.current.board;
		for (i, &n) in b.wanted.iter().enumerate() {
			let r = area(
				24. + (i % cols) as f32 * width,
				200. + (i / cols) as f32 * height,
				width - 8.,
				height - 6.,
			);
			let picked = self.selected == Some(n) || self.selection.many.contains(&n);
			self.hits.push((r, Action::Row(n)));
			c.rect(r, 9., if picked { p.sel } else { p.raised }, 0.);
			if picked || self.hover == Some(Action::Row(n)) {
				c.rect(r, 9., p.accent, 1.6);
			}
			let y = r.bottom() - 58.;
			let mut meta = "…".to_string();
			if let Some(item) = b.cache.get(&n) {
				if let Some(item) = item {
					meta.clone_from(&item.details);
					let fw = (r.w - 12.) / item.frames.len() as f32;
					for (j, img) in item.frames.iter().enumerate() {
						let frame = area(r.x + 6. + j as f32 * fw, r.y + 4., fw - 2., y - r.y - 6.);
						if let Some(hit) = blit(c, img, frame, if comparing { zoom } else { 0 }, b.focus)
							&& comparing
						{
							self.hits.push((hit, Action::Files(Cmd::Focus(self.hits.len()))));
						}
					}
				} else {
					meta = tr("プレビュー不可", "No preview").into();
				}
			}
			let ink = if self.basket_exact.contains_key(&n) { p.mint } else { p.ink };
			let title = if comparing || self.hover == Some(Action::Row(n)) {
				draw::fit_path_middle(c, &d.path(n), 13., r.w - 18.)
			} else {
				draw::fit_path_middle(c, d.name(n), 13., r.w - 18.)
			};
			text(c, r.x + 8., y, r.w - 16., 13., ink, title, 0.);
			text(c, r.x + 8., y + 19., r.w - 16., 11., p.blue, meta, 0.);
			let date = b
				.cache
				.get(&n)
				.and_then(|v| v.as_ref()?.taken)
				.map_or_else(|| presentation::cell(d, n, 3), |v| v.format("EXIF %Y-%m-%d").to_string());
			text(
				c,
				r.x + 8.,
				y + 36.,
				r.w - 16.,
				11.,
				p.dim,
				format!("{date}   {}", presentation::cell(d, n, 2)),
				0.,
			);
		}
	}
}
fn blit(c: &mut Canvas<'_>, img: &RgbaImage, r: Bounds, zoom: u32, focus: Option<(f32, f32)>) -> Option<Bounds> {
	let (w, h) = (img.width() >> zoom, img.height() >> zoom);
	if w == 0 || h == 0 {
		return None;
	}
	let scale = (r.w / w as f32).min(r.h / h as f32);
	let (tw, th) = (w as f32 * scale, h as f32 * scale);
	let dst = area(r.x + (r.w - tw) / 2., r.y + (r.h - th) / 2., tw, th);
	let crop;
	let src = if zoom == 0 {
		img
	} else {
		let (x, y) = focus.unwrap_or((0.5, 0.5));
		let origin = |at: f32, total: u32, visible: u32| ((at * total as f32) as u32).saturating_sub(visible / 2).min(total - visible);
		crop = image::imageops::crop_imm(img, origin(x, img.width(), w), origin(y, img.height(), h), w, h).to_image();
		&crop
	};
	let _ = c.blit_rgba(src.as_raw(), w as usize, h as usize, dst, 255);
	Some(dst)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn zoom_and_pan_share_the_same_normalized_focus() {
		let mut s = State::default();
		s.files.current.board.compare = vec![Id(1), Id(2)];
		s.hits.push((area(20., 20., 200., 100.), Action::Files(Cmd::Focus(0))));
		s.focus_frame(0, 170., 45., false);
		assert_eq!(s.files.current.board.focus, Some((0.75, 0.25)));
		s.focus_frame(0, 100., -50., true);
		s.focus_frame(0, 120., 70., false);
		assert_eq!(s.files.current.board.focus, Some((0.5, 0.5)));
		assert_eq!(s.files.current.board.zoom, 1);
		s.begin_pan();
		s.focus_frame(0, 220., 120., false);
		assert_eq!(s.files.current.board.zoom, 2);
		s.board_action(Cmd::Zoom);
		assert_eq!(s.files.current.board.focus, None);
	}
}

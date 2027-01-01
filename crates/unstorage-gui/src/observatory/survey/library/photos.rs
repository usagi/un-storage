//! One pair at a time. Decoding runs off the UI thread and never writes a cache.
use super::presentation::cell;
use super::*;
use image::{DynamicImage, ImageDecoder as _, ImageReader, RgbaImage};
use std::io::Read as _;

#[derive(Default)]
pub(super) struct Gallery {
	pairs: Vec<[Id; 2]>,
	index: usize,
	shown: Option<Photos>,
}

pub(in crate::observatory::survey) struct Photos {
	token: Arc<()>,
	ids: [Id; 2],
	pixels: [Option<RgbaImage>; 2],
}

fn thumbnail(d: &Data, id: Id) -> Option<RgbaImage> {
	photo(d, id, false).map(|v| v.0)
}
type ImageDetails = (RgbaImage, u32, u32, Option<chrono::NaiveDateTime>, String);
pub(super) fn photo(d: &Data, id: Id, detail: bool) -> Option<ImageDetails> {
	let path = PathBuf::from(d.path(id));
	let mark = FileMark::scanned(&d.t, id).ok()?;
	let embedded = matches!(ext(d, id).to_ascii_lowercase().as_str(), "nef" | "arw" | "cr2" | "dng");
	if !embedded && d.t.logical_bytes[id.0 as usize] > 64 << 20 {
		return None;
	}
	let mut file = File::open(&path).ok()?;
	if embedded {
		let mut head = Vec::new();
		(&mut file).take(8 << 20).read_to_end(&mut head).ok()?;
		let offset = head.windows(3).position(|v| v == [255, 216, 255])?;
		std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset as u64)).ok()?;
	}
	let mut reader = ImageReader::new(std::io::BufReader::new(file)).with_guessed_format().ok()?;
	let mut limits = image::Limits::default();
	limits.max_image_width = Some(16384);
	limits.max_image_height = Some(16384);
	limits.max_alloc = Some(192 << 20);
	reader.limits(limits);
	let mut decoder = reader.into_decoder().ok()?;
	if decoder.total_bytes() > 160 << 20 {
		return None;
	}
	let orientation = decoder.orientation().ok()?;
	let (w, h) = decoder.dimensions();
	let exif = decoder.exif_metadata().ok().flatten();
	let taken = exif.as_deref().and_then(rules::exif_time);
	let camera = exif
		.as_deref()
		.and_then(|b| rules::exif_ascii(b, true))
		.unwrap_or_default()
		.to_owned();
	let scale = if detail { 3 } else { 1 };
	let mut photo = DynamicImage::from_decoder(decoder).ok()?.thumbnail(384 * scale, 320 * scale);
	photo.apply_orientation(orientation);
	mark.check(&path).ok()?;
	Some((photo.into_rgba8(), w, h, taken, camera))
}

impl Gallery {
	pub(super) fn bytes(&self) -> usize {
		self.shown
			.iter()
			.flat_map(|p| p.pixels.iter().flatten())
			.map(|img| img.as_raw().len())
			.sum()
	}
	pub(super) fn clear(&mut self) {
		self.shown = None;
	}
	pub(super) fn active(&self) -> bool {
		!self.pairs.is_empty()
	}
	pub(super) fn build(d: &Data, rows: &[Id], copies: &HashMap<Id, usize>) -> Self {
		let mut pairs = vec![];
		for group in rows.chunk_by(|a, b| copies[a] == copies[b]) {
			if group
				.iter()
				.any(|&n| breakdown::kind(&ext(d, n).to_ascii_lowercase()) == Msg::KindImage)
			{
				for &other in &group[1..] {
					pairs.push([group[0], other]);
				}
			}
		}
		Self { pairs, ..Self::default() }
	}
	fn pair(&self) -> Option<[Id; 2]> {
		self.pairs.get(self.index).copied()
	}
}

impl Files {
	pub(in crate::observatory::survey) fn focus_photo(&mut self, n: Id) {
		let t = &mut self.current;
		let g = &mut t.gallery;
		if g.pair().is_some_and(|p| p.contains(&n)) {
			return;
		}
		let Some(&group) = t.copies.get(&n) else {
			return;
		};
		let i = g.pairs.partition_point(|p| t.copies[&p[0]] < group);
		if let Some(pos) = g.pairs[i..]
			.iter()
			.take_while(|p| t.copies[&p[0]] == group)
			.position(|p| p.contains(&n))
		{
			g.index = i + pos;
		}
	}
	pub(in crate::observatory::survey) fn accept_photos(&mut self, photos: Photos) {
		self.loading = false;
		let g = &mut self.current.gallery;
		if Arc::ptr_eq(&photos.token, &self.token) && g.pair() == Some(photos.ids) {
			g.shown = Some(photos);
		}
	}
}

impl State {
	pub(in crate::observatory::survey) fn request_photos(&mut self, bus: &EventLoopProxy<Answer>) {
		if !self.browsing() || self.files.loading || self.files.panel.is_some() || self.job.is_some() {
			return;
		}
		if matches!(self.files.current.view.mode, Mode::Media(_)) {
			self.request_media(bus);
			return;
		}
		let g = &self.files.current.gallery;
		let Some(ids) = g.pair() else {
			return;
		};
		if g.shown.as_ref().is_some_and(|v| v.ids == ids) {
			return;
		}
		let Some(d) = self.data.clone() else {
			return;
		};
		let token = self.files.token.clone();
		let tx = bus.clone();
		let task = std::thread::Builder::new().name("photo-preview".into()).spawn(move || {
			let pixels = ids.map(|n| thumbnail(&d, n));
			let _ = tx.send_event(Ok(Output::Photos(Photos { token, ids, pixels })));
		});
		match task {
			Ok(_) => self.files.loading = true,
			Err(e) => self.notice = e.to_string(),
		}
	}

	pub(super) fn change_pair(&mut self, delta: isize) {
		let g = &mut self.files.current.gallery;
		g.index = g.index.saturating_add_signed(delta).min(g.pairs.len().saturating_sub(1));
		if let Some([_, n]) = g.pair() {
			self.select_row(n, false, false);
			self.reveal = true;
		}
	}

	pub(super) fn draw_photos(&mut self, c: &mut Canvas<'_>, w: f32, d: &Data, p: Palette) {
		let g = &self.files.current.gallery;
		let Some(ids) = g.pair() else {
			return;
		};
		let current = g.shown.as_ref().filter(|v| v.ids == ids);
		let (i, len) = (g.index, g.pairs.len());
		let tile = (w - 192.) / 2.;
		for (side, n) in ids.into_iter().enumerate() {
			let x = 24. + side as f32 * (tile + 10.);
			let r = area(x, 169., tile, 120.);
			let act = Action::Row(n);
			self.hits.push((r, act));
			let picked = self.selected == Some(n) || self.selection.many.contains(&n);
			c.rect(r, 9., if picked { p.sel } else { p.raised }, 0.);
			if picked || self.hover == Some(act) {
				c.rect(r, 9., if picked { p.accent } else { p.blue }, 1.4);
			}
			let frame = area(x + 6., 175., 126., 108.);
			c.rect(frame, 6., p.bg, 0.);
			if let Some(img) = current.and_then(|v| v.pixels[side].as_ref()) {
				let (iw, ih) = img.dimensions();
				let scale = (frame.w / iw as f32).min(frame.h / ih as f32);
				let (tw, th) = (iw as f32 * scale, ih as f32 * scale);
				let dst = area(frame.x + (frame.w - tw) / 2., frame.y + (frame.h - th) / 2., tw, th);
				let _ = c.blit_rgba(img.as_raw(), iw as usize, ih as usize, dst, 255);
			} else {
				text(
					c,
					frame.x,
					216.,
					frame.w,
					12.,
					p.dim,
					if current.is_none() {
						"…"
					} else {
						tr("プレビュー不可", "No preview")
					},
					0.5,
				);
			}
			let (left, width) = (x + 146., tile - 156.);
			let label = draw::fit_path_middle(c, d.name(n), 15., width);
			text(c, left, 181., width, 15., p.ink, label, 0.);
			let dir = draw::fit_path_middle(c, &d.path(parent(d, n)), 12., width);
			text(c, left, 212., width, 12., p.blue, dir, 0.);
			text(
				c,
				left,
				239.,
				width,
				12.,
				p.dim,
				format!("{}    {}", cell(d, n, 3), cell(d, n, 2)),
				0.,
			);
			text(
				c,
				left,
				262.,
				width,
				12.,
				if self.basket_exact.contains_key(&n) { p.mint } else { p.accent },
				if self.basket_exact.contains_key(&n) {
					tr("バスケット内", "In Basket")
				} else if picked {
					tr("選択中", "Selected")
				} else {
					tr("クリックして選択", "Click to select")
				},
				0.,
			);
		}
		let x = w - 154.;
		text(
			c,
			x,
			178.,
			130.,
			14.,
			p.mint,
			format!("{} #{}", tr("写真", "Photo"), self.files.current.copies[&ids[0]]),
			0.5,
		);
		text(c, x, 207., 130., 13., p.ink, format!("{} / {len}", i + 1), 0.5);
		if i > 0 {
			self.tool(c, area(x + 6., 242., 54., 34.), Cmd::Pair(-1), "←", false, p);
		}
		if i + 1 < len {
			self.tool(c, area(x + 70., 242., 54., 34.), Cmd::Pair(1), "→", false, p);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	struct Fixture(PathBuf);
	impl Drop for Fixture {
		fn drop(&mut self) {
			fs::remove_dir_all(&self.0).unwrap();
		}
	}

	#[test]
	fn bounded_previews_and_stale_results() {
		let path = std::env::temp_dir().join(format!("storage-photo-test-{}", std::process::id()));
		fs::create_dir(&path).unwrap();
		let _guard = Fixture(path.clone());
		let image = image::RgbImage::from_pixel(600, 300, image::Rgb([23, 112, 165]));
		for name in ["a.jpg", "b.png", "c.webp"] {
			image.save(path.join(name)).unwrap();
		}
		for name in ["a-copy.jpg", "a2.jpg"] {
			fs::copy(path.join("a.jpg"), path.join(name)).unwrap();
		}
		fs::write(path.join("broken.jpg"), b"not an image").unwrap();
		let m = Meter::default();
		let tree = data::open_any_target(&path, &m, FileTableUse::Never).unwrap();
		let d = Data::new(Arc::new(tree), None, &m).unwrap();
		let id = |name| d.t.resolve_subpath(name).unwrap();
		for name in ["a.jpg", "b.png", "c.webp"] {
			let preview = thumbnail(&d, id(name)).unwrap();
			assert_eq!(preview.dimensions(), (384, 192));
		}
		assert!(thumbnail(&d, id("broken.jpg")).is_none());
		let table = build(
			&d,
			View {
				mode: Mode::Duplicates,
				..View::default()
			},
			&[],
			&m,
		)
		.unwrap();
		assert_eq!(table.gallery.pairs.len(), 2);
		let mut files = Files {
			current: table,
			..Files::default()
		};
		let first = files.current.gallery.pairs[0];
		let next = files.current.gallery.pairs[1];
		assert_eq!(first[0], next[0]);
		files.focus_photo(next[1]);
		assert_eq!(files.current.gallery.pair(), Some(next));
		files.accept_photos(Photos {
			token: files.token.clone(),
			ids: first,
			pixels: [None, None],
		});
		assert!(files.current.gallery.shown.is_none());
		files.accept_photos(Photos {
			token: Arc::new(()),
			ids: next,
			pixels: [None, None],
		});
		assert!(files.current.gallery.shown.is_none());
		files.accept_photos(Photos {
			token: files.token.clone(),
			ids: next,
			pixels: [None, None],
		});
		assert!(files.current.gallery.shown.is_some());
		fs::write(path.join("a.jpg"), b"changed").unwrap();
		assert!(thumbnail(&d, id("a.jpg")).is_none());
	}
}

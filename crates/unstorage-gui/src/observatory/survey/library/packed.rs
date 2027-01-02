//! Compare relative file names and contents without constructing a destination from archive data.
use super::*;
use sha2::{Digest, Sha256};
use std::{
	collections::BTreeMap,
	fs::File,
	io::{Read, Seek, SeekFrom},
	time::Instant,
};

const LIMIT: usize = 10_000;
const SIZE: u64 = 1 << 30;
#[derive(Default)]
pub(in crate::observatory::survey) struct Report {
	name: String,
	counts: [usize; 4],
	rows: Vec<(usize, String)>,
}
fn invalid() -> String {
	tr(
		"ZIP 照合未完了。形式・名前・暗号化・読み取り・上限を確認してください",
		"ZIP comparison incomplete. Check format, names, encryption, access and limits",
	)
	.into()
}
fn io(e: impl std::fmt::Display) -> String {
	format!("{} ({e})", invalid())
}
struct Budget<'a> {
	meter: &'a Meter,
	start: Instant,
}
impl Budget<'_> {
	fn check(&self) -> Result<(), String> {
		self.meter.check()?;
		if self.start.elapsed().as_secs() >= 30 {
			return Err(invalid());
		}
		Ok(())
	}
	fn hash(&self, mut input: impl Read, len: u64) -> Result<[u8; 32], String> {
		let mut digest = Sha256::new();
		let mut buf = vec![0; 65536];
		let mut left = len;
		loop {
			self.check()?;
			let n = input.read(&mut buf).map_err(io)?;
			if n == 0 {
				break;
			}
			left = left.checked_sub(n as u64).ok_or_else(invalid)?;
			digest.update(&buf[..n]);
		}
		if left != 0 {
			return Err(invalid());
		}
		Ok(digest.finalize().into())
	}
}
// Bound the central directory before allocating the archive index. Classic single-disk ZIP only.
fn index(file: &mut File) -> Result<usize, String> {
	let len = file.metadata().map_err(io)?.len();
	if !(22..=SIZE).contains(&len) {
		return Err(invalid());
	}
	let mut tail = vec![0; len.min(65557) as usize];
	file.seek(SeekFrom::Start(len - tail.len() as u64)).map_err(io)?;
	file.read_exact(&mut tail).map_err(io)?;
	let at = tail.windows(4).rposition(|x| x == b"PK\x05\x06").ok_or_else(invalid)?;
	let end = &tail[at..];
	if end.len() < 22
		|| end[4..8] != [0; 4]
		|| end[8..10] != end[10..12]
		|| end.len() != 22 + usize::from(u16::from_le_bytes([end[20], end[21]]))
	{
		return Err(invalid());
	}
	let n = usize::from(u16::from_le_bytes([end[10], end[11]]));
	let size = u32::from_le_bytes(end[12..16].try_into().unwrap());
	let offset = u32::from_le_bytes(end[16..20].try_into().unwrap());
	if n == 0 || n > LIMIT || size > 8 << 20 || u64::from(offset) + u64::from(size) != len - end.len() as u64 {
		return Err(invalid());
	}
	file.rewind().map_err(io)?;
	Ok(n)
}
fn validate(name: &str) -> Result<(), String> {
	if name.len() > 1024
		|| name.split('/').count() > 32
		|| name.contains(['\\', ':', '�'])
		|| name.chars().any(char::is_control)
		|| name.split('/').any(|x| x.is_empty() || x.ends_with(['.', ' ']))
	{
		return Err(invalid());
	}
	Ok(())
}
type Contents = BTreeMap<String, [u8; 32]>;
fn folder(root: &Path, b: &Budget<'_>) -> Result<Contents, String> {
	let mut stack = vec![(root.to_owned(), String::new())];
	let mut contents = Contents::new();
	let mut bytes = 0;
	let mut count = 0;
	while let Some((dir, prefix)) = stack.pop() {
		plain_folder(&dir)?;
		for entry in fs::read_dir(&dir).map_err(io)? {
			b.check()?;
			count += 1;
			if count > LIMIT {
				return Err(invalid());
			}
			let entry = entry.map_err(io)?;
			let path = entry.path();
			let name = format!("{prefix}{}", entry.file_name().to_str().ok_or_else(invalid)?);
			validate(&name)?;
			if entry.file_type().map_err(io)?.is_dir() {
				stack.push((path, format!("{name}/")));
				continue;
			}
			let mark = FileMark::current(&path)?;
			let file = File::open(&path).map_err(io)?;
			let len = file.metadata().map_err(io)?.len();
			if len > SIZE - bytes {
				return Err(invalid());
			}
			bytes += len;
			contents.insert(name, b.hash(file, len)?);
			mark.check(&path)?;
		}
	}
	Ok(contents)
}
fn compare(path: &Path, root: &Path, m: &Meter) -> Result<Report, String> {
	let b = Budget {
		meter: m,
		start: Instant::now(),
	};
	b.check()?;
	let mark = FileMark::current(path)?;
	let mut file = File::open(path).map_err(io)?;
	let count = index(&mut file)?;
	let mut archive = zip::ZipArchive::new(file).map_err(io)?;
	if archive.len() != count {
		return Err(invalid());
	}
	let mut names = std::collections::HashSet::new();
	let mut packed = Contents::new();
	let mut bytes = 0;
	m.phase(3, count);
	for i in 0..count {
		b.check()?;
		let mut entry = archive.by_index(i).map_err(io)?;
		let raw = entry.name().map_err(io)?;
		let name = raw.strip_suffix('/').unwrap_or(&raw).to_owned();
		validate(&name)?;
		if entry.encrypted()
			|| entry.is_symlink()
			|| entry.name_raw() != raw.as_bytes()
			|| !names.insert(name.to_lowercase())
			|| entry
				.unix_mode()
				.is_some_and(|v| !matches!(v & 0o170_000, 0 | 0o100_000 | 0o040_000))
		{
			return Err(invalid());
		}
		let len = entry.size();
		if entry.is_file() {
			if len > SIZE - bytes {
				return Err(invalid());
			}
			bytes += len;
			packed.insert(name, b.hash(&mut entry, len)?);
		} else if len != 0 {
			return Err(invalid());
		}
		m.done.store(i + 1, Relaxed);
	}
	if packed.is_empty() {
		return Err(invalid());
	}
	let mut disk = folder(root, &b)?;
	mark.check(path)?;
	b.check()?;
	let mut result = Report {
		name: path.display().to_string(),
		..Report::default()
	};
	for (name, hash) in packed {
		let state = match disk.remove(&name) {
			None => 2,
			Some(other) => usize::from(other != hash),
		};
		result.rows.push((state, name));
	}
	result.rows.extend(disk.into_keys().map(|name| (3, name)));
	for (state, _) in &result.rows {
		result.counts[*state] += 1;
	}
	result.rows.sort_by_key(|(state, _)| *state == 0);
	Ok(result)
}
impl State {
	pub(in crate::observatory::survey) fn compare_zip(&mut self, path: PathBuf, bus: &EventLoopProxy<Answer>) {
		let Some(data) = self.data.as_ref() else { return };
		let root = PathBuf::from(data.path(self.files.root()));
		self.start(bus, tr("ZIP と照合", "Compare ZIP").into(), move |m| {
			compare(&path, &root, m).map(Output::Zip)
		});
	}
	pub(in crate::observatory::survey) fn show_zip(&mut self, report: Report) {
		self.phase = AppPhase::Ready;
		self.files.zip = report;
		self.files.panel = Some(Cmd::ZipPage(0));
	}
	pub(super) fn draw_zip(&mut self, c: &mut Canvas<'_>, r: Bounds, p: Palette, at: usize) {
		use super::super::draw::{fit_path_middle, text};
		let labels = [
			tr("一致", "Same"),
			tr("内容違い", "Different"),
			tr("ZIP のみ", "ZIP only"),
			tr("フォルダーのみ", "Folder only"),
		];
		let report = &self.files.zip;
		let x = r.x + 22.;
		let y = r.y + 22.;
		let page = (((r.h - 180.) / 32.) as usize).max(1);
		let count = report.rows.len();
		let end = (at + page).min(count);
		let title = labels
			.iter()
			.zip(report.counts)
			.map(|(l, n)| format!("{l} {n}"))
			.collect::<Vec<_>>()
			.join("     ");
		text(c, x, y, r.w - 150., 18., p.ink, title, 0.);
		let path = fit_path_middle(c, &report.name, 14., r.w - 80.);
		text(c, x, y + 38., r.w - 60., 14., p.dim, path, 0.);
		for (n, (kind, name)) in report.rows[at..end].iter().enumerate() {
			let top = y + 76. + 32. * n as f32;
			text(c, x, top, 156., 14., if *kind == 0 { p.dim } else { p.accent }, labels[*kind], 0.);
			let label = fit_path_middle(c, name, 14., r.w - 226.);
			text(c, x + 160., top, r.w - 210., 14., p.ink, label, 0.);
		}
		let foot = r.bottom() - 56.;
		text(c, x + 140., foot + 9., 245., 14., p.dim, format!("{}–{end} / {count}", at + 1), 0.);
		if at > 0 {
			self.tool(c, area(x, foot, 54., 38.), Cmd::ZipPage(at.saturating_sub(page)), "←", false, p);
		}
		if end < count {
			self.tool(c, area(x + 60., foot, 54., 38.), Cmd::ZipPage(end), "→", false, p);
		}
	}
}

#[test]
fn compare_without_extraction() {
	use std::io::Write;
	let temp = std::env::temp_dir().join(format!("unstorage-zip-{}", std::process::id()));
	fs::create_dir(&temp).unwrap();
	let root = temp.join("dir");
	fs::create_dir(&root).unwrap();
	let path = temp.join("check.zip");
	let create = |names: &[&str]| {
		let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
		for name in names {
			zip.start_file(
				*name,
				zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
			)
			.unwrap();
			zip.write_all(b"abc").unwrap();
		}
		zip.finish().unwrap();
	};
	let m = Meter::default();
	create(&["a", "b", "sub/c"]);
	fs::write(root.join("a"), b"abc").unwrap();
	fs::write(root.join("b"), b"abd").unwrap();
	fs::write(root.join("extra"), b"xyz").unwrap();
	assert_eq!(compare(&path, &root, &m).unwrap().counts, [1; 4]);
	assert!(!root.join("sub").exists());
	create(&["a", "A"]);
	assert!(compare(&path, &root, &m).is_err());
	for name in ["../x", "C:/a", "/absolute", "a//b", r"a\b"] {
		assert!(validate(name).is_err());
	}
	create(&["a"]);
	fs::remove_file(root.join("extra")).unwrap();
	fs::remove_file(root.join("b")).unwrap();
	assert_eq!(compare(&path, &root, &m).unwrap().counts, [1, 0, 0, 0]);
	m.scan.cancelled.store(true, Relaxed);
	assert!(compare(&path, &root, &m).is_err());
	fs::remove_dir_all(temp).unwrap();
}

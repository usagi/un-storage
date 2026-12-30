//! Optional, local decoder. Never search the current directory or open playlists.
use super::*;
use image::RgbaImage;
use std::io::Read as _;
use std::process::{Command, Stdio};

fn tool(name: &str) -> Option<PathBuf> {
	let dir = std::env::var_os("UNSTORAGE_FFMPEG_DIR").map(PathBuf::from).or_else(|| {
		#[cfg(windows)]
		{
			std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("ffmpeg/bin"))
		}
		#[cfg(not(windows))]
		{
			Some(PathBuf::from("/usr/bin"))
		}
	})?;
	let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
	(path.is_absolute() && path.is_file()).then_some(path)
}
pub(super) fn available() -> bool {
	tool("ffmpeg").is_some() && tool("ffprobe").is_some()
}

fn run(name: &str, options: &[&str], path: &Path, output: &[&str], limit: usize) -> Option<Vec<u8>> {
	let mut cmd = Command::new(tool(name)?);
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt as _;
		cmd.creation_flags(0x0800_0000);
	}
	let mut child = cmd
		.args([
			"-v",
			"error",
			"-max_alloc",
			"67108864",
			"-protocol_whitelist",
			"file",
			"-format_whitelist",
			"mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,flv,asf,heif",
			"-threads",
			"1",
		])
		.env_remove("FFREPORT")
		.args(options)
		.arg("-i")
		.arg(path)
		.args(output)
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::null())
		.spawn()
		.ok()?;
	let pipe = child.stdout.take()?;
	let reader = std::thread::spawn(move || {
		let mut bytes = vec![];
		pipe.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
		(bytes.len() <= limit).then_some(bytes)
	});
	let start = Instant::now();
	let ok = loop {
		match child.try_wait() {
			Ok(Some(status)) => break status.success(),
			Ok(None) if start.elapsed().as_secs() < 6 => std::thread::sleep(std::time::Duration::from_millis(15)),
			_ => {
				let _ = child.kill();
				let _ = child.wait();
				break false;
			}
		}
	};
	reader.join().ok()?.filter(|_| ok)
}
pub(super) struct Clip {
	pub frames: Vec<RgbaImage>,
	pub duration: f64,
	pub details: String,
}
fn probe(path: &Path, still: bool) -> Option<(String, f64)> {
	let probe = run(
		"ffprobe",
		&[
			"-select_streams",
			"v:0",
			"-show_entries",
			"stream=width,height,avg_frame_rate:format=duration,bit_rate",
			"-of",
			"json",
		],
		path,
		&[],
		16384,
	)?;
	let info: serde_json::Value = serde_json::from_slice(&probe).ok()?;
	let track = &info["streams"][0];
	let (w, h) = (track["width"].as_u64()?, track["height"].as_u64()?);
	if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) || w * h > 40_000_000 {
		return None;
	}
	let num = |key: &str| {
		info["format"][key]
			.as_str()
			.and_then(|s| s.parse::<f64>().ok())
			.filter(|v| v.is_finite() && *v > 0.)
			.unwrap_or_default()
	};
	let duration = num("duration");
	let fps = track["avg_frame_rate"]
		.as_str()
		.and_then(|s| {
			let (a, b) = s.split_once('/')?;
			Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)
		})
		.filter(|n| n.is_finite())
		.unwrap_or_default();
	let details = if still {
		format!("{w}×{h}")
	} else {
		format!("{w}×{h}  {duration:.0}s  {fps:.1}fps  {:.1}Mb/s", num("bit_rate") / 1e6)
	};
	Some((details, duration))
}
pub(super) fn duration(path: &Path) -> Option<f64> {
	probe(path, false).map(|(_, v)| v).filter(|v| *v > 0.)
}
pub(super) fn decode(path: &Path, still: bool) -> Option<Clip> {
	let (details, duration) = probe(path, still)?;
	let mut frames = Vec::new();
	for part in if still || duration <= 0. {
		&[0.0][..]
	} else {
		&[0.08, 0.5, 0.9][..]
	} {
		let seek = (duration * part).to_string();
		let args = ["-ss", &seek];
		let data = run(
			"ffmpeg",
			if duration > 0. && !still { &args } else { &[] },
			path,
			&[
				"-an",
				"-sn",
				"-dn",
				"-frames:v",
				"1",
				"-vf",
				"scale=384:288:force_original_aspect_ratio=decrease,pad=384:288:(ow-iw)/2:(oh-ih)/2",
				"-pix_fmt",
				"rgba",
				"-threads",
				"1",
				"-f",
				"rawvideo",
				"pipe:1",
			],
			384 * 288 * 4,
		)?;
		if let Some(img) = RgbaImage::from_raw(384, 288, data) {
			frames.push(img);
		}
	}
	if frames.is_empty() {
		return None;
	}
	Some(Clip { frames, duration, details })
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn local_video() {
		if !available() {
			return;
		}
		let dir = std::env::temp_dir().join(format!("storage-video-{}", std::process::id()));
		fs::create_dir(&dir).unwrap();
		let video = dir.join("test clip.mp4");
		let raw = dir.join("frames.gray");
		let frames: Vec<u8> = (0..36).flat_map(|n| std::iter::repeat_n(n * 6, 320 * 180)).collect();
		fs::write(&raw, frames).unwrap();
		assert!(
			Command::new(tool("ffmpeg").unwrap())
				.args([
					"-v",
					"error",
					"-f",
					"rawvideo",
					"-pixel_format",
					"gray",
					"-video_size",
					"320x180",
					"-framerate",
					"12",
					"-i"
				])
				.arg(raw)
				.args(["-c:v", "mpeg4"])
				.arg(&video)
				.status()
				.unwrap()
				.success()
		);
		let result = decode(&video, false);
		let seconds = duration(&video);
		fs::remove_dir_all(dir).unwrap();
		assert!(seconds.is_some_and(|s| (s - 3.).abs() < 0.01));
		let clip = result.unwrap();
		assert_eq!(clip.frames.len(), 3);
		assert!(clip.details.contains("320×180") && clip.details.contains("12.0fps"));
		assert_ne!(clip.frames[0], clip.frames[2]);
	}
}

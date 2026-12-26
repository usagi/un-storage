//! The language of texts that are made outside the window: reasons, findings, and names of drives.
//!
//! A text is made in the language chosen at that moment. English until somebody chooses.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static JAPANESE: AtomicBool = AtomicBool::new(false);

pub fn use_japanese(yes: bool) {
	JAPANESE.store(yes, Relaxed);
}

#[must_use]
pub fn is_japanese() -> bool {
	JAPANESE.load(Relaxed)
}

/// One of two fixed texts.
#[must_use]
pub fn pick(ja: &'static str, en: &'static str) -> &'static str {
	if is_japanese() { ja } else { en }
}

/// Like [`format!`], with the Japanese text first and the English one second. Both take the same values.
#[macro_export]
macro_rules! say {
	($ja:literal, $en:literal $(, $value:expr)* $(,)?) => {
		if $crate::lang::is_japanese() {
			format!($ja $(, $value)*)
		} else {
			format!($en $(, $value)*)
		}
	};
}

/// The language set in the environment or in Windows, such as `ja-JP`.
#[must_use]
pub fn detect_os_locale() -> String {
	if let Some(val) = ["LC_ALL", "LC_MESSAGES", "LANG"]
		.into_iter()
		.filter_map(|k| std::env::var(k).ok())
		.find(|v| !v.trim().is_empty())
	{
		return val;
	}
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		use std::process::Command;
		const CREATE_NO_WINDOW: u32 = 0x0800_0000;
		if let Ok(out) = Command::new("reg")
			.args(["query", r"HKCU\Control Panel\International", "/v", "LocaleName"])
			.creation_flags(CREATE_NO_WINDOW)
			.output()
			&& out.status.success()
		{
			let s = String::from_utf8_lossy(&out.stdout);
			if let Some(tok) = s.split_whitespace().last() {
				return tok.to_owned();
			}
		}
	}
	"en-US".to_owned()
}

#[must_use]
pub fn locale_tag_is_ja(raw: &str) -> bool {
	raw.trim()
		.split(['-', '_', '.', '@'])
		.next()
		.is_some_and(|lang| lang.eq_ignore_ascii_case("ja"))
}

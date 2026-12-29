//! Optional search terms. Sizes refer to allocated bytes, dates to local calendar days.
use super::super::i18n::{self, Msg};
use chrono::{Local, NaiveDate, TimeZone};

#[derive(Default)]
pub(super) struct Filters {
	pub name: String,
	extensions: Vec<String>,
	min: Option<u64>,
	max: Option<u64>,
	since: Option<i64>,
	before: Option<i64>,
}

pub(super) fn bytes(s: &str) -> Option<u64> {
	let at = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
	let scale = match &s[at..] {
		"" | "b" => 1,
		"kib" => 1 << 10,
		"mib" => 1 << 20,
		"gib" => 1 << 30,
		"tib" => 1 << 40,
		"kb" => 1000,
		"mb" => 1_000_000,
		"gb" => 1_000_000_000,
		"tb" => 1_000_000_000_000,
		_ => return None,
	};
	s[..at].parse::<u64>().ok()?.checked_mul(scale)
}

fn date(s: &str) -> Option<i64> {
	let day = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
	Some(Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest()?.timestamp())
}

impl Filters {
	pub fn parse(q: &str) -> Result<Self, String> {
		let mut f = Self::default();
		let mut words = Vec::new();
		let mut filtered = false;
		for term in q.split_whitespace() {
			let lower = term.to_lowercase();
			let (key, value) = lower.split_once(':').unwrap_or(("", ""));
			let error = || i18n::fmt(Msg::FilterError, &[("term", term)]);
			match key {
				"ext" => {
					for ext in value.split(',') {
						let ext = ext.trim_start_matches('.');
						if ext.is_empty() {
							return Err(error());
						}
						f.extensions.push(format!(".{ext}"));
					}
				}
				"min" => f.min = Some(bytes(value).ok_or_else(error)?),
				"max" => f.max = Some(bytes(value).ok_or_else(error)?),
				"since" => f.since = Some(date(value).ok_or_else(error)?),
				"before" => f.before = Some(date(value).ok_or_else(error)?),
				_ => {
					words.push(term);
					continue;
				}
			}
			filtered = true;
		}
		if f.min.zip(f.max).is_some_and(|(a, b)| a > b) || f.since.zip(f.before).is_some_and(|(a, b)| a >= b) {
			return Err(i18n::fmt(Msg::FilterError, &[("term", q)]));
		}
		f.name = if filtered {
			words.join(" ").to_lowercase()
		} else {
			q.to_lowercase()
		};
		Ok(f)
	}

	pub fn matches_name(&self, lower: &str) -> bool {
		if !self.extensions.is_empty() && !self.extensions.iter().any(|ext| lower.ends_with(ext)) {
			return false;
		}
		if let Some(suffix) = self.name.strip_prefix('*') {
			lower.ends_with(suffix)
		} else if let Some(prefix) = self.name.strip_suffix('*') {
			lower.starts_with(prefix)
		} else {
			lower.contains(&self.name)
		}
	}

	pub fn matches(&self, dir: bool, size: u64, modified: i64) -> bool {
		(!dir || self.extensions.is_empty() && self.min.is_none() && self.max.is_none() && self.since.is_none() && self.before.is_none())
			&& self.min.is_none_or(|v| size >= v)
			&& self.max.is_none_or(|v| size <= v)
			&& (self.since.is_none() && self.before.is_none() || modified > 0)
			&& self.since.is_none_or(|v| modified >= v)
			&& self.before.is_none_or(|v| modified < v)
	}
}

impl super::State {
	pub(super) fn filter_preset(&mut self, preset: &str) {
		let today = Local::now().date_naive();
		let token = match preset {
			"since:" => format!("since:{}", today - chrono::Days::new(6)),
			"before:" => format!("before:{}", today - chrono::Months::new(12)),
			_ => preset.to_owned(),
		};
		let key = token.split_once(':').unwrap().0;
		let current = self.input.value();
		let mut terms: Vec<_> = current
			.split_whitespace()
			.filter(|s| !s.split_once(':').is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)))
			.collect();
		terms.push(&token);
		let joined = terms.join(" ");
		self.input.clear();
		let _ = self.input.insert(&joined);
	}
}

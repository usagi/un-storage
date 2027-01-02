//! Optional search terms. Sizes refer to allocated bytes, dates to local calendar days.
use super::super::i18n::{self, Msg};
use chrono::{Local, NaiveDate, TimeZone};
use regex::{Regex, RegexBuilder};

#[derive(Default)]
pub(super) struct Filters {
	pub name: String,
	branches: Vec<Self>,
	terms: Vec<String>,
	kana: Vec<String>,
	pattern: Option<Regex>,
	paths: Vec<(Regex, bool)>,
	exclude: Vec<Regex>,
	extensions: Vec<String>,
	min: Option<u64>,
	max: Option<u64>,
	since: Option<i64>,
	before: Option<i64>,
	protected: Option<bool>,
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

fn fold_kana(s: &str) -> String {
	s.chars()
		.map(|c| match c {
			'ァ'..='ヶ' => char::from_u32(u32::from(c) - 0x60).unwrap_or(c),
			_ => c,
		})
		.collect()
}
impl Filters {
	pub fn accepts(&self, d: &super::Data, n: super::Id) -> bool {
		let j = n.0 as usize;
		if self.branches.is_empty() {
			return self.matches(d.dir(n), d.t.allocated_bytes[j], d.t.mtime_unix_secs[j])
				&& self.matches_path(|| d.path(n))
				&& self.protected.is_none_or(|wanted| {
					wanted
						== (d.t.is_protected_or_inside_protected(n)
							|| d.protection.active() && d.protection.blocks(std::path::Path::new(&d.path(n)), false))
				});
		}
		let lower = d.name(n).to_lowercase();
		self.branches.iter().any(|f| f.matches_name(&lower) && f.accepts(d, n))
	}

	pub fn parse(q: &str) -> Result<Self, String> {
		let mut f = Self::default();
		if q.contains(" || ") {
			for part in q.split(" || ") {
				if part.trim().is_empty() || f.branches.len() >= 16 {
					return Err(i18n::fmt(Msg::FilterError, &[("term", q)]));
				}
				f.branches.push(Self::parse(part.trim())?);
			}
			return Ok(f);
		}
		let mut words = Vec::new();
		let glob = |value: &str, full: bool| {
			let value = value.replace('\\', "/");
			let pat = regex::escape(&value).replace(r"\*", ".*").replace(r"\?", ".");
			let pat = if full { format!("^{pat}$") } else { pat };
			RegexBuilder::new(&pat).case_insensitive(true).size_limit(1 << 20).build()
		};
		let mut filtered = false;
		for term in q.split_whitespace() {
			let lower = term.to_lowercase();
			let (key, value) = lower.split_once(':').unwrap_or(("", ""));
			let error = || i18n::fmt(Msg::FilterError, &[("term", term)]);
			match key {
				"and" | "kana" => {
					if value.is_empty() {
						return Err(error());
					}
					if key == "and" {
						f.terms.push(value.to_owned());
					} else {
						f.kana.push(fold_kana(value));
					}
				}
				"re" => {
					if value.is_empty() || f.pattern.is_some() {
						return Err(error());
					}
					f.pattern = Some(
						RegexBuilder::new(&term[3..])
							.case_insensitive(true)
							.size_limit(1 << 20)
							.build()
							.map_err(|_| error())?,
					);
				}
				"path" | "not" => {
					if value.is_empty() {
						return Err(error());
					}
					let pattern = glob(value, false).map_err(|_| error())?;
					if key == "path" || value.contains(['/', '\\']) {
						f.paths.push((pattern, key == "not"));
					} else {
						f.exclude.push(pattern);
					}
				}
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
				"protected" => {
					if f.protected.is_some() {
						return Err(error());
					}
					f.protected = Some(match value {
						"yes" => true,
						"no" => false,
						_ => return Err(error()),
					});
				}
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
		if f.name.contains(['/', '\\']) {
			f.paths.push((glob(&f.name, false).map_err(|e| e.to_string())?, false));
			f.name.clear();
		} else if f.name.contains(['*', '?']) {
			let pat = glob(&f.name, true).map_err(|e| e.to_string())?;
			if f.pattern.is_some() {
				return Err(i18n::fmt(Msg::FilterError, &[("term", q)]));
			}
			f.pattern = Some(pat);
		}
		Ok(f)
	}
	pub fn matches_path(&self, path: impl FnOnce() -> String) -> bool {
		if self.paths.is_empty() {
			return true;
		}
		let path = path().replace('\\', "/");
		self.paths.iter().all(|(p, exclude)| p.is_match(&path) != *exclude)
	}

	pub fn matches_name(&self, lower: &str) -> bool {
		if !self.terms.iter().all(|term| lower.contains(term)) {
			return false;
		}
		if !self.kana.is_empty() {
			let folded = fold_kana(lower);
			if !self.kana.iter().all(|term| folded.contains(term)) {
				return false;
			}
		}
		if !self.extensions.is_empty() && !self.extensions.iter().any(|ext| lower.ends_with(ext)) {
			return false;
		}
		!self.exclude.iter().any(|p| p.is_match(lower))
			&& self.pattern.as_ref().map_or_else(
				|| lower.contains(&self.name),
				|p| p.is_match(lower) && (self.name.contains(['*', '?']) || lower.contains(&self.name)),
			)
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
		let (prefix, tail) = current
			.rsplit_once(" || ")
			.map_or((String::new(), current), |(a, b)| (format!("{a} || "), b));
		let enabled = tail.split_whitespace().any(|s| s.eq_ignore_ascii_case(&token));
		let mut terms: Vec<_> = tail
			.split_whitespace()
			.filter(|s| !s.split_once(':').is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)))
			.collect();
		if !enabled {
			terms.push(&token);
		}
		let joined = prefix + &terms.join(" ");
		self.input.clear();
		let _ = self.input.insert(&joined);
	}
}

//! When a drive will be full if it keeps filling up as it did.
//!
//! Free space falls in runs that end with a cleanup, and the speed of one run says little about the next: on a real
//! developer machine, extrapolating missed by a factor of two to three. The answer is therefore a rough horizon and
//! never a number of days.

const DAY: f64 = 86_400.;
/// The recent past and a longer memory. Whichever filled the drive faster counts, because the other one was usually
/// too optimistic.
const WINDOWS_DAYS: [f64; 2] = [1., 30.];
/// Less observed time than this mostly shows a single task.
const MIN_OBSERVED_DAYS: f64 = 0.5;
/// Nothing is known about what happened between readings further apart.
const MAX_GAP_DAYS: f64 = 14.;
/// Drives kept filling up faster than before; this centers the error.
const HASTE: f64 = 1.5;

/// Free bytes of a drive at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
	pub at_unix_secs: i64,
	pub free_bytes: u64,
}

/// Roughly how long the free space lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Horizon {
	/// Today or tomorrow.
	Day,
	Days,
	Week,
	Month,
}

/// `None` when too little is known or the space lasts longer than about a month. `readings` are in order of time.
#[must_use]
pub fn forecast(readings: &[FreeSpace], total_bytes: u64) -> Option<Horizon> {
	let days = days_left(readings, total_bytes)?;
	match days {
		_ if days < 1.2 => Some(Horizon::Day),
		_ if days < 5. => Some(Horizon::Days),
		_ if days < 12. => Some(Horizon::Week),
		_ if days < 45. => Some(Horizon::Month),
		_ => None,
	}
}

#[allow(clippy::cast_precision_loss)]
fn days_left(readings: &[FreeSpace], total_bytes: u64) -> Option<f64> {
	let last = readings.last()?;
	let fastest = WINDOWS_DAYS
		.iter()
		.filter_map(|&days| speed(readings, last.at_unix_secs, days, total_bytes))
		.fold(0_f64, f64::max);
	(fastest > 0.).then(|| last.free_bytes as f64 / fastest / HASTE)
}

/// Bytes per day over the stretches of the window in which the free space was falling.
#[allow(clippy::cast_precision_loss)]
fn speed(readings: &[FreeSpace], now: i64, window_days: f64, total_bytes: u64) -> Option<f64> {
	// Free space always wobbles a little. Only a clear rise means that something was cleaned up meanwhile, and then
	// nobody knows how much was used up before that.
	let wobble = total_bytes / 400;
	let start = now as f64 - window_days * DAY;
	let (mut used, mut observed) = (0_f64, 0_f64);
	for pair in readings.windows(2) {
		let (from, to) = (pair[0], pair[1]);
		let length = (to.at_unix_secs - from.at_unix_secs) as f64;
		if length <= 0. || length > MAX_GAP_DAYS * DAY || to.free_bytes > from.free_bytes.saturating_add(wobble) {
			continue;
		}
		let inside = (to.at_unix_secs as f64 - start).clamp(0., length);
		used += (from.free_bytes as f64 - to.free_bytes as f64) * inside / length;
		observed += inside / DAY;
	}
	(observed >= MIN_OBSERVED_DAYS && used > 0.).then(|| used / observed)
}

#[cfg(test)]
mod tests {
	use super::*;

	const GIB: f64 = 1_073_741_824.;
	const TOTAL: u64 = 1862 << 30;

	/// Hours and free GiB of a developer's system drive over a month: four runs, each ended by a cleanup.
	const REAL: &[(f64, f64)] = &[
		(0.0, 409.0),
		(183.2, 71.0),
		(183.3, 287.0),
		(187.5, 292.0),
		(192.7, 277.0),
		(231.4, 41.0),
		(231.5, 78.0),
		(231.6, 245.0),
		(673.5, 380.0),
		(681.3, 349.0),
		(702.2, 329.0),
		(708.2, 312.0),
		(714.7, 202.0),
		(724.5, 172.0),
		(734.3, 89.0),
		(737.0, 144.0),
		(737.1, 227.0),
		(737.1, 259.0),
		(740.5, 196.0),
		(742.3, 153.0),
		(744.1, 101.0),
		(754.2, 6.5),
		(754.5, 77.0),
		(754.9, 237.0),
		(755.6, 214.0),
		(756.1, 194.0),
		(756.7, 161.0),
		(758.2, 164.0),
		(758.4, 141.0),
	];

	#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
	fn readings(points: &[(f64, f64)]) -> Vec<FreeSpace> {
		points
			.iter()
			.map(|&(hours, free)| FreeSpace {
				at_unix_secs: 1_800_000_000 + (hours * 3600.) as i64,
				free_bytes: (free * GIB) as u64,
			})
			.collect()
	}

	#[test]
	fn real_runs_are_never_missed_by_more_than_a_factor_of_three() {
		let all = readings(REAL);
		let (mut checked, mut close) = (0, 0);
		for i in 2..all.len() {
			// How the same run went on until the next cleanup.
			let end = (i + 1..all.len())
				.take_while(|&j| all[j].free_bytes <= all[j - 1].free_bytes + TOTAL / 400)
				.last();
			let Some(end) = end.map(|j| all[j]) else {
				continue;
			};
			#[allow(clippy::cast_precision_loss)]
			let (days, used) = (
				(end.at_unix_secs - all[i].at_unix_secs) as f64 / DAY,
				all[i].free_bytes as f64 - end.free_bytes as f64,
			);
			if days < 0.4 || days > 4. || used <= 0. {
				continue;
			}
			let Some(told) = days_left(&all[..=i], TOTAL) else {
				continue;
			};
			#[allow(clippy::cast_precision_loss)]
			let truth = all[i].free_bytes as f64 / (used / days);
			let ratio = told / truth;
			println!("{i}: told {told:.1} days, truth {truth:.1}, ratio {ratio:.2}");
			assert!((1. / 3. ..=3.).contains(&ratio), "{i}: {ratio}");
			checked += 1;
			close += usize::from((0.5..=2.).contains(&ratio));
		}
		println!("{close} of {checked} within a factor of two");
		assert!(checked >= 8 && close * 10 >= checked * 8, "{close} of {checked}");
	}

	#[test]
	fn says_nothing_without_enough_to_go_by() {
		let tell = |points: &[(f64, f64)]| forecast(&readings(points), TOTAL);
		assert_eq!(tell(&[]), None);
		assert_eq!(tell(&[(0., 500.)]), None);
		assert_eq!(tell(&[(0., 500.), (3., 400.)]), None, "three hours");
		assert_eq!(tell(&[(0., 100.), (24., 400.)]), None, "cleaned up in between");
		assert_eq!(tell(&[(0., 500.), (24., 499.)]), None, "lasts for a year");
		assert_eq!(tell(&[(0., 500.), (24. * 20., 100.)]), None, "nobody looked for twenty days");
	}

	#[test]
	fn horizons_follow_the_speed() {
		let after_a_day = |used: f64| forecast(&readings(&[(0., 300. + used), (24., 300.)]), TOTAL);
		assert_eq!(after_a_day(250.), Some(Horizon::Day));
		assert_eq!(after_a_day(60.), Some(Horizon::Days));
		assert_eq!(after_a_day(25.), Some(Horizon::Week));
		assert_eq!(after_a_day(8.), Some(Horizon::Month));
		assert_eq!(after_a_day(1.), None);
		// A weekly look at the drive is enough.
		assert_eq!(forecast(&readings(&[(0., 400.), (168., 200.)]), TOTAL), Some(Horizon::Days));
	}
}

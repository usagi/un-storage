//! Shares the work on a large tree between threads.

use std::num::NonZeroUsize;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

/// Work done alone first. Most trees are smaller than that, and starting threads would only slow them down.
const ALONE: usize = 32;
const MAX_WORKERS: usize = 8;

struct Queue<T> {
	waiting: Vec<T>,
	busy: usize,
	stopped: bool,
}

/// Calls `work` for `first` and for everything that `work` adds, in no particular order. Ends early once it returns `false`.
pub(crate) fn share_work<T: Send>(first: T, work: impl Fn(T, &mut Vec<T>) -> bool + Sync) {
	let mut waiting = vec![first];
	for _ in 0..ALONE {
		let Some(item) = waiting.pop() else {
			return;
		};
		if !work(item, &mut waiting) {
			return;
		}
	}
	if waiting.is_empty() {
		return;
	}
	let queue = Mutex::new(Queue {
		waiting,
		busy: 0,
		stopped: false,
	});
	let changed = Condvar::new();
	let workers = thread::available_parallelism().map_or(2, NonZeroUsize::get).clamp(2, MAX_WORKERS);
	thread::scope(|s| {
		for _ in 0..workers {
			s.spawn(|| {
				let mut added = Vec::new();
				let mut q = lock(&queue);
				loop {
					if q.stopped {
						return;
					}
					let Some(item) = q.waiting.pop() else {
						if q.busy == 0 {
							return;
						}
						q = changed.wait(q).unwrap_or_else(PoisonError::into_inner);
						continue;
					};
					q.busy += 1;
					drop(q);
					let done = Done {
						queue: &queue,
						changed: &changed,
					};
					let go_on = work(item, &mut added);
					q = lock(&queue);
					q.waiting.append(&mut added);
					q.stopped |= !go_on;
					drop(q);
					drop(done);
					q = lock(&queue);
				}
			});
		}
	});
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
	m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts a worker as free again, even if its work panicked. Otherwise the others would wait for it forever.
struct Done<'a, T> {
	queue: &'a Mutex<Queue<T>>,
	changed: &'a Condvar,
}

impl<T> Drop for Done<'_, T> {
	fn drop(&mut self) {
		let mut q = lock(self.queue);
		q.busy -= 1;
		q.stopped |= thread::panicking();
		drop(q);
		self.changed.notify_all();
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

	#[test]
	fn everything_added_is_done_once_and_a_stop_ends_it() {
		let seen = AtomicUsize::new(0);
		share_work(12_u32, |n, more| {
			seen.fetch_add(1, Relaxed);
			if n > 0 {
				more.extend([n - 1, n - 1]);
			}
			true
		});
		assert_eq!(seen.load(Relaxed), (1 << 13) - 1);

		let seen = AtomicUsize::new(0);
		share_work((), |(), more| {
			more.extend([(), ()]);
			seen.fetch_add(1, Relaxed) < 500
		});
		assert!(seen.load(Relaxed) >= 500);
	}
}

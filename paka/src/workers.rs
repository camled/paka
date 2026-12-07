//! Running the same work on several threads at once.

use std::thread;

/// Runs `work` on `workers` threads, giving each its number, and returns what they
/// returned in the order of their numbers.
///
/// # Panics
///
/// If a thread panics; `panicked` is the message.
pub(crate) fn run<T: Send>(
	workers: usize,
	panicked: &str,
	work: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
	let work = &work;
	thread::scope(|scope| {
		// Collected so that every worker is started before the first is joined.
		let handles: Vec<_> = (0..workers)
			.map(|worker| scope.spawn(move || work(worker)))
			.collect();
		handles
			.into_iter()
			.map(|handle| handle.join().expect(panicked))
			.collect()
	})
}

use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

/// Hands out the jobs of a list to worker threads, one lane of the list per worker.
///
/// A worker takes the jobs of its own lane in order and then helps with the lanes of
/// the others. Neighbouring jobs touch neighbouring files, and threads that create or
/// open files in the same directory wait for one another in the file system, so
/// workers spread over the list get in each other's way far less than workers
/// taking consecutive jobs.
pub(crate) struct Lanes {
	/// The next job of each lane.
	cursors: Vec<AtomicUsize>,
	/// Where each lane ends.
	ends: Vec<usize>,
}

impl Lanes {
	/// Lanes that begin at the given jobs, in ascending order; the last one ends
	/// with the list of `jobs` jobs.
	pub(crate) fn new(starts: &[usize], jobs: usize) -> Self {
		Lanes {
			cursors: starts
				.iter()
				.map(|&start| AtomicUsize::new(start))
				.collect(),
			ends: starts.iter().skip(1).copied().chain([jobs]).collect(),
		}
	}

	/// Takes the next job for a worker; `None` when every lane is finished.
	/// The jobs of a lane are handed out in order.
	pub(crate) fn claim(&self, worker: usize) -> Option<usize> {
		let lanes = self.cursors.len();
		let mut own_lane_first = (0..lanes).map(|step| (worker + step) % lanes);
		own_lane_first.find_map(|lane| {
			let job = self.cursors[lane].fetch_add(1, Relaxed);
			(job < self.ends[lane]).then_some(job)
		})
	}
}

/// Where lanes of equal length begin in a list of `jobs` jobs.
pub(crate) fn even_starts(lanes: usize, jobs: usize) -> impl Iterator<Item = usize> {
	(0..lanes).map(move |lane| lane * jobs / lanes)
}

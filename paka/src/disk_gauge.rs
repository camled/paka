//! Measures the disks on the first reads of packing: how long a block takes to
//! read alone, and how fast the disks give blocks to every thread reading at once.
//! Where the disks serve one read at a time, the threads wait for them, and the
//! codec may take that time for nothing; where they serve many reads at once, the
//! threads do not wait. Neither do they where the system copies the data from its
//! cache: the processors do the reading.

use std::time::{Duration, Instant};

use crate::win32;

/// What the disks gave on the first reads of packing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiskSpeed {
	/// The seconds a byte that reading takes with no other read going on.
	pub solo_seconds: f64,
	/// The bytes a second the disks gave with every other thread reading at once.
	pub concurrent_speed: f64,
	/// The share of the time of the threads that the processors stood idle while
	/// the others read at once.
	pub idle_share: f64,
}

/// A moment of packing: when, and how much processor time the threads took so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Moment {
	pub instant: Instant,
	pub cpu_time: Duration,
}

impl Moment {
	/// This moment.
	pub fn now() -> Self {
		Moment {
			instant: Instant::now(),
			cpu_time: win32::process_cpu_time(),
		}
	}
}

/// Collects the first reads: one block read alone, then a round of one block of
/// every other thread, started together.
#[derive(Debug)]
pub(crate) struct DiskGauge {
	threads: usize,
	/// The threads still to report their first read in the round.
	pending: usize,
	solo_seconds: Option<f64>,
	opened: Option<Moment>,
	round_bytes: u64,
	round_end: Option<Instant>,
}

impl DiskGauge {
	/// A gauge for `threads` packing, at least two.
	pub fn new(threads: usize) -> Self {
		DiskGauge {
			threads,
			pending: threads - 1,
			solo_seconds: None,
			opened: None,
			round_bytes: 0,
			round_end: None,
		}
	}

	/// Takes in the read of the first block, with no other read going on.
	pub fn read_alone(&mut self, bytes: u64, read_time: Duration) {
		if bytes > 0 {
			self.solo_seconds = Some(read_time.as_secs_f64() / bytes as f64);
		}
	}

	/// Notes the moment the other threads start reading.
	pub fn open(&mut self, now: Moment) {
		self.opened = Some(now);
	}

	/// Whether every thread of the round has read its first block.
	pub fn is_round_over(&self) -> bool {
		self.pending == 0
	}

	/// Takes in the first read of another thread, ended at `end`, or its lack of a
	/// block; tells what the disks gave once every thread of the round is in.
	pub fn read_in_round(&mut self, bytes: u64, end: Moment) -> Option<DiskSpeed> {
		if bytes > 0 {
			self.round_bytes += bytes;
			self.round_end = self.round_end.max(Some(end.instant));
		}
		self.pending = self.pending.checked_sub(1)?;
		if self.pending > 0 {
			return None;
		}
		let opened = self.opened?;
		let seconds = (self.round_end? - opened.instant)
			.as_secs_f64()
			.max(f64::MIN_POSITIVE);
		let cpu_seconds = end.cpu_time.saturating_sub(opened.cpu_time).as_secs_f64();
		Some(DiskSpeed {
			solo_seconds: self.solo_seconds?,
			concurrent_speed: self.round_bytes as f64 / seconds,
			idle_share: (1.0 - cpu_seconds / (self.threads as f64 * seconds)).max(0.0),
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const BLOCK: u64 = 1 << 20;

	/// The moment `seconds` after `start`, with the processors idle all along.
	fn after(start: Instant, seconds: f64) -> Moment {
		Moment {
			instant: start + Duration::from_secs_f64(seconds),
			cpu_time: Duration::ZERO,
		}
	}

	#[test]
	fn the_round_tells_the_speed_of_every_thread_reading_at_once() {
		let mut gauge = DiskGauge::new(3);
		let opened = Instant::now();
		gauge.read_alone(BLOCK, Duration::from_millis(10));
		gauge.open(after(opened, 0.0));

		assert_eq!(gauge.read_in_round(BLOCK, after(opened, 0.01)), None);
		let disk = gauge.read_in_round(BLOCK, after(opened, 0.02)).unwrap();

		assert!((disk.solo_seconds - 0.01 / BLOCK as f64).abs() < 1e-15);
		assert!((disk.concurrent_speed - 2.0 * BLOCK as f64 / 0.02).abs() < 1e-3);
	}

	#[test]
	fn processors_busy_while_the_others_read_leave_no_idle_time() {
		let mut gauge = DiskGauge::new(2);
		let opened = Instant::now();
		gauge.read_alone(BLOCK, Duration::from_millis(10));
		gauge.open(after(opened, 0.0));

		let end = Moment {
			cpu_time: Duration::from_millis(20),
			..after(opened, 0.01)
		};
		let disk = gauge.read_in_round(BLOCK, end).unwrap();

		assert_eq!(disk.idle_share, 0.0);
	}

	#[test]
	fn a_thread_without_a_block_closes_the_round_too() {
		let mut gauge = DiskGauge::new(3);
		let opened = Instant::now();
		gauge.read_alone(BLOCK, Duration::from_millis(10));
		gauge.open(after(opened, 0.0));
		gauge.read_in_round(BLOCK, after(opened, 0.01));

		let disk = gauge.read_in_round(0, after(opened, 1.0)).unwrap();

		assert!((disk.concurrent_speed - BLOCK as f64 / 0.01).abs() < 1e-3);
	}

	#[test]
	fn a_round_without_blocks_tells_nothing() {
		let mut gauge = DiskGauge::new(2);
		gauge.read_alone(BLOCK, Duration::from_millis(10));
		gauge.open(after(Instant::now(), 0.0));

		assert_eq!(gauge.read_in_round(0, after(Instant::now(), 0.0)), None);
	}

	#[test]
	fn reads_after_the_round_tell_nothing() {
		let mut gauge = DiskGauge::new(2);
		let opened = Instant::now();
		gauge.read_alone(BLOCK, Duration::from_millis(10));
		gauge.open(after(opened, 0.0));
		gauge.read_in_round(BLOCK, after(opened, 0.01));

		assert_eq!(gauge.read_in_round(BLOCK, after(opened, 0.02)), None);
	}
}

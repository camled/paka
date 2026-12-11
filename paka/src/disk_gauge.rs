//! Measures the disks on the first reads of packing: how long a block takes to
//! read alone, and how fast the disks give blocks to every thread reading at once.
//! Where the disks serve one read at a time, the threads wait for them, and the
//! codec may take that time for nothing; where they serve many reads at once, the
//! threads do not wait. Neither do they where the system copies the data from its
//! cache: the processors do the reading.

use std::time::{Duration, Instant};

/// What the disks gave on the first reads of packing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiskSpeed {
	/// The seconds a byte that reading takes with no other read going on.
	pub solo_seconds: f64,
	/// The bytes a second the disks gave with every other thread reading at once.
	pub concurrent_speed: f64,
	/// The share of the time the threads read at once that they took no
	/// processor: they waited for the disks.
	pub idle_share: f64,
}

/// The first read of a thread of the round.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoundRead {
	pub bytes: u64,
	pub end: Instant,
	/// How long the read took, and how much of that the thread had a processor.
	pub time: Duration,
	pub cpu_time: Duration,
}

/// Collects the first reads: one block read alone, then a round of one block of
/// every other thread, started together.
#[derive(Debug)]
pub(crate) struct DiskGauge {
	/// The threads still to report their first read in the round.
	pending: usize,
	solo_seconds: Option<f64>,
	opened: Option<Instant>,
	round_bytes: u64,
	round_end: Option<Instant>,
	/// What the reads of the round took together, and what they took of the
	/// processors.
	round_time: Duration,
	round_cpu_time: Duration,
}

impl DiskGauge {
	/// A gauge for `threads` packing, at least two.
	pub fn new(threads: usize) -> Self {
		DiskGauge {
			pending: threads - 1,
			solo_seconds: None,
			opened: None,
			round_bytes: 0,
			round_end: None,
			round_time: Duration::ZERO,
			round_cpu_time: Duration::ZERO,
		}
	}

	/// Takes in the read of the first block, with no other read going on.
	pub fn read_alone(&mut self, bytes: u64, read_time: Duration) {
		if bytes > 0 {
			self.solo_seconds = Some(read_time.as_secs_f64() / bytes as f64);
		}
	}

	/// Notes the moment the other threads start reading.
	pub fn open(&mut self, now: Instant) {
		self.opened = Some(now);
	}

	/// Whether every thread of the round has read its first block.
	pub fn is_round_over(&self) -> bool {
		self.pending == 0
	}

	/// Takes in the first read of another thread, or its lack of a block; tells
	/// what the disks gave once every thread of the round is in.
	pub fn read_in_round(&mut self, read: Option<RoundRead>) -> Option<DiskSpeed> {
		if let Some(read) = read {
			self.round_bytes += read.bytes;
			self.round_end = self.round_end.max(Some(read.end));
			self.round_time += read.time;
			self.round_cpu_time += read.cpu_time;
		}
		self.pending = self.pending.checked_sub(1)?;
		if self.pending > 0 {
			return None;
		}
		let seconds = (self.round_end? - self.opened?)
			.as_secs_f64()
			.max(f64::MIN_POSITIVE);
		let read_seconds = self.round_time.as_secs_f64().max(f64::MIN_POSITIVE);
		Some(DiskSpeed {
			solo_seconds: self.solo_seconds?,
			concurrent_speed: self.round_bytes as f64 / seconds,
			idle_share: (1.0 - self.round_cpu_time.as_secs_f64() / read_seconds).max(0.0),
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const BLOCK: u64 = 1 << 20;

	/// A read of a block from `opened` on, the thread waiting for `waiting` seconds
	/// and copying for `copying`.
	fn read(opened: Instant, waiting: f64, copying: f64) -> Option<RoundRead> {
		let time = Duration::from_secs_f64(waiting + copying);
		Some(RoundRead {
			bytes: BLOCK,
			end: opened + time,
			time,
			cpu_time: Duration::from_secs_f64(copying),
		})
	}

	/// A gauge of `threads` whose first thread has read its block and let the
	/// others start at the moment given with it.
	fn opened_gauge(threads: usize) -> (DiskGauge, Instant) {
		let mut gauge = DiskGauge::new(threads);
		let opened = Instant::now();
		gauge.read_alone(BLOCK, Duration::from_millis(10));
		gauge.open(opened);
		(gauge, opened)
	}

	#[test]
	fn the_round_tells_the_speed_of_every_thread_reading_at_once() {
		let (mut gauge, opened) = opened_gauge(3);

		assert_eq!(gauge.read_in_round(read(opened, 0.01, 0.0)), None);
		let disk = gauge.read_in_round(read(opened, 0.02, 0.0)).unwrap();

		assert!((disk.solo_seconds - 0.01 / BLOCK as f64).abs() < 1e-15);
		assert!((disk.concurrent_speed - 2.0 * BLOCK as f64 / 0.02).abs() < 1e-3);
	}

	#[test]
	fn reads_that_keep_their_processors_busy_leave_no_idle_time() {
		let (mut gauge, opened) = opened_gauge(2);

		let disk = gauge.read_in_round(read(opened, 0.0, 0.01)).unwrap();

		assert_eq!(disk.idle_share, 0.0);
	}

	#[test]
	fn the_idle_share_is_the_part_of_their_time_the_reads_waited() {
		let (mut gauge, opened) = opened_gauge(3);
		gauge.read_in_round(read(opened, 0.0, 0.01));

		let disk = gauge.read_in_round(read(opened, 0.03, 0.0)).unwrap();

		assert!((disk.idle_share - 0.75).abs() < 1e-12);
	}

	#[test]
	fn a_thread_without_a_block_closes_the_round_too() {
		let (mut gauge, opened) = opened_gauge(3);
		gauge.read_in_round(read(opened, 0.01, 0.0));

		let disk = gauge.read_in_round(None).unwrap();

		assert!((disk.concurrent_speed - BLOCK as f64 / 0.01).abs() < 1e-3);
	}

	#[test]
	fn a_round_without_blocks_tells_nothing() {
		let (mut gauge, _) = opened_gauge(2);

		assert_eq!(gauge.read_in_round(None), None);
	}

	#[test]
	fn reads_after_the_round_tell_nothing() {
		let (mut gauge, opened) = opened_gauge(2);
		gauge.read_in_round(read(opened, 0.01, 0.0));

		assert_eq!(gauge.read_in_round(read(opened, 0.02, 0.0)), None);
	}
}

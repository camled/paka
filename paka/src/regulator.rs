//! Prices the time the codec takes by how much of it shows in the time packing
//! takes: while the threads wait for the disks, the codec may take the time of the
//! waiting at next to no cost.

use std::time::Duration;

use crate::disk_gauge::DiskSpeed;
use crate::progress::BlockReport;

/// The share of the codec's time that is priced within the budget: however much
/// the disks hold packing up, a little of it shows.
const WITHIN_BUDGET_SHARE: f64 = 0.05;
/// Packing slower than this share of what the disks gave, while the threads spend
/// most of their time in the codec, shows that the codec takes longer than the
/// waiting it was given.
const SLOW_SHARE: f64 = 0.7;
const BUSY_SHARE: f64 = 0.5;
/// How many such epochs in a row halve the budget: one may be the data.
const SLOW_EPOCHS: u32 = 3;
/// How the price rises while packing is slower than the minimum speed.
const RAISING_STEP: f64 = 1.5;
/// Recent reads slower than this share of what the disks gave show that the disks
/// give less now: the first reads came from the system's cache, or from larger
/// files than the rest.
const FALLING_SHARE: f64 = 0.5;

/// What the automatic choice prices the codec's time by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
	/// What the disks gave on the first reads, with the speed of every thread
	/// reading at once raised to what packing kept up since.
	pub disk: DiskSpeed,
	/// The share of the time of the threads the codec may take at next to no cost:
	/// the waiting for the disks it fills, while packing keeps up with them.
	pub free_codec_share: f64,
}

/// Sets the price of the codec's time from what the disks gave on the first reads
/// and from the reports of the blocks packed: it reads no clock. While every
/// thread reads, a byte comes in each `threads / speed` seconds of a thread's
/// time; of that, reading takes at least the time it takes alone, and the codec
/// may take the rest at next to no cost.
#[derive(Debug)]
pub(crate) struct PriceRegulator {
	threads: f64,
	/// The bytes a second packing has to keep up, if any.
	min_speed: Option<f64>,
	epoch: Epoch,
	/// The bytes of the blocks reported, and the seconds from the start of packing
	/// to the end of the last of their reads.
	read_bytes: f64,
	read_end: f64,
	/// The reads of the latest blocks, the older weighing less.
	recent_reads: Recent,
	/// What the disks gave, once measured; the speed grows with what packing keeps
	/// up, but not with a slower epoch, which may be the codec's doing: it falls only
	/// with the reads themselves.
	disk: Option<DiskSpeed>,
	/// The codec's seconds a byte that the waiting leaves room for.
	budget: f64,
	/// The epochs in a row slower than the disks, with the threads busy in the
	/// codec.
	slow_epochs: u32,
	/// What every price is multiplied by while packing is slower than the minimum
	/// speed.
	urgency: f64,
}

/// The bytes of the latest blocks and the seconds the threads took to read them;
/// each block weighs less by a block's share of the threads.
#[derive(Clone, Copy, Debug, Default)]
struct Recent {
	bytes: f64,
	seconds: f64,
}

/// What the threads did in the epoch so far.
#[derive(Clone, Copy, Debug, Default)]
struct Epoch {
	blocks: f64,
	bytes: f64,
	codec_seconds: f64,
	io_seconds: f64,
}

impl PriceRegulator {
	/// A regulator for `threads` packing, at full price until the disks are measured.
	pub fn new(threads: usize, min_speed: Option<u64>) -> Self {
		PriceRegulator {
			threads: threads as f64,
			min_speed: min_speed.map(|speed| speed as f64),
			epoch: Epoch::default(),
			read_bytes: 0.0,
			read_end: 0.0,
			recent_reads: Recent::default(),
			disk: None,
			budget: 0.0,
			slow_epochs: 0,
			urgency: 1.0,
		}
	}

	/// The price of a thread taking `seconds` a byte in the codec on a block of
	/// `len` bytes, read while `unread` bytes are left to read, in seconds of
	/// packing: what fits in the budget costs a small share, the rest costs in full.
	/// Near the end the budget shrinks to the time the reading has left: what the
	/// codec takes beyond it lengthens packing.
	pub fn priced(&self, seconds: f64, len: f64, unread: f64) -> f64 {
		let budget = self.budget.min(self.reading_seconds(unread) / len);
		let within = seconds.min(budget);
		self.urgency * (WITHIN_BUDGET_SHARE * within + (seconds - within))
	}

	/// The seconds reading `bytes` takes at what the disks gave; none until they
	/// are measured.
	fn reading_seconds(&self, bytes: f64) -> f64 {
		self.disk.map_or(0.0, |disk| bytes / disk.concurrent_speed)
	}

	/// What the price of the codec's time comes from now; none until the disks are
	/// measured.
	pub fn tuning(&self) -> Option<Tuning> {
		self.disk.map(|disk| Tuning {
			disk,
			free_codec_share: self.budget * disk.concurrent_speed / self.threads,
		})
	}

	/// Takes in what the disks gave on the first reads.
	pub fn learn_disk(&mut self, disk: DiskSpeed) {
		self.disk = Some(disk);
		self.budget = self.waiting_seconds(disk);
	}

	/// Takes in the report of a block; closes the epoch once every thread may have
	/// packed a block in it: the speed of fewer tells the queue of the disks more than
	/// what the codec took.
	pub fn observe(&mut self, report: &BlockReport) {
		self.epoch.blocks += 1.0;
		self.epoch.bytes += report.bytes as f64;
		self.epoch.codec_seconds += report.codec_time.as_secs_f64();
		self.epoch.io_seconds += (report.read_time + report.write_time).as_secs_f64();
		self.read_bytes += report.bytes as f64;
		self.read_end = self.read_end.max(report.read_end.as_secs_f64());
		let kept = 1.0 - 1.0 / self.threads;
		self.recent_reads = self
			.recent_reads
			.after(kept, report.bytes, report.read_time);
		self.follow_slower_reads();
		if self.epoch.blocks >= self.threads && self.epoch.bytes > 0.0 {
			let epoch = std::mem::take(&mut self.epoch);
			self.close(epoch);
		}
	}

	fn close(&mut self, epoch: Epoch) {
		let busy_seconds = epoch.codec_seconds + epoch.io_seconds;
		let speed = self.threads * epoch.bytes / busy_seconds;
		if self.min_speed.is_some_and(|min_speed| speed < min_speed) {
			self.urgency *= RAISING_STEP;
		}
		let Some(disk) = self.disk else {
			return;
		};
		// The bytes read in the time they took, not the speed of the epoch: while the
		// threads start together, their reads take less than in turn. Not beyond what
		// the recent reads keep up: the bytes read so far may have come faster.
		let read_speed =
			(self.read_bytes / self.read_end).min(self.recent_reads.speed(self.threads));
		if read_speed > disk.concurrent_speed {
			self.learn_disk(DiskSpeed {
				concurrent_speed: read_speed,
				..disk
			});
		}
		let is_slow = speed < SLOW_SHARE * disk.concurrent_speed
			&& epoch.codec_seconds > BUSY_SHARE * busy_seconds;
		self.slow_epochs = if is_slow { self.slow_epochs + 1 } else { 0 };
		if self.slow_epochs >= SLOW_EPOCHS {
			self.budget /= 2.0;
			self.slow_epochs = 0;
		}
	}

	/// Takes the disks to give what the recent reads show, once that is far less
	/// than what they gave: the codec may take the longer waiting. A codec that holds
	/// the threads up leaves the disks fewer reads at once, which take less, so it
	/// does not lower the speed of the disks.
	fn follow_slower_reads(&mut self) {
		let Some(disk) = self.disk else {
			return;
		};
		let speed = self.recent_reads.speed(self.threads);
		if speed < FALLING_SHARE * disk.concurrent_speed {
			self.learn_disk(DiskSpeed {
				concurrent_speed: speed,
				..disk
			});
		}
	}

	/// The seconds of a thread a byte that waiting for the disks leaves the
	/// processors idle.
	fn waiting_seconds(&self, disk: DiskSpeed) -> f64 {
		disk.idle_share * (self.threads / disk.concurrent_speed - disk.solo_seconds).max(0.0)
	}
}

impl Recent {
	/// What the recent blocks show once a block of `bytes` took `time`.
	fn after(self, kept: f64, bytes: u64, time: Duration) -> Recent {
		Recent {
			bytes: kept * self.bytes + bytes as f64,
			seconds: kept * self.seconds + time.as_secs_f64(),
		}
	}

	/// The bytes a second of the recent blocks, as if `at_once` of them went at a
	/// time all along.
	fn speed(&self, at_once: f64) -> f64 {
		match self.seconds {
			0.0 => f64::INFINITY,
			seconds => at_once * self.bytes / seconds,
		}
	}
}

#[cfg(test)]
impl PriceRegulator {
	/// The codec's seconds a byte that cost next to nothing.
	pub fn budget(&self) -> f64 {
		self.budget
	}
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use super::*;

	const THREADS: usize = 4;
	const BLOCK: u64 = 16 << 20;
	/// The bytes a second of a disk that serves one read at a time.
	const DISK: f64 = 100e6;
	/// The bytes left to read far from the end of packing.
	const FAR_FROM_THE_END: f64 = 1e15;

	/// The price of a block of [`BLOCK`] bytes far from the end of packing.
	fn priced(regulator: &PriceRegulator, seconds: f64) -> f64 {
		regulator.priced(seconds, BLOCK as f64, FAR_FROM_THE_END)
	}

	/// A block that took the given seconds per byte to read and compress.
	fn report(read: f64, codec: f64) -> BlockReport {
		let seconds = |per_byte: f64| Duration::from_secs_f64(per_byte * BLOCK as f64);
		BlockReport {
			bytes: BLOCK,
			read_time: seconds(read),
			codec_time: seconds(codec),
			..BlockReport::default()
		}
	}

	/// Packs `epochs` of such blocks, every thread reading and compressing in turn.
	fn run(regulator: &mut PriceRegulator, epochs: usize, block: BlockReport) {
		let cycle = block.read_time + block.codec_time;
		for index in 1..=epochs * THREADS {
			regulator.observe(&BlockReport {
				read_end: cycle * index as u32 / THREADS as u32,
				..block
			});
		}
	}

	fn serial_disk() -> DiskSpeed {
		DiskSpeed {
			solo_seconds: 1.0 / DISK,
			concurrent_speed: DISK,
			idle_share: 1.0,
		}
	}

	#[test]
	fn until_the_disks_are_measured_the_codec_costs_in_full() {
		let regulator = PriceRegulator::new(THREADS, None);

		assert_eq!(regulator.budget(), 0.0);
	}

	#[test]
	fn a_disk_serving_one_read_at_a_time_leaves_the_codec_the_waiting_of_the_others() {
		let mut regulator = PriceRegulator::new(THREADS, None);

		regulator.learn_disk(serial_disk());

		let waiting = (THREADS - 1) as f64 / DISK;
		assert!((regulator.budget() - waiting).abs() < 1e-15);
	}

	#[test]
	fn the_tuning_tells_the_budget_as_the_share_of_the_threads_time_it_frees() {
		let mut regulator = PriceRegulator::new(THREADS, None);

		regulator.learn_disk(serial_disk());

		let tuning = regulator.tuning().expect("the disks are measured");
		let waiting = (THREADS - 1) as f64 / THREADS as f64;
		assert!((tuning.free_codec_share - waiting).abs() < 1e-12);
		assert_eq!(tuning.disk, serial_disk());
	}

	#[test]
	fn reading_that_keeps_the_processors_busy_leaves_the_codec_only_their_idle_time() {
		let mut regulator = PriceRegulator::new(THREADS, None);

		regulator.learn_disk(DiskSpeed {
			idle_share: 0.25,
			..serial_disk()
		});

		let waiting = (THREADS - 1) as f64 / DISK;
		assert!((regulator.budget() - 0.25 * waiting).abs() < 1e-15);
	}

	#[test]
	fn disks_serving_every_read_at_once_leave_the_codec_nothing() {
		let mut regulator = PriceRegulator::new(THREADS, None);

		regulator.learn_disk(DiskSpeed {
			solo_seconds: 1.0 / DISK,
			concurrent_speed: THREADS as f64 * DISK,
			idle_share: 1.0,
		});

		assert_eq!(regulator.budget(), 0.0);
	}

	#[test]
	fn the_time_within_the_budget_costs_next_to_nothing_and_beyond_it_in_full() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let budget = regulator.budget();

		let beyond = priced(&regulator, 2.0 * budget) - priced(&regulator, budget);

		assert!(priced(&regulator, budget) < 0.1 * budget);
		assert!((beyond - budget).abs() < 1e-15);
	}

	#[test]
	fn the_last_block_read_has_no_budget_as_its_codec_time_lengthens_packing() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let budget = regulator.budget();

		let priced = regulator.priced(budget, BLOCK as f64, 0.0);

		assert!((priced - budget).abs() < 1e-15);
	}

	#[test]
	fn near_the_end_the_budget_is_the_time_the_reading_has_left() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let reading_left = 1.0 / DISK;

		let within = regulator.priced(reading_left, BLOCK as f64, BLOCK as f64);

		assert!(within < 0.1 * reading_left);
		assert!(regulator.budget() > reading_left);
	}

	#[test]
	fn packing_faster_than_the_disks_gave_shrinks_the_budget() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let budget = regulator.budget();

		// Twice as fast as the first reads showed.
		let total = THREADS as f64 / DISK / 2.0;
		run(&mut regulator, 1, report(total / 2.0, total / 2.0));

		assert!(regulator.budget() < budget);
	}

	/// Reports `blocks` blocks read at `speed` bytes a second with every thread
	/// reading at once, from `start` seconds into packing; tells when the last read
	/// ended.
	fn read_at(regulator: &mut PriceRegulator, blocks: usize, speed: f64, start: f64) -> f64 {
		let seconds = BLOCK as f64 / speed;
		for index in 1..=blocks {
			regulator.observe(&BlockReport {
				bytes: BLOCK,
				read_time: Duration::from_secs_f64(THREADS as f64 * seconds),
				read_end: Duration::from_secs_f64(start + index as f64 * seconds),
				..BlockReport::default()
			});
		}
		start + blocks as f64 * seconds
	}

	fn concurrent_speed(regulator: &PriceRegulator) -> f64 {
		regulator
			.tuning()
			.expect("the disks are measured")
			.disk
			.concurrent_speed
	}

	#[test]
	fn reads_far_slower_than_the_disks_gave_widen_the_budget() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let budget = regulator.budget();

		read_at(&mut regulator, THREADS, DISK / 10.0, 0.0);

		assert!(concurrent_speed(&regulator) < DISK / 2.0);
		assert!(regulator.budget() > budget);
	}

	#[test]
	fn a_fast_start_raises_the_disks_no_faster_than_the_recent_reads() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(DiskSpeed {
			solo_seconds: 1.0 / (100.0 * DISK),
			concurrent_speed: 100.0 * DISK,
			idle_share: 1.0,
		});

		let cached_end = read_at(&mut regulator, 10 * THREADS, 100.0 * DISK, 0.0);
		read_at(&mut regulator, 3 * THREADS, DISK / 10.0, cached_end);

		assert!(concurrent_speed(&regulator) < DISK / 5.0);
	}

	#[test]
	fn packing_held_up_by_the_codec_halves_the_budget() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let budget = regulator.budget();

		// The codec takes the threads ten times as long as the disks.
		run(
			&mut regulator,
			SLOW_EPOCHS as usize,
			report(0.0, 10.0 * THREADS as f64 / DISK),
		);

		assert!((regulator.budget() - budget / 2.0).abs() < 1e-15);
	}

	#[test]
	fn packing_slower_than_the_minimum_speed_raises_the_price() {
		let mut regulator = PriceRegulator::new(THREADS, Some(1 << 30));

		run(&mut regulator, 3, report(0.0, 1e-8));

		assert!(priced(&regulator, 1e-8) > 1e-8);
	}
}

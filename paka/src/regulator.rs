//! Prices the time the codec takes by how much of it shows in the time packing
//! takes: while the threads wait for the disks, the codec may take the time of the
//! waiting at next to no cost. While the archive holds packing up, the bytes the
//! codec saves shorten it.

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
	/// The bytes a second the archive took of the latest blocks, one block at a
	/// time; none until it took one in a time that shows.
	pub archive_speed: Option<f64>,
	/// The share of the time of the threads the codec may take at next to no cost:
	/// the waiting for the disks and the archive it fills, while packing keeps up
	/// with them.
	pub free_codec_share: f64,
}

/// What compressing a byte with a rung is expected to take and give.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Compression {
	/// The seconds a thread takes in the codec.
	pub seconds: f64,
	/// The compressed size relative to the raw one.
	pub size: f64,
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
	/// The reads of the latest blocks, and their writes to the archive, the older
	/// weighing less.
	recent_reads: Recent,
	recent_writes: Recent,
	/// What the archive took of the latest blocks: from the first block it took in a
	/// time that shows, renewed at the end of every epoch.
	archive: Option<Archive>,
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

/// The bytes of the latest blocks and the seconds the threads took to read or to
/// write them; each block weighs less by a block's share of the threads.
#[derive(Clone, Copy, Debug, Default)]
struct Recent {
	bytes: f64,
	seconds: f64,
}

/// The bytes a second the archive took, one block at a time, and the size of the
/// blocks it took relative to the raw one.
#[derive(Clone, Copy, Debug)]
struct Archive {
	speed: f64,
	packed_share: f64,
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
			recent_writes: Recent::default(),
			archive: None,
			disk: None,
			budget: 0.0,
			slow_epochs: 0,
			urgency: 1.0,
		}
	}

	/// The price of compressing a byte of a block of `len` bytes, read while
	/// `unread` bytes are left to read, in seconds of a thread: of the codec's
	/// time, what fits in the waiting for the disks and the archive costs a small
	/// share, the rest costs in full; so does the time the archive takes the
	/// packed byte in beyond the time the disks take to give the raw one. Near the
	/// end the waiting shrinks to the time the reading and the writing have left:
	/// what the codec takes beyond it lengthens packing.
	pub fn priced(&self, compression: Compression, len: f64, unread: f64) -> f64 {
		let Compression { seconds, size } = compression;
		let waiting = self.budget.max(self.writing_budget(size));
		let left = self
			.reading_seconds(unread)
			.max(self.writing_seconds(size * unread));
		let within = seconds.min(waiting.min(left / len));
		let writing = (self.writing_seconds(size) - self.reading_seconds(1.0)).max(0.0);
		self.urgency * (WITHIN_BUDGET_SHARE * within + (seconds - within) + self.threads * writing)
	}

	/// The seconds reading `bytes` takes at what the disks gave; none until they
	/// are measured.
	fn reading_seconds(&self, bytes: f64) -> f64 {
		self.disk.map_or(0.0, |disk| bytes / disk.concurrent_speed)
	}

	/// The seconds the archive takes to take `bytes`; none until it took a block.
	fn writing_seconds(&self, bytes: f64) -> f64 {
		self.archive.map_or(0.0, |archive| bytes / archive.speed)
	}

	/// The codec's seconds a byte, compressed to `size`, that the waiting for the
	/// writes of the other threads leaves room for: while the archive holds packing
	/// up, a thread takes its turn to write once every thread wrote a block.
	fn writing_budget(&self, size: f64) -> f64 {
		let solo_seconds = self.disk.map_or(0.0, |disk| disk.solo_seconds);
		((self.threads - 1.0) * self.writing_seconds(size) - solo_seconds).max(0.0)
	}

	/// What the price of the codec's time comes from now; none until the disks are
	/// measured.
	pub fn tuning(&self) -> Option<Tuning> {
		self.disk.map(|disk| {
			let packed_share = self.archive.map_or(1.0, |archive| archive.packed_share);
			let waiting = self.budget.max(self.writing_budget(packed_share));
			Tuning {
				disk,
				archive_speed: self.archive.map(|archive| archive.speed),
				free_codec_share: waiting * self.io_speed(disk) / self.threads,
			}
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
		self.recent_writes =
			self.recent_writes
				.after(kept, report.packed_bytes, report.own_write_time);
		self.follow_slower_reads();
		if self.archive.is_none() {
			self.follow_archive();
		}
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
		self.follow_archive();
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
		let is_slow = speed < SLOW_SHARE * self.io_speed(disk)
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

	/// Takes the archive to take what the recent writes show; none while they took
	/// no time that shows.
	fn follow_archive(&mut self) {
		let speed = self.recent_writes.speed(1.0);
		self.archive = speed.is_finite().then(|| Archive {
			speed,
			packed_share: self.recent_writes.bytes / self.recent_reads.bytes,
		});
	}

	/// The raw bytes a second the disks give and the archive takes packed.
	fn io_speed(&self, disk: DiskSpeed) -> f64 {
		let archive_speed = self.archive.map_or(f64::INFINITY, |archive| {
			archive.speed / archive.packed_share
		});
		disk.concurrent_speed.min(archive_speed)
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
	/// The compressed size of a byte, relative to the raw one.
	const SIZE: f64 = 0.5;

	/// The price of a block of [`BLOCK`] bytes far from the end of packing, the
	/// codec taking `seconds` a byte to compress it to [`SIZE`].
	fn priced(regulator: &PriceRegulator, seconds: f64) -> f64 {
		priced_to(regulator, seconds, SIZE)
	}

	fn priced_to(regulator: &PriceRegulator, seconds: f64, size: f64) -> f64 {
		regulator.priced(
			Compression { seconds, size },
			BLOCK as f64,
			FAR_FROM_THE_END,
		)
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

		let compression = Compression {
			seconds: budget,
			size: SIZE,
		};
		let priced = regulator.priced(compression, BLOCK as f64, 0.0);

		assert!((priced - budget).abs() < 1e-15);
	}

	#[test]
	fn near_the_end_the_budget_is_the_time_the_reading_has_left() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let reading_left = 1.0 / DISK;

		let compression = Compression {
			seconds: reading_left,
			size: SIZE,
		};
		let within = regulator.priced(compression, BLOCK as f64, BLOCK as f64);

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

	/// Disks that give every thread its block at once.
	fn instant_disk() -> DiskSpeed {
		DiskSpeed {
			solo_seconds: 0.0,
			concurrent_speed: f64::INFINITY,
			idle_share: 1.0,
		}
	}

	/// Reports a block of [`BLOCK`] bytes packed to [`SIZE`] that the archive took
	/// at `speed` bytes a second.
	fn written_at(regulator: &mut PriceRegulator, speed: f64) {
		let packed_bytes = (SIZE * BLOCK as f64) as u64;
		regulator.observe(&BlockReport {
			bytes: BLOCK,
			packed_bytes,
			own_write_time: Duration::from_secs_f64(packed_bytes as f64 / speed),
			..BlockReport::default()
		});
	}

	#[test]
	fn a_slow_archive_leaves_the_codec_the_waiting_for_the_writes_of_the_others() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(instant_disk());
		written_at(&mut regulator, DISK);
		let waiting = (THREADS - 1) as f64 * SIZE / DISK;

		let within = priced(&regulator, waiting) - priced(&regulator, 0.0);
		let beyond = priced(&regulator, 2.0 * waiting) - priced(&regulator, waiting);

		assert!(within < 0.1 * waiting);
		assert!((beyond - waiting).abs() < 1e-12);
	}

	#[test]
	fn a_slow_archive_prices_the_time_it_takes_the_packed_bytes() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(instant_disk());
		written_at(&mut regulator, DISK);

		let saved = priced_to(&regulator, 0.0, SIZE) - priced_to(&regulator, 0.0, SIZE / 2.0);

		let writing = THREADS as f64 * SIZE / 2.0 / DISK;
		assert!((saved - writing).abs() < 1e-12);
	}

	#[test]
	fn an_archive_faster_than_the_disks_leaves_the_price_as_it_was() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());
		let prices = |regulator: &PriceRegulator| {
			[0.0, 1e-9, 1e-7].map(|seconds| priced(regulator, seconds))
		};
		let before = prices(&regulator);

		written_at(&mut regulator, 10.0 * DISK);

		assert_eq!(prices(&regulator), before);
	}

	#[test]
	fn the_tuning_tells_the_speed_of_the_archive() {
		let mut regulator = PriceRegulator::new(THREADS, None);
		regulator.learn_disk(serial_disk());

		written_at(&mut regulator, DISK);

		let speed = regulator.tuning().and_then(|tuning| tuning.archive_speed);
		assert!(speed.is_some_and(|speed| (speed - DISK).abs() < 1.0));
	}

	#[test]
	fn packing_slower_than_the_minimum_speed_raises_the_price() {
		let mut regulator = PriceRegulator::new(THREADS, Some(1 << 30));

		run(&mut regulator, 3, report(0.0, 1e-8));

		assert!(priced(&regulator, 1e-8) > 1e-8);
	}
}

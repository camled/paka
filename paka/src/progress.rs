use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64};
use std::time::Duration;

use crate::codec::CodecSetting;
use crate::regulator::Tuning;

const POISONED: &str = "a thread panicked while recording how packing goes";

/// Stage of an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
	/// Enumerating the source files.
	Scanning,
	/// Reading the files to find those that share contents, which are packed next to
	/// each other.
	Arranging,
	/// Reading, compressing and writing blocks.
	Packing,
	/// Writing the archive index.
	Indexing,
	/// Reading, decompressing and writing files.
	Extracting,
}

const STAGES: [Stage; 5] = [
	Stage::Scanning,
	Stage::Arranging,
	Stage::Packing,
	Stage::Indexing,
	Stage::Extracting,
];

/// The counters of an operation read at one moment.
#[derive(Clone, Copy, Debug)]
pub struct Counters {
	/// Current stage.
	pub stage: Stage,
	/// Number of worker threads.
	pub threads: u32,
	/// Files to process.
	pub files_total: u64,
	/// Files processed; when extracting, files written.
	pub files_done: u64,
	/// The files gone through before packing, to find those that share contents.
	pub arranging: Work,
	/// Bytes of file data to process; when packing, less the duplicates once they
	/// are found, which are stored with another file without being read again.
	pub bytes_total: u64,
	/// Bytes of file data processed; when packing, without the duplicates.
	pub bytes_done: u64,
	/// Compressed bytes: written to the archive or, when extracting, the part of
	/// the blocks read that the extracted files take.
	pub packed_bytes: u64,
	/// When extracting, bytes of the files written; unlike `bytes_done`, without
	/// the files that could not be written.
	pub extracted_bytes: u64,
	/// Files and directories skipped.
	pub skipped: u64,
	/// Files found to hold what an earlier file holds, stored once.
	pub duplicate_files: u64,
	/// The bytes of those files.
	pub duplicate_bytes: u64,
	/// The bytes of the blocks that hardly compress, packed the fastest way.
	pub incompressible_bytes: u64,
	/// Blocks compressed with a neighbouring setting as well, to learn how the two
	/// compare.
	pub trials: u64,
	/// Of those, the blocks the neighbouring setting packed smaller.
	pub won_trials: u64,
	/// Times blocks alike moved to another setting.
	pub moves: u64,
	/// Number of the most recently started file.
	pub current_file: u32,
	/// Total time the workers spent reading.
	pub read_time: Duration,
	/// Total time the workers spent compressing or decompressing.
	pub codec_time: Duration,
	/// Total time the workers spent writing.
	pub write_time: Duration,
}

impl Counters {
	/// What the current stage has gone through of the bytes of file data it has to.
	pub fn stage_work(&self) -> Work {
		match self.stage {
			Stage::Arranging => self.arranging,
			_ => Work {
				done: self.bytes_done,
				total: self.bytes_total,
			},
		}
	}
}

/// Bytes a stage of an operation has gone through, of those it has to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Work {
	/// The bytes gone through.
	pub done: u64,
	/// The bytes the stage has to go through.
	pub total: u64,
}

impl Work {
	/// The bytes still to go through.
	pub fn left(&self) -> u64 {
		self.total.saturating_sub(self.done)
	}
}

/// Counters describing the course of an operation, and its cancellation flag.
///
/// The library's worker threads only add to the counters; the program reads them
/// at its own pace through [`Progress::counters`].
#[derive(Default)]
pub struct Progress {
	cancelled: AtomicBool,
	stage: AtomicU8,
	threads: AtomicU32,
	files_total: AtomicU64,
	files_done: AtomicU64,
	bytes_to_arrange: AtomicU64,
	bytes_arranged: AtomicU64,
	bytes_total: AtomicU64,
	bytes_done: AtomicU64,
	packed_bytes: AtomicU64,
	extracted_bytes: AtomicU64,
	skipped: AtomicU64,
	duplicate_files: AtomicU64,
	duplicate_bytes: AtomicU64,
	incompressible_bytes: AtomicU64,
	trials: AtomicU64,
	won_trials: AtomicU64,
	moves: AtomicU64,
	current_file: AtomicU32,
	read_nanos: AtomicU64,
	codec_nanos: AtomicU64,
	write_nanos: AtomicU64,
	/// The settings the blocks were compressed with, in the order of their first
	/// use.
	settings: Mutex<Vec<SettingUse>>,
	/// What the automatic choice prices the codec's time by; none until the disks
	/// are measured.
	tuning: Mutex<Option<Tuning>>,
}

/// The blocks compressed with one setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingUse {
	pub setting: CodecSetting,
	pub blocks: u32,
	/// The size of the blocks before compression.
	pub bytes: u64,
	/// The size of the blocks after compression.
	pub packed_bytes: u64,
}

/// What one worker did with one block.
#[derive(Clone, Copy, Default)]
pub(crate) struct BlockReport {
	pub files: u64,
	pub bytes: u64,
	/// The bytes the codec compressed: those of the block but the parts that other
	/// blocks store.
	pub coded_bytes: u64,
	pub packed_bytes: u64,
	pub read_time: Duration,
	pub codec_time: Duration,
	/// The time from the end of compressing the block to its end in the archive.
	pub write_time: Duration,
	/// The part of `write_time` the archive took to take the block, past the waiting
	/// for the other threads to write theirs.
	pub own_write_time: Duration,
	/// When the read of the block ended, since packing began.
	pub read_end: Duration,
	/// The time the thread waited for planning to hand the block out: blocks are
	/// planned as comparing settles which files are copies of others.
	pub planning_wait: Duration,
	/// Whether the block hardly compresses.
	pub is_incompressible: bool,
	/// Whether the block was compressed with a neighbouring setting as well.
	pub is_trial: bool,
	/// Whether the neighbouring setting packed the block smaller.
	pub won_trial: bool,
	/// Whether blocks alike moved to the setting of this one with it.
	pub moved: bool,
}

impl Progress {
	/// Creates zeroed counters.
	pub fn new() -> Self {
		Self::default()
	}

	/// Asks the operation to stop; workers stop after their current block, or in
	/// the middle of it with LZMA2.
	pub fn cancel(&self) {
		self.cancelled.store(true, Relaxed);
	}

	/// Whether the operation was asked to stop.
	pub fn is_cancelled(&self) -> bool {
		self.cancelled.load(Relaxed)
	}

	/// Reads the current state of the counters.
	pub fn counters(&self) -> Counters {
		Counters {
			stage: STAGES[usize::from(self.stage.load(Relaxed))],
			threads: self.threads.load(Relaxed),
			files_total: self.files_total.load(Relaxed),
			files_done: self.files_done.load(Relaxed),
			arranging: Work {
				done: self.bytes_arranged.load(Relaxed),
				total: self.bytes_to_arrange.load(Relaxed),
			},
			bytes_total: self.bytes_total.load(Relaxed),
			bytes_done: self.bytes_done.load(Relaxed),
			packed_bytes: self.packed_bytes.load(Relaxed),
			extracted_bytes: self.extracted_bytes.load(Relaxed),
			skipped: self.skipped.load(Relaxed),
			duplicate_files: self.duplicate_files.load(Relaxed),
			duplicate_bytes: self.duplicate_bytes.load(Relaxed),
			incompressible_bytes: self.incompressible_bytes.load(Relaxed),
			trials: self.trials.load(Relaxed),
			won_trials: self.won_trials.load(Relaxed),
			moves: self.moves.load(Relaxed),
			current_file: self.current_file.load(Relaxed),
			read_time: Duration::from_nanos(self.read_nanos.load(Relaxed)),
			codec_time: Duration::from_nanos(self.codec_nanos.load(Relaxed)),
			write_time: Duration::from_nanos(self.write_nanos.load(Relaxed)),
		}
	}

	/// The settings the blocks packed so far were compressed with, in the order of
	/// their first use.
	pub fn settings(&self) -> Vec<SettingUse> {
		self.settings.lock().expect(POISONED).clone()
	}

	/// What the automatic choice prices the codec's time by; none until packing
	/// measures the disks, and when it does not: with fixed compression or one
	/// thread.
	pub fn tuning(&self) -> Option<Tuning> {
		*self.tuning.lock().expect(POISONED)
	}

	pub(crate) fn enter(&self, stage: Stage) {
		self.stage.store(stage as u8, Relaxed);
	}

	pub(crate) fn set_threads(&self, threads: usize) {
		self.threads.store(threads as u32, Relaxed);
	}

	pub(crate) fn file_found(&self, len: u64) {
		self.files_total.fetch_add(1, Relaxed);
		self.bytes_total.fetch_add(len, Relaxed);
	}

	pub(crate) fn set_totals(&self, files: u64, bytes: u64) {
		self.files_total.store(files, Relaxed);
		self.bytes_total.store(bytes, Relaxed);
	}

	/// Counts the files found to hold what an earlier file holds as done, and their
	/// bytes as not to be processed: packing stores them with that file.
	pub(crate) fn duplicates_found(&self, files: u64, bytes: u64) {
		self.duplicate_files.fetch_add(files, Relaxed);
		self.duplicate_bytes.fetch_add(bytes, Relaxed);
		self.files_done.fetch_add(files, Relaxed);
		// Packing with other counters than scanning counted no bytes to take them from.
		let leave_out = |total: u64| Some(total.saturating_sub(bytes));
		let _ = self.bytes_total.try_update(Relaxed, Relaxed, leave_out);
	}

	pub(crate) fn add_bytes_to_arrange(&self, bytes: u64) {
		self.bytes_to_arrange.fetch_add(bytes, Relaxed);
	}

	pub(crate) fn add_arranged_bytes(&self, bytes: u64) {
		self.bytes_arranged.fetch_add(bytes, Relaxed);
	}

	pub(crate) fn file_started(&self, file: u32) {
		self.current_file.store(file, Relaxed);
	}

	pub(crate) fn file_skipped(&self) {
		self.skipped.fetch_add(1, Relaxed);
	}

	/// Takes the skipped files that are packed again, of `bytes` in all by now,
	/// back to the files that are to be packed.
	pub(crate) fn files_packed_again(&self, files: u64, bytes: u64) {
		self.skipped.fetch_sub(files, Relaxed);
		self.files_done.fetch_sub(files, Relaxed);
		self.bytes_total.fetch_add(bytes, Relaxed);
	}

	/// Takes the skipped files that are no longer there out of the count.
	pub(crate) fn files_gone(&self, files: u64) {
		self.skipped.fetch_sub(files, Relaxed);
		self.files_done.fetch_sub(files, Relaxed);
		self.files_total.fetch_sub(files, Relaxed);
	}

	pub(crate) fn add_extracted_bytes(&self, bytes: u64) {
		self.extracted_bytes.fetch_add(bytes, Relaxed);
	}

	pub(crate) fn tune(&self, tuning: Option<Tuning>) {
		*self.tuning.lock().expect(POISONED) = tuning;
	}

	/// Adds the blocks of `added` to those of its setting.
	pub(crate) fn count_blocks(&self, added: SettingUse) {
		let mut settings = self.settings.lock().expect(POISONED);
		match settings
			.iter_mut()
			.find(|used| used.setting == added.setting)
		{
			Some(used) => {
				used.blocks += added.blocks;
				used.bytes += added.bytes;
				used.packed_bytes += added.packed_bytes;
			}
			None => settings.push(added),
		}
	}

	pub(crate) fn block_done(&self, report: &BlockReport) {
		self.files_done.fetch_add(report.files, Relaxed);
		self.bytes_done.fetch_add(report.bytes, Relaxed);
		self.packed_bytes.fetch_add(report.packed_bytes, Relaxed);
		if report.is_incompressible {
			self.incompressible_bytes.fetch_add(report.bytes, Relaxed);
		}
		self.trials.fetch_add(u64::from(report.is_trial), Relaxed);
		self.won_trials
			.fetch_add(u64::from(report.won_trial), Relaxed);
		self.moves.fetch_add(u64::from(report.moved), Relaxed);
		self.read_nanos
			.fetch_add(report.read_time.as_nanos() as u64, Relaxed);
		self.codec_nanos
			.fetch_add(report.codec_time.as_nanos() as u64, Relaxed);
		self.write_nanos
			.fetch_add(report.write_time.as_nanos() as u64, Relaxed);
	}
}

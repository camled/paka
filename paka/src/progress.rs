use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64};
use std::time::Duration;

use crate::codec::CodecSetting;

const POISONED: &str = "a thread panicked while counting the settings used";

/// Stage of an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
	/// Enumerating the source files.
	Scanning,
	/// Looking for files with the same contents.
	Comparing,
	/// Reading, compressing and writing blocks.
	Packing,
	/// Writing the archive index.
	Indexing,
	/// Reading, decompressing and writing files.
	Extracting,
}

const STAGES: [Stage; 5] = [
	Stage::Scanning,
	Stage::Comparing,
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
	/// Directories found while scanning.
	pub directories: u64,
	/// Files to process.
	pub files_total: u64,
	/// Files processed; when extracting, files written.
	pub files_done: u64,
	/// Bytes of file data to process.
	pub bytes_total: u64,
	/// Bytes of file data processed.
	pub bytes_done: u64,
	/// Compressed bytes: written to the archive or read from it.
	pub packed_bytes: u64,
	/// When extracting, bytes of the files written; unlike `bytes_done`, without
	/// the files that could not be written.
	pub extracted_bytes: u64,
	/// Files and directories skipped.
	pub skipped: u64,
	/// Number of the most recently started file.
	pub current_file: u32,
	/// Total time the workers spent reading.
	pub read_time: Duration,
	/// Total time the workers spent compressing or decompressing.
	pub codec_time: Duration,
	/// Total time the workers spent writing.
	pub write_time: Duration,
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
	directories: AtomicU64,
	files_total: AtomicU64,
	files_done: AtomicU64,
	bytes_total: AtomicU64,
	bytes_done: AtomicU64,
	packed_bytes: AtomicU64,
	extracted_bytes: AtomicU64,
	skipped: AtomicU64,
	current_file: AtomicU32,
	read_nanos: AtomicU64,
	codec_nanos: AtomicU64,
	write_nanos: AtomicU64,
	/// The settings the blocks were compressed with, in the order of their first
	/// use.
	settings: Mutex<Vec<SettingUse>>,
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
	pub packed_bytes: u64,
	pub read_time: Duration,
	pub codec_time: Duration,
	pub write_time: Duration,
	/// When the read of the block ended, since packing began.
	pub read_end: Duration,
}

impl Progress {
	/// Creates zeroed counters.
	pub fn new() -> Self {
		Self::default()
	}

	/// Asks the operation to stop; workers finish after their current block.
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
			directories: self.directories.load(Relaxed),
			files_total: self.files_total.load(Relaxed),
			files_done: self.files_done.load(Relaxed),
			bytes_total: self.bytes_total.load(Relaxed),
			bytes_done: self.bytes_done.load(Relaxed),
			packed_bytes: self.packed_bytes.load(Relaxed),
			extracted_bytes: self.extracted_bytes.load(Relaxed),
			skipped: self.skipped.load(Relaxed),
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

	pub(crate) fn enter(&self, stage: Stage) {
		self.stage.store(stage as u8, Relaxed);
	}

	pub(crate) fn set_threads(&self, threads: usize) {
		self.threads.store(threads as u32, Relaxed);
	}

	pub(crate) fn directory_found(&self) {
		self.directories.fetch_add(1, Relaxed);
	}

	pub(crate) fn file_found(&self, len: u64) {
		self.files_total.fetch_add(1, Relaxed);
		self.bytes_total.fetch_add(len, Relaxed);
	}

	pub(crate) fn set_totals(&self, files: u64, bytes: u64) {
		self.files_total.store(files, Relaxed);
		self.bytes_total.store(bytes, Relaxed);
	}

	pub(crate) fn file_started(&self, file: u32) {
		self.current_file.store(file, Relaxed);
	}

	pub(crate) fn file_skipped(&self) {
		self.skipped.fetch_add(1, Relaxed);
	}

	pub(crate) fn add_extracted_bytes(&self, bytes: u64) {
		self.extracted_bytes.fetch_add(bytes, Relaxed);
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
		self.read_nanos
			.fetch_add(report.read_time.as_nanos() as u64, Relaxed);
		self.codec_nanos
			.fetch_add(report.codec_time.as_nanos() as u64, Relaxed);
		self.write_nanos
			.fetch_add(report.write_time.as_nanos() as u64, Relaxed);
	}
}

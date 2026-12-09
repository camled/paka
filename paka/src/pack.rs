use std::collections::BTreeMap;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::iter;
use std::ops::RangeInclusive;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Barrier, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use zstd::bulk::Compressor;
use zstd::zstd_safe::CParameter;

use crate::archive::Archive;
use crate::choice::{Policy, Preference};
use crate::codec::{CodecSetting, Encoder, packed_bound};
use crate::disk_gauge::{DiskGauge, Moment};
use crate::duplicates::Duplicates;
use crate::error::{Error, Failure, InvalidInput, IoAction, SkipReason};
use crate::format::{Codec, Footer, Index, MAX_BLOCK_LEN, NO_BLOCK, encode_header};
use crate::ladder::Rung;
use crate::lanes::{Lanes, even_starts};
use crate::layout::Layout;
use crate::positional::read_exact_at;
use crate::probe::Probe;
use crate::progress::{BlockReport, Progress, SettingUse, Stage};
use crate::resources::{LARGEST_AUTO_BLOCK, block_size_for, memory_budget, threads_fitting};
use crate::scan::Scan;
use crate::tuner::{Measurement, Tuner};
use crate::{default_threads, duplicates, layout, report, win32, workers};

/// Block sizes accepted by [`PackOptions::block_size`], in bytes.
pub const BLOCK_SIZES: RangeInclusive<u32> = (4 << 10)..=MAX_BLOCK_LEN;

/// The index is small, so its level is fixed instead of following the data level.
const INDEX_LEVEL: i32 = 3;
const POISONED: &str = "a packing thread panicked while holding a lock";

/// Sizes of the blocks an archive is made of, in bytes. Archives packed so far have
/// both equal, but the format keeps them apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BlockSizes {
	/// Files shorter than this share blocks, and a shared block never exceeds it.
	pub small: u32,
	/// Block length of the files that have blocks of their own.
	pub large: u32,
}

impl BlockSizes {
	fn equal(size: u32) -> Self {
		BlockSizes {
			small: size,
			large: size,
		}
	}
}

/// How to pack.
#[derive(Clone, Copy, Debug)]
pub struct PackOptions {
	/// How the blocks are compressed.
	pub compression: Compression,
	/// Number of worker threads, at least one.
	pub threads: usize,
}

/// How the blocks of an archive are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
	/// Each block with the setting that suits its data; the blocks are sized to the
	/// data and the threads.
	Auto(AutoCompression),
	/// Every block with the same setting and of the same size.
	Fixed(FixedCompression),
}

/// What [`Compression::Auto`] aims at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoCompression {
	/// How the time packing takes is weighed against the size of the archive.
	pub preference: Preference,
	/// The bytes a second packing keeps up at least, at the cost of the size of the
	/// archive, if given.
	pub min_speed: Option<u64>,
}

/// The setting and the block size of [`Compression::Fixed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedCompression {
	/// The codec of the blocks and its parameters.
	pub codec: CodecSetting,
	/// Size of the blocks of the archive in bytes, within [`BLOCK_SIZES`]: files
	/// shorter than it share blocks of up to this size, longer ones are cut into
	/// blocks of it. Larger blocks compress better; smaller ones make a single file
	/// cheaper to extract and spread the work over more threads.
	pub block_size: u32,
}

impl Default for PackOptions {
	fn default() -> Self {
		PackOptions {
			compression: Compression::Auto(AutoCompression {
				preference: Preference::Normal,
				min_speed: None,
			}),
			threads: default_threads(),
		}
	}
}

/// The memory packing takes, told before the files are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackMemory {
	/// Bytes the threads take at most, roughly; automatic compression is taken at
	/// its largest blocks.
	pub bytes: u64,
	/// Threads that run: fewer than asked when more do not fit in the memory.
	pub threads: usize,
	/// Settings automatic compression leaves out because they do not fit in the
	/// memory, from the weakest.
	pub left_out: Vec<CodecSetting>,
}

impl PackOptions {
	/// The memory packing with these options takes, within half of the memory
	/// available now: what does not fit is left out.
	pub fn memory(&self) -> Result<PackMemory, Error> {
		let budget = memory_budget()?;
		Ok(match self.compression {
			Compression::Fixed(fixed) => {
				let largest_block = fixed.block_size as usize;
				fit_fixed(fixed.codec, self.threads, largest_block, budget).memory(Vec::new())
			}
			Compression::Auto(auto) => {
				let rungs = auto.preference.rungs();
				let fit = fit_auto(rungs, self.threads, LARGEST_AUTO_BLOCK, budget);
				let left_out = rungs[fit.settings.len()..].iter();
				fit.memory(left_out.map(|rung| rung.setting).collect())
			}
		})
	}

	fn validate(&self) -> Result<(), Error> {
		if let Compression::Fixed(fixed) = self.compression {
			fixed.validate()?;
		}
		if self.threads == 0 {
			return Err(Error::argument("At least one thread is needed"));
		}
		Ok(())
	}
}

impl FixedCompression {
	fn validate(&self) -> Result<(), Error> {
		self.codec.validate()?;
		if !BLOCK_SIZES.contains(&self.block_size) {
			return Err(Error::argument(format!(
				"A block size must be between {} and {}",
				report::bytes(u64::from(*BLOCK_SIZES.start())),
				report::bytes(u64::from(*BLOCK_SIZES.end()))
			)));
		}
		Ok(())
	}
}

impl fmt::Display for Compression {
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		match self {
			Compression::Auto(AutoCompression {
				preference,
				min_speed: None,
			}) => write!(formatter, "automatic, {preference}"),
			Compression::Auto(AutoCompression {
				preference,
				min_speed: Some(speed),
			}) => write!(
				formatter,
				"automatic, {preference}, at least {}/s",
				report::bytes(*speed)
			),
			Compression::Fixed(fixed) => write!(
				formatter,
				"{}, block size {}",
				fixed.codec,
				report::bytes(u64::from(fixed.block_size))
			),
		}
	}
}

/// The outcome of a completed [`Scan::pack`].
#[derive(Debug)]
pub struct PackSummary {
	/// Files stored in the archive.
	pub files: u64,
	/// Total size of the stored files.
	pub source_bytes: u64,
	/// Size of the archive.
	pub archive_bytes: u64,
	/// Number of compressed blocks.
	pub blocks: u32,
	/// Time spent writing the index.
	pub index_time: Duration,
	/// Files that could not be read and were left out.
	pub failures: Vec<Failure>,
	/// The settings the blocks were compressed with, in the order of their first
	/// use.
	pub settings: Vec<SettingUse>,
}

impl Scan {
	/// Writes the scanned files to a new archive.
	///
	/// A file that cannot be read is left out and reported in
	/// [`PackSummary::failures`]. If packing fails or is cancelled, no archive is left.
	pub fn pack(
		&self,
		archive: &Path,
		options: &PackOptions,
		progress: &Progress,
	) -> Result<PackSummary, Error> {
		options.validate()?;
		let mut writer = ArchiveWriter::create(archive)?;
		writer.append(&encode_header(0))?;
		let blocks = BlockSizes::equal(self.block_size(options));
		let written = self.write_blocks(&mut writer, options, blocks, progress)?;
		let index_started = Instant::now();
		write_index(&mut writer, &written.index)?;
		writer.seal()?;
		// Packing succeeds only once the archive is on the disk.
		writer.flush_to_disk()?;
		writer.keep()?;
		Ok(written.summary(writer.position, index_started.elapsed()))
	}

	/// Appends the scanned files to an existing archive. A file with the path of one
	/// in the archive takes its place; the data of the replaced file stays in the
	/// archive, unused.
	///
	/// The archive keeps its own block sizes, whatever the options say. A file that
	/// cannot be read is left out and reported in [`PackSummary::failures`]. If
	/// adding fails, is cancelled or is interrupted, the archive is left as it was.
	/// Adding is refused while another program writes the archive, when a path
	/// would clash with one in the archive, and when the archive holds data this
	/// version does not know, which the new index would lose.
	pub fn add_to(
		&self,
		archive: &Path,
		options: &PackOptions,
		progress: &Progress,
	) -> Result<PackSummary, Error> {
		options.validate()?;
		// Opened for writing first, so that no other program writes the archive
		// between reading it and adding to it.
		let mut writer = ArchiveWriter::open_exclusive(archive)?;
		let Archive {
			index: existing,
			len: original_len,
			..
		} = Archive::open(archive)?;
		if existing.has_unknown_sections {
			return Err(Error::Unsupported(
				"adding files would lose data that this version of Paka does not know".into(),
			));
		}
		self.validate_addition(&existing)?;
		writer.start_after(original_len)?;
		let added = self.extend_archive(&mut writer, &existing, options, progress);
		match added {
			Err(cause) => match writer.truncate(original_len) {
				Ok(()) => Err(cause),
				Err(error) => {
					let action = IoAction::Restore {
						cause: Box::new(cause),
						archive: archive.to_owned(),
					};
					Err(Error::io(action, error))
				}
			},
			summary => summary,
		}
	}

	fn extend_archive(
		&self,
		writer: &mut ArchiveWriter,
		existing: &Index,
		options: &PackOptions,
		progress: &Progress,
	) -> Result<PackSummary, Error> {
		let written = self.write_blocks(writer, options, block_sizes_of(existing), progress)?;
		let index_started = Instant::now();
		write_index(writer, &existing.with_added(&written.index)?)?;
		// The header takes the new length only once the data it covers is on the
		// disk, so that an interruption leaves the archive as it was.
		writer.flush_to_disk()?;
		writer.seal()?;
		// Adding succeeds only once the new length is on the disk.
		writer.flush_to_disk()?;
		Ok(written.summary(writer.position, index_started.elapsed()))
	}

	/// The size of the blocks of a new archive.
	fn block_size(&self, options: &PackOptions) -> u32 {
		match options.compression {
			Compression::Auto(auto) => {
				let total = self.files().iter().map(|file| file.size()).sum();
				block_size_for(total, options.threads, auto.preference.blocks_per_thread())
			}
			Compression::Fixed(fixed) => fixed.block_size,
		}
	}

	/// Writes the blocks of the scanned files, of the given sizes, where the writer
	/// stands and describes them.
	fn write_blocks(
		&self,
		writer: &mut ArchiveWriter,
		options: &PackOptions,
		blocks: BlockSizes,
		progress: &Progress,
	) -> Result<Written, Error> {
		progress.set_threads(options.threads);
		progress.enter(Stage::Comparing);
		let duplicates = duplicates::find(self, options.threads, progress);
		let originals = duplicates.originals();
		let layout = layout::plan(self, blocks, originals)?;
		let (duplicate_files, duplicate_bytes) = duplicates_size(&layout.index, originals);
		// Before the stage changes: its first reading shows the bytes to pack alone.
		progress.duplicates_found(duplicate_files, duplicate_bytes);
		progress.enter(Stage::Packing);
		let blocks = layout.index.block_count() as usize;
		let largest_block = layout.index.block_raw.iter().copied().max().unwrap_or(0) as usize;
		let total = layout
			.index
			.block_raw
			.iter()
			.map(|&len| u64::from(len))
			.sum();
		let threads = options.threads.min(blocks);
		let (policy, workers) =
			plan_compression(options.compression, threads, largest_block, total)?;
		let lane_starts: Vec<usize> = even_starts(workers, blocks).collect();
		let gate = (policy.learns_disk() && workers > 1).then(|| Gate {
			barrier: Barrier::new(workers),
			gauge: Mutex::new(DiskGauge::new(workers)),
		});
		let packer = Packer {
			scan: self,
			layout: &layout,
			duplicates: &duplicates,
			policy,
			largest_block,
			progress,
			lanes: Lanes::new(&lane_starts, blocks),
			gate,
			started: Instant::now(),
			has_failed: AtomicBool::new(false),
			output: Mutex::new(Output::new(writer, layout.index.block_count())),
			skipped: Mutex::default(),
		};
		packer.run(workers)?;
		let packed = packer.finish();
		let mut index = layout.index;
		index.block_position = packed.block_position;
		index.block_packed = packed.block_packed;
		index.block_codec = packed.block_codec;
		let settings = progress.settings();
		progress.enter(Stage::Indexing);
		leave_out(&mut index, packed.skipped.keys().copied());
		let failures = skipped_failures(&index, packed.skipped);
		Ok(Written {
			index,
			failures,
			settings,
		})
	}
}

/// The scanned files once their blocks are written.
struct Written {
	/// The files and the blocks written for them, as if they were all of an archive.
	index: Index,
	/// Files that could not be read and were left out.
	failures: Vec<Failure>,
	/// The settings the blocks were compressed with.
	settings: Vec<SettingUse>,
}

impl Written {
	fn summary(self, archive_bytes: u64, index_time: Duration) -> PackSummary {
		PackSummary {
			files: u64::from(self.index.file_count()) - self.failures.len() as u64,
			source_bytes: self.index.stored_bytes(),
			archive_bytes,
			blocks: self.index.block_count(),
			index_time,
			failures: self.failures,
			settings: self.settings,
		}
	}
}

/// The block sizes an archive was packed with.
fn block_sizes_of(index: &Index) -> BlockSizes {
	BlockSizes {
		small: index.shared_limit,
		large: index.chunk_len,
	}
}

/// How many files are stored with another file, and their bytes.
fn duplicates_size(index: &Index, originals: &[u32]) -> (u64, u64) {
	let (mut files, mut bytes) = (0, 0);
	for (file, &original) in originals.iter().enumerate() {
		if original != file as u32 {
			files += 1;
			bytes += index.lengths[file];
		}
	}
	(files, bytes)
}

/// Marks the skipped files as having no data in the archive.
fn leave_out(index: &mut Index, skipped: impl Iterator<Item = u32>) {
	for file in skipped {
		index.file_block[file as usize] = NO_BLOCK;
	}
}

/// The skipped files, given by number with the reason, as failures.
fn skipped_failures(index: &Index, skipped: BTreeMap<u32, SkipReason>) -> Vec<Failure> {
	let failure = |(file, reason)| Failure {
		path: index.paths.get(file as usize).to_owned(),
		reason,
	};
	skipped.into_iter().map(failure).collect()
}

fn write_index(writer: &mut ArchiveWriter, index: &Index) -> Result<(), Error> {
	let raw = index.encode();
	let packed = index_compressor()
		.and_then(|mut compressor| compressor.compress(&raw))
		.map_err(|error| Error::io(IoAction::CompressIndex, error))?;
	let too_large = |_| Error::Invalid(InvalidInput::IndexTooLarge);
	let footer = Footer {
		index_position: writer.position,
		index_packed_len: u32::try_from(packed.len()).map_err(too_large)?,
		index_raw_len: u32::try_from(raw.len()).map_err(too_large)?,
	};
	writer.append(&packed)?;
	writer.append(&footer.encode())
}

/// A compressor of the index whose frames carry a checksum, verified on
/// decompression.
fn index_compressor() -> io::Result<Compressor<'static>> {
	let mut compressor = Compressor::new(INDEX_LEVEL)?;
	compressor.set_parameter(CParameter::ChecksumFlag(true))?;
	Ok(compressor)
}

/// The policy that sets the codec of each block, and how many of the `threads`
/// run it within the memory budget.
fn plan_compression(
	compression: Compression,
	threads: usize,
	largest_block: usize,
	total: u64,
) -> Result<(Policy, usize), Error> {
	let budget = memory_budget()?;
	Ok(match compression {
		Compression::Fixed(fixed) => {
			let fit = fit_fixed(fixed.codec, threads, largest_block, budget);
			(Policy::Fixed(fit.settings), fit.workers)
		}
		Compression::Auto(auto) => {
			let rungs = auto.preference.rungs();
			let fit = fit_auto(rungs, threads, largest_block, budget);
			let tuner = Tuner::new(
				auto.preference,
				fit.settings,
				fit.workers,
				total,
				auto.min_speed,
			);
			(Policy::Auto(Box::new(Mutex::new(tuner))), fit.workers)
		}
	})
}

/// The settings packing may use and the threads that run them within a memory
/// budget.
struct MemoryFit<S> {
	settings: S,
	workers: usize,
	/// The memory each worker takes at most, in bytes.
	per_worker: u64,
}

impl<S> MemoryFit<S> {
	fn memory(&self, left_out: Vec<CodecSetting>) -> PackMemory {
		PackMemory {
			bytes: self.per_worker * self.workers as u64,
			threads: self.workers,
			left_out,
		}
	}
}

/// Fixed compression keeps its setting and drops the threads that do not fit.
fn fit_fixed(
	setting: CodecSetting,
	threads: usize,
	largest_block: usize,
	budget: u64,
) -> MemoryFit<CodecSetting> {
	let per_worker = block_buffers(largest_block) + setting.memory(largest_block);
	MemoryFit {
		settings: setting,
		workers: threads.min(threads_fitting(budget, per_worker)),
		per_worker,
	}
}

/// The automatic choice keeps the threads and drops the rungs that take too much
/// memory for them; only when the fastest does, it drops threads.
fn fit_auto(
	rungs: &'static [Rung],
	threads: usize,
	largest_block: usize,
	budget: u64,
) -> MemoryFit<&'static [Rung]> {
	// A trial compresses the block once more, into a buffer of its own.
	let buffers = block_buffers(largest_block) + packed_bound(largest_block) as u64;
	let per_worker = |rung: &Rung| buffers + rung.setting.memory(largest_block);
	let workers = threads.min(threads_fitting(budget, per_worker(&rungs[0])));
	let fit = rungs
		.iter()
		.take_while(|rung| threads_fitting(budget, per_worker(rung)) >= workers)
		.count();
	let settings = &rungs[..fit];
	MemoryFit {
		settings,
		workers,
		per_worker: settings.iter().map(per_worker).max().unwrap_or(buffers),
	}
}

/// The block a worker reads and the room for its compressed form.
fn block_buffers(largest_block: usize) -> u64 {
	(largest_block + packed_bound(largest_block)) as u64
}

/// Appends to the archive file, strictly sequentially. Until [`ArchiveWriter::keep`]
/// the system deletes the file as soon as the writer is gone.
struct ArchiveWriter {
	file: File,
	path: PathBuf,
	position: u64,
}

impl ArchiveWriter {
	fn create(path: &Path) -> Result<Self, Error> {
		let file = win32::create_pending(path)
			.map_err(|error| Error::io(IoAction::Create(path.to_owned()), error))?;
		Ok(ArchiveWriter {
			file,
			path: path.to_owned(),
			position: 0,
		})
	}

	/// Opens an archive for writing, which other programs may read meanwhile but
	/// not write.
	fn open_exclusive(path: &Path) -> Result<Self, Error> {
		let file = OpenOptions::new()
			.write(true)
			.share_mode(FILE_SHARE_READ)
			.open(path)
			.map_err(|error| Error::io(IoAction::Open(path.to_owned()), error))?;
		Ok(ArchiveWriter {
			file,
			path: path.to_owned(),
			position: 0,
		})
	}

	/// Moves to the end of an archive of `len` bytes, to write after it; drops
	/// what an interrupted adding left there.
	fn start_after(&mut self, len: u64) -> Result<(), Error> {
		self.file
			.set_len(len)
			.and_then(|()| self.file.seek(SeekFrom::Start(len)))
			.map_err(|error| self.cannot_write(error))?;
		self.position = len;
		Ok(())
	}

	/// Cuts off what was written after the first `len` bytes.
	fn truncate(&self, len: u64) -> io::Result<()> {
		self.file.set_len(len)
	}

	fn append(&mut self, bytes: &[u8]) -> Result<(), Error> {
		self.file
			.write_all(bytes)
			.map_err(|error| self.cannot_write(error))?;
		self.position += bytes.len() as u64;
		Ok(())
	}

	/// Waits until what was written is on the disk.
	fn flush_to_disk(&self) -> Result<(), Error> {
		self.file
			.sync_data()
			.map_err(|error| self.cannot_write(error))
	}

	/// Writes the header with the length of everything written: from now on the
	/// archive holds it. Nothing may be appended after.
	fn seal(&mut self) -> Result<(), Error> {
		let header = encode_header(self.position);
		self.file
			.seek(SeekFrom::Start(0))
			.and_then(|_| self.file.write_all(&header))
			.map_err(|error| self.cannot_write(error))
	}

	fn keep(&self) -> Result<(), Error> {
		win32::keep(&self.file).map_err(|error| Error::io(IoAction::Keep(self.path.clone()), error))
	}

	fn cannot_write(&self, error: io::Error) -> Error {
		Error::io(IoAction::Write(self.path.clone()), error)
	}
}

/// The archive being written and where each block landed in it.
struct Output<'a> {
	writer: &'a mut ArchiveWriter,
	block_position: Vec<u64>,
	block_packed: Vec<u32>,
	block_codec: Vec<Codec>,
}

/// What the packing threads produced besides the block data.
struct Packed {
	block_position: Vec<u64>,
	block_packed: Vec<u32>,
	block_codec: Vec<Codec>,
	/// Unreadable files and why, by file number.
	skipped: BTreeMap<u32, SkipReason>,
}

/// Holds every thread but the first until the first has read its first block
/// alone; then measures the first reads of the others, at once.
struct Gate {
	barrier: Barrier,
	gauge: Mutex<DiskGauge>,
}

/// A worker's block packer, if one could be made.
type PackerResult<'p, 'a> = Result<BlockPacker<'p, 'a>, Error>;
/// A worker's block packer, and its first block read with the time that took.
type FirstRead<'p, 'a> = Result<(BlockPacker<'p, 'a>, Option<(u32, Duration)>), Error>;

/// State shared by the packing threads.
struct Packer<'a> {
	scan: &'a Scan,
	layout: &'a Layout,
	duplicates: &'a Duplicates,
	/// Sets the codec of each block.
	policy: Policy,
	largest_block: usize,
	progress: &'a Progress,
	lanes: Lanes,
	/// Where the policy learns what the disks give.
	gate: Option<Gate>,
	started: Instant,
	has_failed: AtomicBool,
	output: Mutex<Output<'a>>,
	/// Unreadable files and why, by file number.
	skipped: Mutex<BTreeMap<u32, SkipReason>>,
}

impl<'a> Output<'a> {
	fn new(writer: &'a mut ArchiveWriter, blocks: u32) -> Self {
		Output {
			writer,
			block_position: vec![0; blocks as usize],
			block_packed: vec![0; blocks as usize],
			block_codec: vec![Codec::Zstd; blocks as usize],
		}
	}
}

impl<'a> Packer<'a> {
	fn run(&self, workers: usize) -> Result<(), Error> {
		let results = workers::run(workers, "a packing thread panicked", |worker| {
			self.work(worker)
		});
		results.into_iter().collect::<Result<(), Error>>()?;
		if self.progress.is_cancelled() {
			return Err(Error::Cancelled);
		}
		Ok(())
	}

	fn work(&self, worker: usize) -> Result<(), Error> {
		let pack_blocks = || {
			let packer = BlockPacker::new(self);
			let (mut packer, first) = match &self.gate {
				Some(gate) if worker == 0 => self.read_alone(gate, packer),
				Some(gate) => self.read_in_round(gate, worker, packer),
				None => packer.map(|packer| (packer, None)),
			}?;
			if let Some((block, read_time)) = first {
				packer.compress(block, read_time)?;
			}
			while let Some(block) = self.claim_block(worker) {
				packer.pack(block)?;
			}
			Ok(())
		};
		pack_blocks().inspect_err(|_| self.has_failed.store(true, Relaxed))
	}

	/// The first thread's first read, alone: where the disks are measured, before
	/// the others start. Lets them start whatever came of it.
	fn read_alone<'p>(&'p self, gate: &Gate, packer: PackerResult<'p, 'a>) -> FirstRead<'p, 'a> {
		let read = self.read_first_block(0, packer);
		let mut gauge = gate.gauge.lock().expect(POISONED);
		if let Ok((_, Some((block, read_time)))) = &read {
			gauge.read_alone(self.raw_len(*block), *read_time);
		}
		gauge.open(Moment::now());
		drop(gauge);
		gate.barrier.wait();
		read
	}

	/// The first read of another thread, once the first thread's is in, at once
	/// with the others; the last of them tells the policy what the disks gave.
	fn read_in_round<'p>(
		&'p self,
		gate: &Gate,
		worker: usize,
		packer: PackerResult<'p, 'a>,
	) -> FirstRead<'p, 'a> {
		gate.barrier.wait();
		let read = self.read_first_block(worker, packer);
		let bytes = match &read {
			Ok((_, Some((block, _)))) => self.raw_len(*block),
			_ => 0,
		};
		let disk = gate
			.gauge
			.lock()
			.expect(POISONED)
			.read_in_round(bytes, Moment::now());
		if let Some(disk) = disk {
			self.policy.learn_disk(disk, self.progress);
		}
		read
	}

	/// Reads the first block of a worker, if any, into its block packer.
	fn read_first_block<'p>(
		&'p self,
		worker: usize,
		packer: PackerResult<'p, 'a>,
	) -> FirstRead<'p, 'a> {
		packer.map(|mut packer| {
			let first = self
				.claim_block(worker)
				.map(|block| (block, packer.read_timed(block)));
			(packer, first)
		})
	}

	fn raw_len(&self, block: u32) -> u64 {
		u64::from(self.layout.index.block_raw[block as usize])
	}

	/// Takes the next block for a worker; `None` when the work is over or has been
	/// stopped.
	fn claim_block(&self, worker: usize) -> Option<u32> {
		if self.has_failed.load(Relaxed) || self.progress.is_cancelled() {
			return None;
		}
		self.lanes.claim(worker).map(|block| block as u32)
	}

	/// Fills `target` with the data that a stored file has from `position` on. A
	/// file that cannot be read is skipped, and the data is taken from the next file
	/// with the same contents; if none can be read, zeros are left, so the block
	/// keeps its planned layout.
	fn read_source(&self, file: u32, position: u64, target: &mut [u8]) {
		if target.is_empty() {
			return;
		}
		let same_contents = iter::once(&file).chain(self.duplicates.copies(file));
		let is_read = same_contents.copied().any(|source| {
			let read = self.read_unchanged(source, position, target);
			read.inspect_err(|error| self.skip(source, error)).is_ok()
		});
		if !is_read {
			target.fill(0);
		}
	}

	fn read_unchanged(&self, file: u32, position: u64, target: &mut [u8]) -> io::Result<()> {
		let source = self
			.scan
			.open_unchanged(&self.scan.files()[file as usize])?;
		read_exact_at(&source, position, target)
	}

	fn skip(&self, file: u32, error: &io::Error) {
		let mut skipped = self.skipped.lock().expect(POISONED);
		if skipped.insert(file, SkipReason::of(error)).is_none() {
			self.progress.file_skipped();
		}
	}

	fn append(
		&self,
		block: u32,
		setting: CodecSetting,
		raw_len: usize,
		packed: &[u8],
	) -> Result<(), Error> {
		let mut output = self.output.lock().expect(POISONED);
		output.block_position[block as usize] = output.writer.position;
		output.block_packed[block as usize] = packed.len() as u32;
		output.block_codec[block as usize] = setting.codec();
		self.progress.count_blocks(SettingUse {
			setting,
			blocks: 1,
			bytes: raw_len as u64,
			packed_bytes: packed.len() as u64,
		});
		output.writer.append(packed)
	}

	fn finish(self) -> Packed {
		let output = self.output.into_inner().expect(POISONED);
		Packed {
			block_position: output.block_position,
			block_packed: output.block_packed,
			block_codec: output.block_codec,
			skipped: self.skipped.into_inner().expect(POISONED),
		}
	}
}

/// One packing thread: its encoder and buffers live for the whole run.
struct BlockPacker<'p, 'a> {
	packer: &'p Packer<'a>,
	probe: Probe,
	encoder: Encoder<'a>,
	raw: Vec<u8>,
	packed: Vec<u8>,
	/// Where a trial compresses the block to, sized on the first.
	tried: Vec<u8>,
}

/// Compresses a block with a setting into `packed`; tells what came of it.
fn measure(
	encoder: &mut Encoder<'_>,
	setting: CodecSetting,
	raw: &[u8],
	packed: &mut [u8],
) -> Result<Measurement, Error> {
	let started = Instant::now();
	let packed_len = encoder.encode(setting, raw, packed)?;
	Ok(Measurement {
		packed_bytes: packed_len as u64,
		codec_time: started.elapsed(),
	})
}

impl<'p, 'a> BlockPacker<'p, 'a> {
	fn new(packer: &'p Packer<'a>) -> Result<Self, Error> {
		let largest_block = packer.largest_block;
		Ok(BlockPacker {
			packer,
			probe: Probe::new()?,
			encoder: Encoder::new(largest_block, packer.progress)?,
			raw: vec![0; largest_block],
			packed: vec![0; packed_bound(largest_block)],
			tried: Vec::new(),
		})
	}

	fn pack(&mut self, block: u32) -> Result<(), Error> {
		let read_time = self.read_timed(block);
		self.compress(block, read_time)
	}

	/// Reads a block into the raw buffer; tells how long that took.
	fn read_timed(&mut self, block: u32) -> Duration {
		let read_started = Instant::now();
		self.read(block);
		read_started.elapsed()
	}

	/// Compresses a block read into the raw buffer, in `read_time`, and appends it
	/// to the archive.
	fn compress(&mut self, block: u32, read_time: Duration) -> Result<(), Error> {
		let packer = self.packer;
		let raw_len = packer.layout.index.block_raw[block as usize] as usize;
		let compress_started = Instant::now();
		let raw = &self.raw[..raw_len];
		let choice = packer.policy.choose(raw, &mut self.probe)?;
		let own = measure(&mut self.encoder, choice.setting, raw, &mut self.packed)?;
		let trial = match choice.trial {
			Some(setting) => {
				self.tried.resize(self.packed.len(), 0);
				Some(measure(&mut self.encoder, setting, raw, &mut self.tried)?)
			}
			None => None,
		};
		let (setting, kept) = match (choice.trial, trial) {
			(Some(setting), Some(trial)) if trial.packed_bytes < own.packed_bytes => {
				std::mem::swap(&mut self.packed, &mut self.tried);
				(setting, trial)
			}
			_ => (choice.setting, own),
		};
		let packed_len = kept.packed_bytes as usize;
		let write_started = Instant::now();
		packer.append(block, setting, raw_len, &self.packed[..packed_len])?;
		let report = BlockReport {
			files: packer.layout.files_ending_in(block),
			bytes: raw_len as u64,
			packed_bytes: packed_len as u64,
			read_time,
			codec_time: write_started - compress_started,
			write_time: write_started.elapsed(),
			read_end: compress_started - packer.started,
			is_incompressible: choice.is_incompressible(),
			is_trial: trial.is_some(),
			won_trial: setting != choice.setting,
			moved: choice.moved(),
		};
		packer
			.policy
			.record(choice, own, trial, &report, packer.progress);
		packer.progress.block_done(&report);
		Ok(())
	}

	/// Fills the raw buffer with the data of the block.
	fn read(&mut self, block: u32) {
		let layout = self.packer.layout;
		let first_file = layout.first_file(block);
		self.packer.progress.file_started(first_file);
		if layout.index.is_chunked(first_file) {
			self.read_chunk(block, first_file);
		} else {
			self.read_shared_files(block);
		}
	}

	fn read_chunk(&mut self, block: u32, file: u32) {
		let index = &self.packer.layout.index;
		let chunk = block - index.file_block[file as usize];
		let position = u64::from(chunk) * u64::from(index.chunk_len);
		let raw_len = index.block_raw[block as usize] as usize;
		self.packer
			.read_source(file, position, &mut self.raw[..raw_len]);
	}

	fn read_shared_files(&mut self, block: u32) {
		let layout = self.packer.layout;
		let index = &layout.index;
		for &file in layout.shared_files(block) {
			let start = index.file_offset[file as usize] as usize;
			let end = start + index.lengths[file as usize] as usize;
			self.packer.read_source(file, 0, &mut self.raw[start..end]);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::codec::Lzma2Level;

	const BLOCK: usize = 16 << 20;

	#[test]
	fn fixed_compression_runs_only_the_threads_that_fit_in_memory() {
		let setting = CodecSetting::Lzma2(Lzma2Level::Maximum);
		let per_worker = fit_fixed(setting, 1, BLOCK, u64::MAX).per_worker;

		let fit = fit_fixed(setting, 8, BLOCK, 3 * per_worker);

		assert_eq!(fit.workers, 3);
	}

	#[test]
	fn automatic_compression_leaves_out_strong_settings_before_threads() {
		let rungs = Preference::Maximum.rungs();
		let fastest = fit_auto(&rungs[..1], 1, BLOCK, u64::MAX).per_worker;

		let fit = fit_auto(rungs, 8, BLOCK, 8 * fastest);

		assert_eq!(fit.workers, 8);
		assert!(fit.settings.len() < rungs.len());
	}
}

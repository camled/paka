use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::iter;
use std::ops::RangeInclusive;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use zstd::bulk::Compressor;
use zstd::zstd_safe::CParameter;

use crate::archive::Archive;
use crate::archive_path::ArchivePath;
use crate::choice::{Policy, Preference};
use crate::codec::{CodecSetting, Encoder, Lzma2Level, packed_bound};
use crate::duplicates::{Candidates, Comparing, Verdict};
use crate::encryption::{Key, LOCKED_KEY_LEN, LockedKey, Password, Purpose, Seal};
use crate::error::{Error, Failure, InvalidInput, IoAction, SkipReason};
use crate::format::{
	Codec, Footer, HEADER_LEN, Header, Index, MAX_BLOCK_LEN, NO_BLOCK, Repeat, Repeats,
};
use crate::ladder::LADDER;
use crate::layout::{Piece, Plan, PlannedBlock};
use crate::positional::read_exact_at;
use crate::probe::Probe;
use crate::progress::{BlockReport, Progress, SettingUse, Stage};
use crate::repeats::RepeatFinder;
use crate::resources::{CodecMemory, MemoryBudget, ThreadMemory, block_size_near, smallest_block};
use crate::scan::{Scan, SourceFile};
use crate::tuner::{Measurement, Tuner};
use crate::{default_threads, disk_gauge, duplicates, pace, report, win32, workers};

/// Block sizes accepted by [`FixedCompression::block_size`], in bytes.
pub const BLOCK_SIZES: RangeInclusive<u32> = (4 << 10)..=MAX_BLOCK_LEN;

/// The index is small, so its level is fixed instead of following the data level.
const INDEX_LEVEL: i32 = 5;
const POISONED: &str = "a packing thread panicked while holding a lock";
/// How many times the files that changed while they were packed are packed again,
/// as they are by then; one that keeps changing is left out in the end.
const CHANGED_FILE_RETRIES: usize = 3;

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
#[derive(Clone, Debug)]
pub struct PackOptions {
	/// How the blocks are compressed.
	pub compression: Compression,
	/// Number of worker threads, at least one.
	pub threads: usize,
	/// The password to encrypt a new archive with, if any, or that of the encrypted
	/// archive to add to.
	pub password: Option<Password>,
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
				preference: Preference::NORMAL,
				min_speed: None,
			}),
			threads: default_threads(),
			password: None,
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
}

impl PackOptions {
	/// The memory packing with these options takes, within four fifths of the memory
	/// available now: automatic compression takes smaller blocks for all the threads
	/// to fit, those that still do not are left out, and the codecs that take much
	/// wait for one another.
	pub fn memory(&self) -> Result<PackMemory, Error> {
		let budget = MemoryBudget::available()?;
		let largest_block = match self.compression {
			Compression::Fixed(fixed) => fixed.block_size as usize,
			Compression::Auto(auto) => self.block_within(budget, auto.preference.largest_block()),
		};
		let per_thread = thread_memory(self.compression, largest_block);
		let plan = budget.plan(self.threads, per_thread);
		let workers = plan.workers as u64;
		let per_codec = codec_memory(self.compression, largest_block);
		// A codec that takes more than is left to the codecs still runs, alone.
		let codecs = (workers * per_codec).min(plan.codec_memory.max(per_codec));
		Ok(PackMemory {
			bytes: workers * per_thread.kept + codecs,
			threads: plan.workers,
		})
	}

	/// The largest block up to `largest` in which `budget` holds all the threads.
	fn block_within(&self, budget: MemoryBudget, largest: usize) -> usize {
		budget.largest_block(self.threads, largest, |block| {
			thread_memory(self.compression, block)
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
	/// The fixed levels, from 1, the fastest, to 5, the smallest archive: the
	/// settings the adaptive levels choose from, ZSTD in blocks of 64 MiB and LZMA2,
	/// which finds no more past twice its dictionary, in blocks of 128 MiB.
	pub const LEVELS: [FixedCompression; 5] = [
		FixedCompression {
			codec: CodecSetting::Zstd { level: 5 },
			block_size: 64 << 20,
		},
		FixedCompression {
			codec: CodecSetting::Zstd { level: 9 },
			block_size: 64 << 20,
		},
		FixedCompression {
			codec: CodecSetting::Lzma2(Lzma2Level::Fast),
			block_size: 128 << 20,
		},
		FixedCompression {
			codec: CodecSetting::Lzma2(Lzma2Level::Normal),
			block_size: 128 << 20,
		},
		FixedCompression {
			codec: CodecSetting::Lzma2(Lzma2Level::Maximum),
			block_size: 128 << 20,
		},
	];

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
			}) => write!(formatter, "adaptive, {preference}"),
			Compression::Auto(AutoCompression {
				preference,
				min_speed: Some(speed),
			}) => write!(
				formatter,
				"adaptive, {preference}, at least {}/s",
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
	/// Total size of the stored files.
	pub source_bytes: u64,
	/// Size of the archive.
	pub archive_bytes: u64,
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
		let password = options.password.as_ref();
		let key = password.map(|_| Key::random()).transpose()?;
		thread::scope(|scope| {
			// Locking the key takes long on purpose, so the blocks do not wait for it.
			let locking = key
				.as_ref()
				.zip(password)
				.map(|(key, password)| scope.spawn(|| LockedKey::lock(key, password)));
			let mut writer = ArchiveWriter::create(archive, key.clone())?;
			writer.append(&writer.header(0))?;
			if locking.is_some() {
				writer.append(&[0; LOCKED_KEY_LEN])?;
			}
			let blocks = BlockSizes::equal(self.block_size(options)?);
			let written = self.write_current_blocks(&mut writer, options, blocks, progress)?;
			write_index(&mut writer, &written.index)?;
			if let Some(locking) = locking {
				let locked = locking
					.join()
					.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
				writer.overwrite(HEADER_LEN as u64, &locked?.encode())?;
			}
			writer.seal()?;
			// Packing succeeds only once the archive is on the disk.
			writer.flush_to_disk()?;
			writer.keep()?;
			Ok(written.summary(writer.position))
		})
	}

	/// Appends the scanned files to an existing archive. A file with the path of one
	/// in the archive takes its place; the data of the replaced file stays in the
	/// archive, unused.
	///
	/// The archive keeps its own block sizes, whatever the options say, and what is
	/// added to an encrypted one is encrypted with its key. A file that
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
			key,
			..
		} = Archive::open_with(archive, options.password.as_ref())?;
		if existing.has_unknown_sections {
			return Err(Error::Unsupported(
				"adding files would lose data that this version of Paka does not know".into(),
			));
		}
		self.validate_addition(&existing)?;
		writer.key = key;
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
		let blocks = block_sizes_of(existing);
		let written = self.write_current_blocks(writer, options, blocks, progress)?;
		write_index(writer, &existing.with_added(&written.index)?)?;
		// The header takes the new length only once the data it covers is on the
		// disk, so that an interruption leaves the archive as it was.
		writer.flush_to_disk()?;
		writer.seal()?;
		// Adding succeeds only once the new length is on the disk.
		writer.flush_to_disk()?;
		Ok(written.summary(writer.position))
	}

	/// The size of the blocks of a new archive.
	fn block_size(&self, options: &PackOptions) -> Result<u32, Error> {
		let preference = match options.compression {
			Compression::Fixed(fixed) => return Ok(fixed.block_size),
			Compression::Auto(auto) => auto.preference,
		};
		let total: u64 = self.files().iter().map(SourceFile::size).sum();
		let blocks = preference.blocks_per_thread() * options.threads as u64;
		let sizes = smallest_block(total, options.threads)..=preference.largest_block() as u64;
		let wanted = block_size_near(total / blocks, sizes);
		Ok(options.block_within(MemoryBudget::available()?, wanted as usize) as u32)
	}

	/// Writes the blocks of the scanned files like [`Scan::write_blocks`], and then
	/// again those of the files that changed meanwhile, so that the archive holds
	/// such a file as it was when it was last read instead of not at all.
	fn write_current_blocks(
		&self,
		writer: &mut ArchiveWriter,
		options: &PackOptions,
		blocks: BlockSizes,
		progress: &Progress,
	) -> Result<Written, Error> {
		// Only the first time: the few files packed again go on with the packing.
		progress.enter(Stage::Arranging);
		let mut written = self.write_blocks(writer, options, blocks, progress)?;
		let mut changed = self.rescanned(&written.changed);
		for _ in 0..CHANGED_FILE_RETRIES {
			if changed.files().is_empty() {
				break;
			}
			let bytes = changed.files().iter().map(SourceFile::size).sum();
			progress.files_packed_again(changed.files().len() as u64, bytes);
			let again = changed.write_blocks(writer, options, blocks, progress)?;
			changed = changed.rescanned(&again.changed);
			written = written.with_repacked(again)?;
		}
		written.without_gone(self, progress)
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
		// The blocks are planned, and packed, as comparing finds which files are
		// copies of others, in the order of storage.
		let candidates = duplicates::candidates(self);
		let order = self.storage_order(blocks.small, options.threads, progress);
		progress.enter(Stage::Packing);
		let mut plan = Plan::new(self, blocks, order, candidates.files())?;
		let ranks = plan.ranks();
		let candidates = candidates.ordered_by(|file| ranks[file as usize]);
		let most_blocks = plan.most_blocks();
		let largest_block = plan.largest_block();
		let total = self.files().iter().map(SourceFile::size).sum();
		let threads = options.threads.min(most_blocks);
		let per_thread = thread_memory(options.compression, largest_block);
		let memory = MemoryBudget::available()?.plan(threads, per_thread);
		let workers = memory.workers;
		let policy = match options.compression {
			Compression::Fixed(fixed) => Policy::Fixed(fixed.codec),
			Compression::Auto(auto) => {
				let tuner = Tuner::new(auto.preference, workers, total, auto.min_speed);
				Policy::Auto(Box::new(Mutex::new(tuner)))
			}
		};
		policy.expect_copies(candidates.most_copies(self));
		if policy.learns_disk() && workers > 1 {
			let samples = disk_gauge::samples(&plan.sizes(), workers);
			let measured =
				samples.and_then(|samples| disk_gauge::measure(self, &samples, progress));
			if let Some((disk, samples)) = measured {
				policy.learn_disk(disk, progress);
				if let Some(pace) = pace::measure(&samples, &LADDER[0], progress) {
					policy.learn_pace(pace);
				}
			}
		}
		let packer = Packer {
			scan: self,
			key: writer.key.clone(),
			policy,
			largest_block,
			codec_memory: CodecMemory::new(memory.codec_memory),
			repeats: RepeatFinder::default(),
			progress,
			planned: Mutex::new(Planned {
				blocks: plan.advance().into(),
				is_over: false,
			}),
			more_planned: Condvar::new(),
			started: Instant::now(),
			has_failed: AtomicBool::new(false),
			output: Mutex::new(Output::new(writer)),
			skipped: Mutex::default(),
		};
		let mut index = packer.pack(plan, &candidates, options.threads, workers)?;
		let packed = packer.finish(index.block_count() as usize);
		index.block_position = packed.block_position;
		index.block_packed = packed.block_packed;
		index.block_codec = packed.block_codec;
		index.block_seal = packed.block_seal;
		index.repeats = packed.repeats;
		let settings = progress.settings();
		progress.enter(Stage::Indexing);
		leave_out(&mut index, packed.skipped.keys().copied());
		let changed = packed.skipped.iter();
		let changed = changed.filter(|&(_, reason)| *reason == SkipReason::Changed);
		let changed = changed.map(|(&file, _)| file).collect();
		let failures = skipped_failures(&index, packed.skipped);
		Ok(Written {
			index,
			failures,
			changed,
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
	/// The files among them, by number, that were no longer what the scan found.
	changed: Vec<u32>,
	/// The settings the blocks were compressed with.
	settings: Vec<SettingUse>,
}

impl Written {
	/// These files without those that could not be read because they are no longer
	/// there: a file removed while it was packed is not a file left out.
	fn without_gone(self, scan: &Scan, progress: &Progress) -> Result<Written, Error> {
		let is_gone = |failure: &Failure| scan.is_gone(&failure.path);
		let (gone, failures): (Vec<Failure>, Vec<Failure>) =
			self.failures.into_iter().partition(is_gone);
		progress.files_gone(gone.len() as u64);
		if gone.is_empty() {
			return Ok(Written { failures, ..self });
		}
		let gone: HashSet<ArchivePath> = gone.iter().map(path_of).collect();
		Ok(Written {
			index: self.index.without_files(|path| gone.contains(&path))?,
			failures,
			..self
		})
	}

	/// These files with those of `repacked`, written after them, in the place of
	/// the ones with the same paths.
	fn with_repacked(self, repacked: Written) -> Result<Written, Error> {
		let index = self.index.with_added(&repacked.index)?;
		let repacked_paths: HashSet<ArchivePath> = repacked.index.paths().collect();
		let is_repacked = |failure: &Failure| repacked_paths.contains(&path_of(failure));
		let kept = self
			.failures
			.into_iter()
			.filter(|failure| !is_repacked(failure));
		let mut failures: Vec<Failure> = kept.chain(repacked.failures).collect();
		failures.sort_by(|a, b| a.path.cmp(&b.path));
		Ok(Written {
			index,
			failures,
			changed: repacked.changed,
			settings: repacked.settings,
		})
	}

	fn summary(self, archive_bytes: u64) -> PackSummary {
		PackSummary {
			source_bytes: self.index.stored_bytes(),
			archive_bytes,
			failures: self.failures,
			settings: self.settings,
		}
	}
}

/// The path of the file that failed.
fn path_of(failure: &Failure) -> ArchivePath<'_> {
	failure.path.as_str().into()
}

/// The block sizes an archive was packed with.
fn block_sizes_of(index: &Index) -> BlockSizes {
	BlockSizes {
		small: index.shared_limit,
		large: index.chunk_len,
	}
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
		path: index.path(file).to_string(),
		reason,
	};
	skipped.into_iter().map(failure).collect()
}

fn write_index(writer: &mut ArchiveWriter, index: &Index) -> Result<(), Error> {
	let raw = index.encode();
	let mut packed = index_compressor()
		.and_then(|mut compressor| compressor.compress(&raw))
		.map_err(|error| Error::io(IoAction::CompressIndex, error))?;
	if let Some(key) = &writer.key {
		let seal = key.encrypt(Purpose::Index, &mut packed)?;
		packed.splice(..0, seal.encode());
	}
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

/// The memory a worker is counted to take for blocks of up to `largest_block`
/// bytes.
fn thread_memory(compression: Compression, largest_block: usize) -> ThreadMemory {
	let most_taken = codec_memory(compression, largest_block);
	ThreadMemory {
		kept: block_buffers(largest_block) + most_memory(compression, |codec| codec.kept_memory()),
		codec: match compression {
			Compression::Fixed(_) => most_taken,
			// Zstandard packs a part of the blocks, and takes nothing for a block.
			Compression::Auto(_) => most_taken / 2,
		},
	}
}

/// The memory the codec of a worker takes at most while it compresses a block of
/// up to `largest_block` bytes.
fn codec_memory(compression: Compression, largest_block: usize) -> u64 {
	most_memory(compression, |codec| codec.block_memory(largest_block))
}

/// The most `memory` any setting takes that the compression may pick.
fn most_memory(compression: Compression, memory: impl Fn(CodecSetting) -> u64) -> u64 {
	match compression {
		Compression::Fixed(fixed) => memory(fixed.codec),
		Compression::Auto(auto) => {
			let rungs = auto.preference.rungs().iter();
			let needs = rungs.map(|rung| memory(rung.setting));
			needs.max().expect("every preference has rungs")
		}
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
	/// What encrypts the archive; none for one that is not encrypted.
	key: Option<Key>,
}

impl ArchiveWriter {
	fn create(path: &Path, key: Option<Key>) -> Result<Self, Error> {
		let file = win32::create_pending(path)
			.map_err(|error| Error::io(IoAction::Create(path.to_owned()), error))?;
		Ok(ArchiveWriter {
			file,
			path: path.to_owned(),
			position: 0,
			key,
		})
	}

	/// Opens an archive for writing, which other programs may read meanwhile but
	/// not write; whoever reads it sets its key.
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
			key: None,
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
	fn seal(&self) -> Result<(), Error> {
		self.overwrite(0, &self.header(self.position))
	}

	/// Writes over what lies at `position`. Nothing may be appended after.
	fn overwrite(&self, position: u64, bytes: &[u8]) -> Result<(), Error> {
		let mut file = &self.file;
		file.seek(SeekFrom::Start(position))
			.and_then(|_| file.write_all(bytes))
			.map_err(|error| self.cannot_write(error))
	}

	/// The header of the archive once it is `archive_len` bytes long.
	fn header(&self, archive_len: u64) -> [u8; HEADER_LEN] {
		let header = Header {
			is_encrypted: self.key.is_some(),
			archive_len,
		};
		header.encode()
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
	block_seal: Vec<Seal>,
	/// For every block, its parts that other blocks store.
	block_repeats: Vec<Vec<Repeat>>,
}

/// What the packing threads produced besides the block data.
struct Packed {
	block_position: Vec<u64>,
	block_packed: Vec<u32>,
	block_codec: Vec<Codec>,
	/// The seals of the blocks of an encrypted archive; none of any other.
	block_seal: Vec<Seal>,
	repeats: Repeats,
	/// Unreadable files and why, by file number.
	skipped: BTreeMap<u32, SkipReason>,
}

/// What a block stores itself: its length before compression, and the bytes it
/// was compressed to, with their seal if they are encrypted.
struct Stored<'a> {
	raw_len: usize,
	packed: &'a [u8],
	seal: Option<Seal>,
}

/// The blocks planned for good that no packing thread has taken yet.
struct Planned {
	blocks: VecDeque<PlannedBlock>,
	/// Set once planning has handed out every block.
	is_over: bool,
}

/// State shared by the packing threads.
struct Packer<'a> {
	scan: &'a Scan,
	/// What encrypts the blocks; none for an archive that is not encrypted.
	key: Option<Key>,
	/// Sets the codec of each block.
	policy: Policy,
	largest_block: usize,
	/// What the codecs of the threads take for one block at a time.
	codec_memory: CodecMemory,
	/// The pieces of the blocks stored so far.
	repeats: RepeatFinder,
	progress: &'a Progress,
	planned: Mutex<Planned>,
	/// Signalled when planning hands out blocks, or ends.
	more_planned: Condvar,
	started: Instant,
	has_failed: AtomicBool,
	output: Mutex<Output<'a>>,
	/// Unreadable files and why, by file number.
	skipped: Mutex<BTreeMap<u32, SkipReason>>,
}

impl<'a> Output<'a> {
	fn new(writer: &'a mut ArchiveWriter) -> Self {
		Output {
			writer,
			block_position: Vec::new(),
			block_packed: Vec::new(),
			block_codec: Vec::new(),
			block_seal: Vec::new(),
			block_repeats: Vec::new(),
		}
	}

	/// Notes where a block lands, how it was packed and which of its parts other
	/// blocks store; the blocks come in any order.
	fn record(&mut self, block: usize, stored: &Stored, codec: Codec, repeats: Vec<Repeat>) {
		self.cover(block + 1);
		self.block_position[block] = self.writer.position;
		self.block_packed[block] = stored.packed.len() as u32;
		self.block_codec[block] = codec;
		self.block_seal[block] = stored.seal.unwrap_or_default();
		self.block_repeats[block] = repeats;
	}

	/// Makes room for `blocks` blocks.
	fn cover(&mut self, blocks: usize) {
		if self.block_position.len() < blocks {
			self.block_position.resize(blocks, 0);
			self.block_packed.resize(blocks, 0);
			self.block_codec.resize(blocks, Codec::Zstd);
			self.block_seal.resize(blocks, Seal::default());
			self.block_repeats.resize_with(blocks, Vec::new);
		}
	}
}

impl<'a> Packer<'a> {
	/// Packs the blocks of the `plan` on `workers` threads while `threads` compare
	/// the `candidates`; the index once every file is planned.
	fn pack(
		&self,
		plan: Plan,
		candidates: &Candidates,
		threads: usize,
		workers: usize,
	) -> Result<Index, Error> {
		let (verdicts, settled) = mpsc::channel();
		thread::scope(|scope| {
			scope.spawn(move || self.compare(candidates, threads, verdicts));
			let packing = scope.spawn(|| self.run(workers));
			let index = self.plan(plan, settled);
			let packed = packing
				.join()
				.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
			packed?;
			index.ok_or(Error::Cancelled)
		})
	}

	fn run(&self, workers: usize) -> Result<(), Error> {
		let results = workers::run(workers, "a packing thread panicked", |_| self.work());
		let mut errors = results.into_iter().filter_map(Result::err);
		// The threads that the failure of another stopped midway end as cancelled.
		match errors.find(|error| !matches!(error, Error::Cancelled)) {
			Some(failure) => Err(failure),
			None if self.progress.is_cancelled() => Err(Error::Cancelled),
			None => Ok(()),
		}
	}

	fn work(&self) -> Result<(), Error> {
		let pack_blocks = || {
			let mut packer = BlockPacker::new(self)?;
			loop {
				let claimed = Instant::now();
				let Some(block) = self.claim_block() else {
					return Ok(());
				};
				packer.pack(&block, claimed.elapsed())?;
			}
		};
		pack_blocks().inspect_err(|_| {
			self.has_failed.store(true, Relaxed);
			self.more_planned.notify_all();
		})
	}

	/// Compares the files that may have a duplicate.
	fn compare(&self, candidates: &Candidates, threads: usize, verdicts: Sender<Vec<Verdict>>) {
		let comparing = Comparing {
			scan: self.scan,
			threads,
			is_stopped: &|| self.is_stopped(),
		};
		comparing.compare(candidates, &verdicts);
	}

	/// Plans the blocks as comparing settles which files are copies of others and
	/// hands them to the packing threads; tells the index once comparing ends,
	/// none when it ended before every file was placed.
	fn plan(&self, mut plan: Plan, settled: Receiver<Vec<Verdict>>) -> Option<Index> {
		for verdicts in settled {
			let compared = plan.take_in(&verdicts);
			if compared.copies > 0 {
				self.progress
					.duplicates_found(compared.copies, compared.copy_bytes);
			}
			self.policy
				.settle_copies(compared.most_copy_bytes, compared.copy_bytes);
			self.hand_out(plan.advance());
		}
		self.planned.lock().expect(POISONED).is_over = true;
		self.more_planned.notify_all();
		plan.into_index()
	}

	fn hand_out(&self, blocks: Vec<PlannedBlock>) {
		if blocks.is_empty() {
			return;
		}
		self.planned.lock().expect(POISONED).blocks.extend(blocks);
		self.more_planned.notify_all();
	}

	/// Takes the next planned block, waiting for planning to hand out more; `None`
	/// when the work is over or has been stopped.
	fn claim_block(&self) -> Option<PlannedBlock> {
		let mut planned = self.planned.lock().expect(POISONED);
		loop {
			if self.is_stopped() {
				return None;
			}
			if let Some(block) = planned.blocks.pop_front() {
				return Some(block);
			}
			if planned.is_over {
				return None;
			}
			planned = self.more_planned.wait(planned).expect(POISONED);
		}
	}

	fn is_stopped(&self) -> bool {
		self.has_failed.load(Relaxed) || self.progress.is_cancelled()
	}

	/// Fills `target` with the data of a piece of a block. A file that cannot be
	/// read is skipped, and the data is taken from the next file with the same
	/// contents; if none can be read, zeros are left, so the block keeps its planned
	/// layout.
	fn read_source(&self, piece: &Piece, target: &mut [u8]) {
		if target.is_empty() {
			return;
		}
		let same_contents = iter::once(&piece.file).chain(&piece.copies);
		let is_read = same_contents.copied().any(|source| {
			let read = self.read_unchanged(source, piece.position, target);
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

	/// Appends a packed block to the archive; tells how long the archive took to
	/// take it, past the waiting for the other threads to append theirs.
	fn append(
		&self,
		block: u32,
		setting: CodecSetting,
		stored: Stored<'_>,
		repeats: Vec<Repeat>,
	) -> Result<Duration, Error> {
		let mut output = self.output.lock().expect(POISONED);
		output.record(block as usize, &stored, setting.codec(), repeats);
		self.progress.count_blocks(SettingUse {
			setting,
			blocks: 1,
			bytes: stored.raw_len as u64,
			packed_bytes: stored.packed.len() as u64,
		});
		let started = Instant::now();
		output.writer.append(stored.packed)?;
		Ok(started.elapsed())
	}

	/// What the threads produced for the `blocks` blocks of the plan.
	fn finish(self, blocks: usize) -> Packed {
		let mut output = self.output.into_inner().expect(POISONED);
		output.cover(blocks);
		Packed {
			block_position: output.block_position,
			block_packed: output.block_packed,
			block_codec: output.block_codec,
			block_seal: match self.key {
				Some(_) => output.block_seal,
				None => Vec::new(),
			},
			repeats: Repeats::new(output.block_repeats.into_iter().flatten().collect()),
			skipped: self.skipped.into_inner().expect(POISONED),
		}
	}
}

/// One packing thread: its encoder and buffers live for the whole run.
struct BlockPacker<'p, 'a> {
	packer: &'p Packer<'a>,
	probe: Probe,
	encoder: Encoder<'p>,
	raw: Vec<u8>,
	packed: Vec<u8>,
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
			encoder: Encoder::new(largest_block, || packer.is_stopped())?,
			raw: vec![0; largest_block],
			packed: vec![0; packed_bound(largest_block)],
		})
	}

	/// Packs a block that planning handed out after `planning_wait`.
	fn pack(&mut self, block: &PlannedBlock, planning_wait: Duration) -> Result<(), Error> {
		let read_time = self.read_timed(block);
		self.compress(block, read_time, planning_wait)
	}

	/// Reads a block into the raw buffer; tells how long that took.
	fn read_timed(&mut self, block: &PlannedBlock) -> Duration {
		let read_started = Instant::now();
		self.read(block);
		read_started.elapsed()
	}

	/// Compresses a block read into the raw buffer, in `read_time`, and appends it
	/// to the archive.
	fn compress(
		&mut self,
		block: &PlannedBlock,
		read_time: Duration,
		planning_wait: Duration,
	) -> Result<(), Error> {
		let packer = self.packer;
		let compress_started = Instant::now();
		let repeats = packer
			.repeats
			.take_out(block.number, &mut self.raw[..block.raw_len as usize]);
		let repeated: u32 = repeats.iter().map(|repeat| repeat.len).sum();
		packer.policy.leave_out(u64::from(repeated));
		// What the block stores itself is all the codec sees of it.
		let stored_len = (block.raw_len - repeated) as usize;
		let raw = &self.raw[..stored_len];
		let read_end = compress_started - packer.started;
		let mut choice = packer.policy.choose(raw, &mut self.probe)?;
		let own = {
			// The memory is taken before the codec is timed: waiting for it tells
			// nothing of the codec.
			let _memory = packer
				.codec_memory
				.lease(choice.setting.block_memory(stored_len));
			measure(&mut self.encoder, choice.setting, raw, &mut self.packed)?
		};
		packer
			.policy
			.add_unnoticed_trial(&mut choice, stored_len as u64, own);
		let (mut setting, mut kept) = (choice.setting, own);
		let trial = match choice.trial {
			Some(other) => {
				// A trial compresses the block once more, into a buffer it keeps
				// only if its result is the smaller one.
				let buffer = self.packed.len();
				let memory = other.block_memory(stored_len) + buffer as u64;
				let _memory = packer.codec_memory.lease(memory);
				let mut tried = vec![0; buffer];
				let trial = measure(&mut self.encoder, other, raw, &mut tried)?;
				if trial.packed_bytes < own.packed_bytes {
					self.packed = tried;
					(setting, kept) = (other, trial);
				}
				Some(trial)
			}
			None => None,
		};
		let packed = &mut self.packed[..kept.packed_bytes as usize];
		let seal = match &packer.key {
			Some(key) => Some(key.encrypt(Purpose::Block, packed)?),
			None => None,
		};
		let write_started = Instant::now();
		let stored = Stored {
			raw_len: stored_len,
			packed,
			seal,
		};
		let own_write_time = packer.append(block.number, setting, stored, repeats)?;
		let report = BlockReport {
			files: block.files_ending,
			bytes: u64::from(block.raw_len),
			coded_bytes: stored_len as u64,
			packed_bytes: kept.packed_bytes,
			read_time,
			codec_time: write_started - compress_started,
			write_time: write_started.elapsed(),
			own_write_time,
			read_end,
			planning_wait,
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
	fn read(&mut self, block: &PlannedBlock) {
		self.packer.progress.file_started(block.pieces[0].file);
		for piece in &block.pieces {
			let start = piece.offset as usize;
			let target = &mut self.raw[start..start + piece.len as usize];
			self.packer.read_source(piece, target);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const BLOCK: usize = 16 << 20;

	#[test]
	fn automatic_compression_keeps_the_memory_of_the_rung_that_keeps_the_most() {
		let automatic = thread_memory(PackOptions::default().compression, BLOCK).kept;

		let alone = Preference::NORMAL.rungs().iter().map(|rung| {
			let fixed = Compression::Fixed(FixedCompression {
				codec: rung.setting,
				block_size: BLOCK as u32,
			});
			thread_memory(fixed, BLOCK).kept
		});
		assert_eq!(Some(automatic), alone.max());
	}
}

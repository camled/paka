use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::iter;
use std::ops::RangeInclusive;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use zstd::bulk::Compressor;
use zstd::zstd_safe::{CParameter, compress_bound};

use crate::archive::Archive;
use crate::duplicates::Duplicates;
use crate::error::{Error, Failure};
use crate::format::{Footer, Index, MAX_BLOCK_LEN, NO_BLOCK, encode_header};
use crate::lanes::{Lanes, even_starts};
use crate::layout::Layout;
use crate::positional::read_exact_at;
use crate::progress::{BlockReport, Progress, Stage};
use crate::scan::Scan;
use crate::{default_threads, duplicates, layout, report, win32, workers};

/// Compression levels accepted by [`PackOptions`]: from fastest to strongest.
pub const LEVELS: RangeInclusive<i32> = -7..=22;
/// Compression level used unless another is requested.
pub const DEFAULT_LEVEL: i32 = 5;
/// Block sizes accepted by [`PackOptions::block_size`], in bytes.
pub const BLOCK_SIZES: RangeInclusive<u32> = (4 << 10)..=MAX_BLOCK_LEN;

/// The index is small, so its level is fixed instead of following the data level.
const INDEX_LEVEL: i32 = 3;
/// The shortest window, as a power of two, that Zstandard accepts.
const MIN_WINDOW_LOG: u32 = 10;
const POISONED: &str = "a packing thread panicked while holding a lock";

/// Block size used unless another is requested, in bytes.
const DEFAULT_BLOCK_SIZE: u32 = 4 << 20;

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
	/// Zstandard compression level, within [`LEVELS`].
	pub level: i32,
	/// Number of worker threads, at least one.
	pub threads: usize,
	/// Size of the blocks of the archive in bytes, within [`BLOCK_SIZES`]: files
	/// shorter than it share blocks of up to this size, longer ones are cut into
	/// blocks of it. Larger blocks compress better; smaller ones make a single file
	/// cheaper to extract and spread the work over more threads.
	pub block_size: u32,
	/// Whether to find repeats across the whole block, not only within the window of
	/// the level: slower, but large blocks then compress far better.
	pub long_distance: bool,
}

impl Default for PackOptions {
	fn default() -> Self {
		PackOptions {
			level: DEFAULT_LEVEL,
			threads: default_threads(),
			block_size: DEFAULT_BLOCK_SIZE,
			long_distance: false,
		}
	}
}

impl PackOptions {
	fn validate(&self) -> Result<(), Error> {
		if !LEVELS.contains(&self.level) {
			return Err(Error::Invalid(format!(
				"The compression level must be between {} and {}",
				LEVELS.start(),
				LEVELS.end()
			)));
		}
		if self.threads == 0 {
			return Err(Error::Invalid("At least one thread is needed".into()));
		}
		if !BLOCK_SIZES.contains(&self.block_size) {
			return Err(Error::Invalid(format!(
				"A block size must be between {} and {}",
				report::bytes(u64::from(*BLOCK_SIZES.start())),
				report::bytes(u64::from(*BLOCK_SIZES.end()))
			)));
		}
		Ok(())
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
		let blocks = BlockSizes::equal(options.block_size);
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
		if let Err(cause) = &added
			&& let Err(error) = writer.truncate(original_len)
		{
			let context = format!("{cause}; then cannot restore {}", archive.display());
			return Err(Error::io(context, error));
		}
		added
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
		progress.enter(Stage::Packing);
		progress.block_done(&duplicates_report(&layout.index, originals));
		let blocks = layout.index.block_count() as usize;
		let workers = options.threads.min(blocks);
		let lane_starts: Vec<usize> = even_starts(workers, blocks).collect();
		let packer = Packer {
			scan: self,
			layout: &layout,
			duplicates: &duplicates,
			level: options.level,
			long_distance: options.long_distance,
			progress,
			lanes: Lanes::new(&lane_starts, blocks),
			has_failed: AtomicBool::new(false),
			output: Mutex::new(Output::new(writer, layout.index.block_count())),
			skipped: Mutex::default(),
		};
		packer.run(workers)?;
		let packed = packer.finish();
		let mut index = layout.index;
		index.block_position = packed.block_position;
		index.block_packed = packed.block_packed;
		progress.enter(Stage::Indexing);
		leave_out(&mut index, packed.skipped.keys().copied());
		let failures = skipped_failures(&index, packed.skipped);
		Ok(Written { index, failures })
	}
}

/// The scanned files once their blocks are written.
struct Written {
	/// The files and the blocks written for them, as if they were all of an archive.
	index: Index,
	/// Files that could not be read and were left out.
	failures: Vec<Failure>,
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

/// The files that are done without being read again: those stored with another file.
fn duplicates_report(index: &Index, originals: &[u32]) -> BlockReport {
	let mut report = BlockReport::default();
	for (file, &original) in originals.iter().enumerate() {
		if original != file as u32 {
			report.files += 1;
			report.bytes += index.lengths[file];
		}
	}
	report
}

/// Marks the skipped files as having no data in the archive.
fn leave_out(index: &mut Index, skipped: impl Iterator<Item = u32>) {
	for file in skipped {
		index.file_block[file as usize] = NO_BLOCK;
	}
}

/// The skipped files, given by number with the reason, as failures.
fn skipped_failures(index: &Index, skipped: BTreeMap<u32, String>) -> Vec<Failure> {
	let failure = |(file, reason)| Failure {
		path: index.paths.get(file as usize).to_owned(),
		reason,
	};
	skipped.into_iter().map(failure).collect()
}

fn write_index(writer: &mut ArchiveWriter, index: &Index) -> Result<(), Error> {
	let raw = index.encode();
	let packed = compressor(INDEX_LEVEL)?
		.compress(&raw)
		.map_err(|error| Error::io("Cannot compress the index", error))?;
	let too_large = |_| Error::Invalid("The index of the archive exceeds 4 GiB".into());
	let footer = Footer {
		index_position: writer.position,
		index_packed_len: u32::try_from(packed.len()).map_err(too_large)?,
		index_raw_len: u32::try_from(raw.len()).map_err(too_large)?,
	};
	writer.append(&packed)?;
	writer.append(&footer.encode())
}

/// A compressor whose frames carry a checksum, verified on decompression.
fn compressor(level: i32) -> Result<Compressor<'static>, Error> {
	let mut compressor = Compressor::new(level).map_err(cannot_start_compressor)?;
	compressor
		.set_parameter(CParameter::ChecksumFlag(true))
		.map_err(cannot_start_compressor)?;
	Ok(compressor)
}

/// A [`compressor`] whose window spans the whole of the longest block, and which
/// finds repeats that lie far apart in it.
fn long_distance_compressor(
	level: i32,
	longest_block: usize,
) -> Result<Compressor<'static>, Error> {
	let window_log = longest_block
		.next_power_of_two()
		.trailing_zeros()
		.max(MIN_WINDOW_LOG);
	let mut compressor = compressor(level)?;
	compressor
		.set_parameter(CParameter::WindowLog(window_log))
		.map_err(cannot_start_compressor)?;
	compressor
		.set_parameter(CParameter::EnableLongDistanceMatching(true))
		.map_err(cannot_start_compressor)?;
	Ok(compressor)
}

fn cannot_start_compressor(error: io::Error) -> Error {
	Error::io("Cannot start the compressor", error)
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
			.map_err(|error| Error::io(format!("Cannot create {}", path.display()), error))?;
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
			.map_err(|error| Error::io(format!("Cannot open {}", path.display()), error))?;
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
			.map_err(|error| self.describe("write", error))?;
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
			.map_err(|error| self.describe("write", error))?;
		self.position += bytes.len() as u64;
		Ok(())
	}

	/// Waits until what was written is on the disk.
	fn flush_to_disk(&self) -> Result<(), Error> {
		self.file
			.sync_data()
			.map_err(|error| self.describe("write", error))
	}

	/// Writes the header with the length of everything written: from now on the
	/// archive holds it. Nothing may be appended after.
	fn seal(&mut self) -> Result<(), Error> {
		let header = encode_header(self.position);
		self.file
			.seek(SeekFrom::Start(0))
			.and_then(|_| self.file.write_all(&header))
			.map_err(|error| self.describe("write", error))
	}

	fn keep(&self) -> Result<(), Error> {
		win32::keep(&self.file).map_err(|error| self.describe("keep", error))
	}

	fn describe(&self, action: &str, error: io::Error) -> Error {
		Error::io(format!("Cannot {action} {}", self.path.display()), error)
	}
}

/// The archive being written and where each block landed in it.
struct Output<'a> {
	writer: &'a mut ArchiveWriter,
	block_position: Vec<u64>,
	block_packed: Vec<u32>,
}

/// What the packing threads produced besides the block data.
struct Packed {
	block_position: Vec<u64>,
	block_packed: Vec<u32>,
	/// Unreadable files and why, by file number.
	skipped: BTreeMap<u32, String>,
}

/// State shared by the packing threads.
struct Packer<'a> {
	scan: &'a Scan,
	layout: &'a Layout,
	duplicates: &'a Duplicates,
	level: i32,
	long_distance: bool,
	progress: &'a Progress,
	lanes: Lanes,
	has_failed: AtomicBool,
	output: Mutex<Output<'a>>,
	/// Unreadable files and why, by file number.
	skipped: Mutex<BTreeMap<u32, String>>,
}

impl<'a> Output<'a> {
	fn new(writer: &'a mut ArchiveWriter, blocks: u32) -> Self {
		Output {
			writer,
			block_position: vec![0; blocks as usize],
			block_packed: vec![0; blocks as usize],
		}
	}
}

impl Packer<'_> {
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
			let mut packer = BlockPacker::new(self)?;
			while let Some(block) = self.claim_block(worker) {
				packer.pack(block)?;
			}
			Ok(())
		};
		pack_blocks().inspect_err(|_| self.has_failed.store(true, Relaxed))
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
		if skipped.insert(file, error.to_string()).is_none() {
			self.progress.file_skipped();
		}
	}

	fn append(&self, block: u32, packed: &[u8]) -> Result<(), Error> {
		let mut output = self.output.lock().expect(POISONED);
		output.block_position[block as usize] = output.writer.position;
		output.block_packed[block as usize] = packed.len() as u32;
		output.writer.append(packed)
	}

	fn finish(self) -> Packed {
		let output = self.output.into_inner().expect(POISONED);
		Packed {
			block_position: output.block_position,
			block_packed: output.block_packed,
			skipped: self.skipped.into_inner().expect(POISONED),
		}
	}
}

/// One packing thread: its compressor and buffers live for the whole run.
struct BlockPacker<'p, 'a> {
	packer: &'p Packer<'a>,
	compressor: Compressor<'static>,
	raw: Vec<u8>,
	packed: Vec<u8>,
}

impl<'p, 'a> BlockPacker<'p, 'a> {
	fn new(packer: &'p Packer<'a>) -> Result<Self, Error> {
		let block_lengths = packer.layout.index.block_raw.iter();
		let largest_block = block_lengths.copied().max().unwrap_or(0) as usize;
		Ok(BlockPacker {
			packer,
			compressor: match packer.long_distance {
				true => long_distance_compressor(packer.level, largest_block)?,
				false => compressor(packer.level)?,
			},
			raw: vec![0; largest_block],
			packed: vec![0; compress_bound(largest_block)],
		})
	}

	fn pack(&mut self, block: u32) -> Result<(), Error> {
		let packer = self.packer;
		let raw_len = packer.layout.index.block_raw[block as usize] as usize;
		let read_started = Instant::now();
		self.read(block);
		let compress_started = Instant::now();
		let packed_len = self
			.compressor
			.compress_to_buffer(&self.raw[..raw_len], &mut self.packed[..])
			.map_err(|error| Error::io("Compression failed", error))?;
		let write_started = Instant::now();
		packer.append(block, &self.packed[..packed_len])?;
		packer.progress.block_done(&BlockReport {
			files: packer.layout.files_ending_in(block),
			bytes: raw_len as u64,
			packed_bytes: packed_len as u64,
			read_time: compress_started - read_started,
			codec_time: write_started - compress_started,
			write_time: write_started.elapsed(),
		});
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

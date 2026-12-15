use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::Range;
use std::os::windows::fs::{MetadataExt, symlink_dir, symlink_file};
use std::path::{Path, PathBuf};
use std::process;
use std::str::FromStr;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::archive::{Archive, Selection};
use crate::archive_path::ArchivePath;
use crate::block::{BlockLoader, SharedStores, loading_memory};
use crate::error::{Error, Failure, IoAction, SkipReason};
use crate::format::{Index, LinkKind, NO_BLOCK};
use crate::lanes::{Lanes, even_starts};
use crate::progress::{BlockReport, Progress, Stage};
use crate::{win32, workers};

const POISONED: &str = "an extracting thread panicked while holding a lock";
/// How often a thread waiting to write its chunk checks whether the work was stopped.
const TURN_POLL: Duration = Duration::from_millis(100);

/// Where and how to extract.
#[derive(Clone, Debug)]
pub struct ExtractOptions {
	/// Directory below which the files are written; created if missing.
	pub destination: PathBuf,
	/// Number of worker threads, at least one.
	pub threads: usize,
	/// What becomes of the files already where extracted files go.
	pub existing: ExistingFiles,
}

/// What extracting does where a file of the archive goes and a file already is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExistingFiles {
	/// Leaves the file there as it is and reports the file of the archive as skipped.
	#[default]
	Skip,
	/// Puts the file of the archive in its place, once that is written whole.
	Replace,
}

impl FromStr for ExistingFiles {
	type Err = Error;

	/// Reads `skip` or `replace`.
	fn from_str(text: &str) -> Result<Self, Error> {
		match text {
			"skip" => Ok(ExistingFiles::Skip),
			"replace" => Ok(ExistingFiles::Replace),
			_ => Err(Error::argument(format!(
				"Unknown choice for existing files: {text}; expected skip or replace"
			))),
		}
	}
}

impl fmt::Display for ExistingFiles {
	/// As [`ExistingFiles::from_str`] reads it.
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str(match self {
			ExistingFiles::Skip => "skip",
			ExistingFiles::Replace => "replace",
		})
	}
}

pub(crate) fn extract(
	archive: &Archive,
	selection: &Selection,
	options: &ExtractOptions,
	progress: &Progress,
) -> Result<Vec<Failure>, Error> {
	if options.threads == 0 {
		return Err(Error::argument("At least one thread is needed"));
	}
	let cannot_create = |error| Error::io(IoAction::Create(options.destination.clone()), error);
	let destination = win32::literal_path(&options.destination).map_err(cannot_create)?;
	fs::create_dir_all(&destination).map_err(cannot_create)?;
	let plan = Plan::new(&archive.index, &selection.files);
	let workers = options.threads.min(plan.jobs.len());
	let index = &archive.index;
	let blocks = plan.jobs.iter().map(|job| plan.block(index, job));
	let shared = SharedStores::new(index, blocks, shared_memory(index, &plan) * workers as u64);
	progress.set_threads(options.threads);
	progress.set_totals(plan.files.len() as u64, plan.bytes);
	progress.enter(Stage::Extracting);
	let extractor = Extractor {
		archive,
		destination: &destination,
		existing: options.existing,
		progress,
		lanes: Lanes::new(&plan.lane_starts(workers), plan.jobs.len()),
		plan,
		shared,
		has_failed: AtomicBool::new(false),
		failures: Mutex::default(),
	};
	extractor.report_unstored_files();
	let new_directories = extractor.missing(&selection.directories);
	extractor.run(workers)?;
	// A link comes after the files, so that nothing is written through it. The
	// directories come last: a cancelled extraction leaves none, and they get their
	// times once nothing more is created in them.
	extractor.create_links(&selection.links);
	extractor.restore_directories(&new_directories);
	Ok(extractor.failures.into_inner().expect(POISONED))
}

/// The memory extracting a selection takes, told before it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtractMemory {
	/// What one thread takes at most: the largest block it may meet, compressed and
	/// decompressed, and its decoder, and its share of what the blocks keep for one
	/// another.
	per_thread: u64,
	/// No more threads run than there are jobs.
	jobs: usize,
}

impl ExtractMemory {
	/// Bytes extracting on `threads` takes at most, roughly.
	pub fn bytes(&self, threads: usize) -> u64 {
		self.per_thread * threads.min(self.jobs) as u64
	}
}

/// The memory extracting the files of selection takes.
pub(crate) fn memory(index: &Index, selection: &Selection) -> ExtractMemory {
	let plan = Plan::new(index, &selection.files);
	let job_memory = |job: &Job| loading_memory(index, plan.block(index, job));
	ExtractMemory {
		per_thread: plan.jobs.iter().map(job_memory).max().unwrap_or(0)
			+ shared_memory(index, &plan),
		jobs: plan.jobs.len(),
	}
}

/// The memory one thread may add to what the loads of blocks keep for one another:
/// the largest block it loads, if any block takes parts of its data from others.
fn shared_memory(index: &Index, plan: &Plan) -> u64 {
	let blocks = || plan.jobs.iter().map(|job| plan.block(index, job));
	if blocks().all(|block| index.repeats.of(block).is_empty()) {
		return 0;
	}
	let block_raw = |block: u32| u64::from(index.block_raw[block as usize]);
	blocks().map(block_raw).max().unwrap_or(0)
}

/// A unit of work for one thread.
enum Job {
	/// Decompress a shared block and write the selected files it holds, given as a
	/// range of [`Plan::files`].
	Shared { block: u32, files: Range<usize> },
	/// Decompress one block of the files that a sink writes.
	Chunk { sink: usize, chunk: u32 },
}

/// The files written from one run of blocks, given as a range of [`Plan::files`]:
/// a file that has blocks of its own, and the selected files with the same contents.
/// The blocks are decompressed in parallel and written in order, because writing
/// past the end of the valid data would make NTFS zero-fill the gap.
struct Sink {
	files: Range<usize>,
	state: Mutex<SinkState>,
	turn: Condvar,
}

#[derive(Default)]
struct SinkState {
	next_chunk: u32,
	/// The open file of every file of the sink; `None` once it could not be written.
	outputs: Vec<Option<Output>>,
}

/// A file being written, which the system deletes unless it is committed.
struct Output {
	file: File,
	/// Whether it was created under a temporary name and takes the place of the
	/// existing file when committed.
	replaces_existing: bool,
}

/// The jobs that extract a selection.
struct Plan {
	/// The selected files that have data, ordered by the block the data begins in.
	/// The files of one block are in path order, so that those of one directory
	/// follow one another.
	files: Vec<u32>,
	jobs: Vec<Job>,
	sinks: Vec<Sink>,
	bytes: u64,
	/// Selected files that have no data in the archive.
	unstored: Vec<u32>,
}

impl Plan {
	fn new(index: &Index, selected: &[u32]) -> Self {
		let is_stored = |file: &u32| index.file_block[*file as usize] != NO_BLOCK;
		let (mut files, unstored): (Vec<u32>, Vec<u32>) =
			selected.iter().copied().partition(is_stored);
		files.sort_unstable_by_key(|&file| (data_place(index, file), file));
		let mut plan = Plan {
			bytes: files.iter().map(|&file| index.lengths[file as usize]).sum(),
			jobs: Vec::new(),
			sinks: Vec::new(),
			unstored,
			files: Vec::new(),
		};
		let mut start = 0;
		for group in files.chunk_by(|&a, &b| data_place(index, a) == data_place(index, b)) {
			plan.add(index, group[0], start..start + group.len());
			start += group.len();
		}
		plan.files = files;
		plan
	}

	/// Adds the jobs for files that are written from the same blocks; `file` is one
	/// of them.
	fn add(&mut self, index: &Index, file: u32, files: Range<usize>) {
		if !index.is_chunked(file) {
			let block = index.file_block[file as usize];
			return self.jobs.push(Job::Shared { block, files });
		}
		let sink = self.sinks.len();
		self.sinks.push(Sink {
			files,
			state: Mutex::default(),
			turn: Condvar::new(),
		});
		let chunks = 0..index.chunk_count(file);
		self.jobs
			.extend(chunks.map(|chunk| Job::Chunk { sink, chunk }));
	}

	/// The block a job decompresses.
	fn block(&self, index: &Index, job: &Job) -> u32 {
		match *job {
			Job::Shared { block, .. } => block,
			Job::Chunk { sink, chunk } => {
				let first_file = self.files[self.sinks[sink].files.start];
				index.file_block[first_file as usize] + chunk
			}
		}
	}

	/// Where the lanes of the given number of workers begin: evenly spread, but never
	/// inside a sink, because its chunks are written in the order in which one lane
	/// hands them out.
	fn lane_starts(&self, workers: usize) -> Vec<usize> {
		let starts = even_starts(workers, self.jobs.len()).map(|even| {
			let rest_of_sink = self.jobs[even..]
				.iter()
				.take_while(|job| matches!(job, Job::Chunk { chunk: 1.., .. }));
			even + rest_of_sink.count()
		});
		starts.collect()
	}
}

/// What the files written from the same blocks have in common: the first block of
/// their data and whether the blocks are their own.
fn data_place(index: &Index, file: u32) -> (u32, bool) {
	(index.file_block[file as usize], index.is_chunked(file))
}

/// State shared by the extracting threads.
struct Extractor<'a> {
	archive: &'a Archive,
	destination: &'a Path,
	existing: ExistingFiles,
	progress: &'a Progress,
	plan: Plan,
	/// What the loads of the blocks need of one another.
	shared: SharedStores,
	lanes: Lanes,
	has_failed: AtomicBool,
	failures: Mutex<Vec<Failure>>,
}

impl Extractor<'_> {
	fn report_unstored_files(&self) {
		for &file in &self.plan.unstored {
			self.fail(self.path(file), SkipReason::Unstored);
		}
	}

	/// The directories among these that are not at the destination. One that is
	/// there keeps its times and attributes: they are not the archive's to change.
	fn missing(&self, directories: &[u32]) -> Vec<u32> {
		let paths = &self.archive.index.directories.paths;
		let is_missing =
			|&&number: &&u32| !self.destination.join(paths.get(number as usize)).exists();
		directories.iter().filter(is_missing).copied().collect()
	}

	/// Creates the directories that are not there yet and gives each its times
	/// and attributes, those below before those above them.
	fn restore_directories(&self, directories: &[u32]) {
		let stored = &self.archive.index.directories;
		for &number in directories.iter().rev() {
			let number = number as usize;
			let path = stored.paths.get(number);
			let directory = self.destination.join(path);
			let restored = fs::create_dir_all(&directory)
				.and_then(|()| stored.stamps.get(number).give_to_directory(&directory));
			if let Err(error) = restored {
				self.fail(path, SkipReason::of(&error));
			}
		}
	}

	fn create_links(&self, links: &[u32]) {
		let stored = &self.archive.index.links;
		for &link in links {
			let path = stored.paths.get(link as usize);
			if let Err(error) = self.create_link(link as usize) {
				self.fail(path, SkipReason::of(&error));
			}
		}
	}

	/// Creates a link of the archive; one that is to be replaced is removed first,
	/// unless it is a directory with something in it.
	fn create_link(&self, link: usize) -> io::Result<()> {
		let stored = &self.archive.index.links;
		let path = self.destination.join(stored.paths.get(link));
		let target = match stored.is_inside[link] {
			true => win32::plain_path(self.destination).join(stored.target(link)),
			false => PathBuf::from(stored.target(link)),
		};
		let create = || match stored.kinds[link] {
			LinkKind::File => symlink_file(&target, &path),
			LinkKind::Directory => symlink_dir(&target, &path),
			LinkKind::Junction => win32::create_junction(&path, &target),
		};
		let parent = path.parent().expect("a link path has a parent");
		match open_in(parent, create) {
			Err(error)
				if error.kind() == io::ErrorKind::AlreadyExists
					&& self.existing == ExistingFiles::Replace =>
			{
				remove_entry(&path)?;
				create()
			}
			created => created,
		}
	}

	fn run(&self, workers: usize) -> Result<(), Error> {
		let results = workers::run(workers, "an extracting thread panicked", |worker| {
			self.work(worker)
		});
		results.into_iter().collect::<Result<(), Error>>()?;
		if self.progress.is_cancelled() {
			return Err(Error::Cancelled);
		}
		Ok(())
	}

	fn work(&self, worker: usize) -> Result<(), Error> {
		let extract_blocks = || {
			let mut extractor = BlockExtractor::new(self)?;
			while let Some(job) = self.claim_job(worker) {
				extractor.run(job)?;
			}
			Ok(())
		};
		extract_blocks().inspect_err(|_| self.has_failed.store(true, Relaxed))
	}

	/// Takes the next job for a worker; `None` when the work is over or has been
	/// stopped.
	fn claim_job(&self, worker: usize) -> Option<&Job> {
		if self.is_stopped() {
			return None;
		}
		self.lanes.claim(worker).map(|job| &self.plan.jobs[job])
	}

	fn is_stopped(&self) -> bool {
		self.has_failed.load(Relaxed) || self.progress.is_cancelled()
	}

	fn fail(&self, path: impl ToString, reason: SkipReason) {
		self.progress.file_skipped();
		self.failures.lock().expect(POISONED).push(Failure {
			path: path.to_string(),
			reason,
		});
	}

	fn path(&self, file: u32) -> ArchivePath<'_> {
		self.archive.index.path(file)
	}

	fn target_path(&self, file: u32) -> PathBuf {
		let path = self.path(file);
		self.destination.join(path.directory()).join(path.name())
	}

	fn write_file(&self, directory: &mut LastDirectory, file: u32, data: &[u8]) -> io::Result<()> {
		let path = self.path(file);
		let directory = directory.at(self.destination, path.directory())?;
		let len = data.len() as u64;
		let mut output = self.create(file, path.name(), |name| {
			win32::create_pending_in(directory, name, len)
		})?;
		output.file.write_all(data)?;
		self.commit(&output, file)
	}

	/// Creates the file that `file` of the archive is written to with `create`,
	/// given the name: its own, or a temporary one if a file that is to be replaced
	/// has its name.
	fn create(
		&self,
		file: u32,
		name: &str,
		create: impl Fn(&str) -> io::Result<File>,
	) -> io::Result<Output> {
		match create(name) {
			Err(error)
				if error.kind() == io::ErrorKind::AlreadyExists
					&& self.existing == ExistingFiles::Replace =>
			{
				Ok(Output {
					file: create(&temporary_name(file))?,
					replaces_existing: true,
				})
			}
			created => created.map(|file| Output {
				file,
				replaces_existing: false,
			}),
		}
	}

	/// Gives a written file its times and attributes and makes it permanent under
	/// its name; a file that cannot be given them is not kept.
	fn commit(&self, output: &Output, file: u32) -> io::Result<()> {
		let stamp = self.archive.index.stamps.get(file as usize);
		stamp.give_to(&output.file)?;
		match output.replaces_existing {
			true => win32::keep_in_place_of(&output.file, &self.target_path(file)),
			false => win32::keep(&output.file),
		}
	}

	/// Blocks until it is the chunk's turn to be written; `None` if the work was
	/// stopped before that.
	fn wait_for_turn<'s>(&self, sink: &'s Sink, chunk: u32) -> Option<MutexGuard<'s, SinkState>> {
		let mut state = sink.state.lock().expect(POISONED);
		while state.next_chunk != chunk {
			if self.is_stopped() {
				return None;
			}
			state = sink.turn.wait_timeout(state, TURN_POLL).expect(POISONED).0;
		}
		Some(state)
	}

	/// Creates the file of every file of a sink.
	fn create_outputs(&self, files: &[u32]) -> Vec<Option<Output>> {
		let create = |&file: &u32| {
			let created = self.create_chunked(file);
			created
				.inspect_err(|error| self.fail(self.path(file), SkipReason::of(error)))
				.ok()
		};
		files.iter().map(create).collect()
	}

	fn create_chunked(&self, file: u32) -> io::Result<Output> {
		let path = self.target_path(file);
		let parent = path.parent().expect("a file path has a parent");
		let name = self.path(file).name();
		let created = open_in(parent, || {
			self.create(file, name, |name| win32::create_pending(&parent.join(name)))
		})?;
		created
			.file
			.set_len(self.archive.index.lengths[file as usize])?;
		Ok(created)
	}

	/// Does something to the open file of every file of a sink; a file for which it
	/// fails is reported and no longer written.
	fn for_each_output(
		&self,
		outputs: &mut [Option<Output>],
		files: &[u32],
		action: impl Fn(&Output, u32) -> io::Result<()>,
	) {
		for (output, &file) in outputs.iter_mut().zip(files) {
			let result = output.as_ref().map_or(Ok(()), |open| action(open, file));
			if let Err(error) = result {
				*output = None;
				self.fail(self.path(file), SkipReason::of(&error));
			}
		}
	}

	/// Makes the written files of a sink permanent and returns how many there are.
	fn commit_outputs(&self, outputs: &mut Vec<Option<Output>>, files: &[u32]) -> u64 {
		self.for_each_output(outputs, files, |output, file| self.commit(output, file));
		outputs.drain(..).flatten().count() as u64
	}
}

/// A name in the directory of `file` of the archive, which no other file being
/// extracted takes, for writing it before it replaces the file there.
fn temporary_name(file: u32) -> String {
	format!("~paka-{}-{file}.tmp", process::id())
}

/// Removes a file, a link or an empty directory.
fn remove_entry(path: &Path) -> io::Result<()> {
	let attributes = fs::symlink_metadata(path)?.file_attributes();
	match attributes & win32::FILE_ATTRIBUTE_DIRECTORY {
		0 => fs::remove_file(path),
		_ => fs::remove_dir(path),
	}
}

/// Opens something that needs a directory to exist, creating the directory if it
/// turns out to be missing. Trying first costs nothing extra in the common case.
fn open_in<T>(directory: &Path, open: impl Fn() -> io::Result<T>) -> io::Result<T> {
	match open() {
		Err(error) if error.kind() == io::ErrorKind::NotFound => {
			fs::create_dir_all(directory)?;
			open()
		}
		result => result,
	}
}

/// The directory a thread last wrote a file into, kept open so that the next file
/// is created by its name alone. Creating a file by its full path makes the file
/// system walk through every directory above it, where it waits for the threads
/// that are creating files there.
#[derive(Default)]
struct LastDirectory(Option<OpenDirectory>);

struct OpenDirectory {
	/// Path of the directory in the archive; empty for the destination itself.
	path: String,
	handle: File,
}

impl LastDirectory {
	/// The open directory with the given archive path below the destination; it is
	/// created if missing.
	fn at(&mut self, destination: &Path, path: &str) -> io::Result<&File> {
		if self.0.as_ref().is_none_or(|open| open.path != path) {
			let target = destination.join(path);
			self.0 = Some(OpenDirectory {
				path: path.to_owned(),
				handle: open_in(&target, || win32::open_directory(&target))?,
			});
		}
		Ok(&self.0.as_ref().expect("opened above").handle)
	}
}

/// One extracting thread: its decompressor and buffers live for the whole run.
struct BlockExtractor<'a> {
	extractor: &'a Extractor<'a>,
	loader: BlockLoader,
	directory: LastDirectory,
}

impl<'a> BlockExtractor<'a> {
	fn new(extractor: &'a Extractor<'a>) -> Result<Self, Error> {
		Ok(BlockExtractor {
			extractor,
			loader: BlockLoader::new()?,
			directory: LastDirectory::default(),
		})
	}

	fn run(&mut self, job: &Job) -> Result<(), Error> {
		match *job {
			Job::Shared { block, ref files } => {
				self.extract_shared(block, &self.extractor.plan.files[files.clone()])
			}
			Job::Chunk { sink, chunk } => self.extract_chunk(sink, chunk),
		}
	}

	/// Reads a block from the archive and decompresses it into the loader. The
	/// returned report covers the reading and the decompression.
	fn load(&mut self, block: u32) -> Result<BlockReport, Error> {
		let archive = self.extractor.archive;
		let times = self.loader.load(archive, &self.extractor.shared, block)?;
		Ok(BlockReport {
			packed_bytes: u64::from(archive.index.block_packed[block as usize]),
			read_time: times.read,
			codec_time: times.decompression,
			..BlockReport::default()
		})
	}

	fn extract_shared(&mut self, block: u32, files: &[u32]) -> Result<(), Error> {
		let mut report = self.load(block)?;
		let extractor = self.extractor;
		let index = &extractor.archive.index;
		let write_started = Instant::now();
		let mut extracted_bytes = 0;
		for &file in files {
			extractor.progress.file_started(file);
			let start = index.file_offset[file as usize] as usize;
			let size = index.lengths[file as usize];
			let data = &self.loader.raw()[start..start + size as usize];
			match extractor.write_file(&mut self.directory, file, data) {
				Ok(()) => {
					report.files += 1;
					extracted_bytes += size;
				}
				Err(error) => extractor.fail(extractor.path(file), SkipReason::of(&error)),
			}
			report.bytes += size;
		}
		// The files share the block with others, so only their part of it counts
		// as what they were packed to; files with the same contents share the part.
		let block_len = u64::from(index.block_raw[block as usize]);
		let part = report.bytes.min(block_len);
		report.packed_bytes = (report.packed_bytes * part)
			.checked_div(block_len)
			.unwrap_or_default();
		report.write_time = write_started.elapsed();
		extractor.progress.add_extracted_bytes(extracted_bytes);
		extractor.progress.block_done(&report);
		Ok(())
	}

	fn extract_chunk(&mut self, sink: usize, chunk: u32) -> Result<(), Error> {
		let extractor = self.extractor;
		let index = &extractor.archive.index;
		let block = extractor.plan.block(index, &Job::Chunk { sink, chunk });
		let sink = &extractor.plan.sinks[sink];
		let files = &extractor.plan.files[sink.files.clone()];
		let mut report = self.load(block)?;
		let data = self.loader.raw();
		extractor.progress.file_started(files[0]);
		let write_started = Instant::now();
		let Some(mut state) = extractor.wait_for_turn(sink, chunk) else {
			return Ok(());
		};
		if chunk == 0 {
			state.outputs = extractor.create_outputs(files);
		}
		extractor.for_each_output(&mut state.outputs, files, |output, _| {
			(&output.file).write_all(data)
		});
		state.next_chunk += 1;
		if state.next_chunk == index.chunk_count(files[0]) {
			report.files = extractor.commit_outputs(&mut state.outputs, files);
			// The files of a sink have the same contents, so the same length.
			let file_len = index.lengths[files[0] as usize];
			extractor
				.progress
				.add_extracted_bytes(report.files * file_len);
		}
		drop(state);
		sink.turn.notify_all();
		report.bytes = (data.len() * files.len()) as u64;
		report.write_time = write_started.elapsed();
		extractor.progress.block_done(&report);
		Ok(())
	}
}

use std::collections::HashSet;
use std::fs::{self, DirEntry, File, Metadata};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use crate::error::{Error, Failure, FileChanged, InvalidInput, IoAction, SkipReason};
use crate::format::{Index, NO_BLOCK, is_safe_component};
use crate::path_key::{Entry, PathKey, first_clash};
use crate::progress::{Progress, Stage};
use crate::win32::{self, FILE_ATTRIBUTE_REPARSE_POINT};
use crate::workers;

const POISONED: &str = "a scanning thread panicked while holding a lock";

/// A file found by [`scan`].
pub struct SourceFile {
	root: u32,
	path: String,
	size: u64,
	pub(crate) modified: u64,
	pub(crate) attributes: u32,
}

impl SourceFile {
	/// Path of the file inside the archive.
	pub fn path(&self) -> &str {
		&self.path
	}

	/// Size of the file in bytes.
	pub fn size(&self) -> u64 {
		self.size
	}

	/// The file opened as `source`, unless it is no longer this file as the scan
	/// found it.
	fn unchanged(&self, source: File) -> io::Result<File> {
		let metadata = source.metadata()?;
		if metadata.len() != self.size || metadata.last_write_time() != self.modified {
			return Err(io::Error::other(FileChanged));
		}
		Ok(source)
	}
}

/// The files and directories to pack, sorted by archive path.
pub struct Scan {
	roots: Vec<PathBuf>,
	found: Found,
}

/// What scanning found; each thread gathers its own part.
#[derive(Default)]
struct Found {
	files: Vec<SourceFile>,
	empty_directories: Vec<String>,
	failures: Vec<Failure>,
}

impl Scan {
	/// The files found, sorted by archive path.
	pub fn files(&self) -> &[SourceFile] {
		&self.found.files
	}

	/// Entries that could not be read or cannot be stored, and why.
	pub fn failures(&self) -> &[Failure] {
		&self.found.failures
	}

	pub(crate) fn empty_directories(&self) -> &[String] {
		&self.found.empty_directories
	}

	/// Opens a scanned file for reading, unless it is no longer the file that the
	/// scan found. A file that has grown would be stored without its end, and one
	/// that was rewritten would be stored as a mix of two versions, both unnoticed.
	pub(crate) fn open_unchanged(&self, file: &SourceFile) -> io::Result<File> {
		file.unchanged(File::open(self.path_of(file))?)
	}

	/// Opens a scanned file like [`Scan::open_unchanged`], to be read past the
	/// system's cache.
	pub(crate) fn open_unbuffered_unchanged(&self, file: &SourceFile) -> io::Result<File> {
		file.unchanged(win32::open_unbuffered(&self.path_of(file))?)
	}

	fn path_of(&self, file: &SourceFile) -> PathBuf {
		self.roots[file.root as usize].join(&file.path)
	}

	/// Checks that the files found can be added to an archive with this index: a
	/// file takes the place of an archived file with the same path, but no other
	/// path may clash.
	pub(crate) fn validate_addition(&self, archive: &Index) -> Result<(), Error> {
		let added: HashSet<PathKey> = self
			.files()
			.iter()
			.map(|file| PathKey::of(&file.path))
			.collect();
		let kept = archive
			.paths
			.iter()
			.map(Entry::file)
			.filter(|entry| !added.contains(&entry.key));
		let directories = archive.empty_directories.iter().map(Entry::directory);
		match first_clash(self.entries().chain(kept).chain(directories)) {
			Some(path) => Err(Error::Invalid(InvalidInput::TakesPlaceInArchive(
				path.to_owned(),
			))),
			None => Ok(()),
		}
	}

	fn validate(&self) -> Result<(), Error> {
		// Even one source can clash: a folder may tell names apart by case.
		if let Some(path) = first_clash(self.entries()) {
			return Err(Error::Invalid(InvalidInput::SamePath(path.to_owned())));
		}
		if self.files().len() >= NO_BLOCK as usize {
			return Err(Error::Invalid(InvalidInput::TooManyFiles));
		}
		Ok(())
	}

	/// The files and empty folders found, as they would be extracted.
	fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
		let files = self.files().iter().map(|file| Entry::file(&file.path));
		let directories = self.empty_directories().iter();
		files.chain(directories.map(|directory| Entry::directory(directory)))
	}
}

impl Found {
	fn merge(parts: Vec<Found>) -> Self {
		let mut merged = Found::default();
		merged
			.files
			.reserve_exact(parts.iter().map(|part| part.files.len()).sum());
		for mut part in parts {
			merged.files.append(&mut part.files);
			merged.empty_directories.append(&mut part.empty_directories);
			merged.failures.append(&mut part.failures);
		}
		merged
	}

	/// Threads find things in an order that changes from run to run.
	fn sort(&mut self) {
		self.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
		self.empty_directories.sort_unstable();
		self.failures.sort_by(|a, b| a.path.cmp(&b.path));
	}
}

/// Enumerates the given files and directories, the latter with everything below them,
/// on the given number of threads.
///
/// Each source appears in the archive under its own name. Entries that cannot be read
/// are reported in [`Scan::failures`]; a source that does not exist is an error.
pub fn scan(sources: &[PathBuf], threads: usize, progress: &Progress) -> Result<Scan, Error> {
	if threads == 0 {
		return Err(Error::argument("At least one thread is needed"));
	}
	progress.enter(Stage::Scanning);
	progress.set_threads(threads);
	let mut roots = Vec::with_capacity(sources.len());
	let mut walker = Walker::new(progress);
	for source in sources {
		let source = Source::locate(source)?;
		let place = Place {
			root: roots.len() as u32,
			archive_path: source.name,
		};
		walker.visit(place, &source.metadata, || source.path);
		roots.push(source.root);
	}
	let queue = Queue::new(walker.subdirectories);
	let mut parts = workers::run(threads, "a scanning thread panicked", |_| {
		Walker::new(progress).walk(&queue)
	});
	if progress.is_cancelled() {
		return Err(Error::Cancelled);
	}
	parts.push(walker.found);
	let mut found = Found::merge(parts);
	found.sort();
	let scan = Scan { roots, found };
	scan.validate()?;
	Ok(scan)
}

/// A source named by the user, as it is in the file system.
struct Source {
	path: PathBuf,
	metadata: Metadata,
	/// Name of the source in the archive; empty for a drive root.
	name: String,
	/// The directory that the archive paths of the source are relative to.
	root: PathBuf,
}

impl Source {
	fn locate(source: &Path) -> Result<Self, Error> {
		let describe = |error| Error::io(IoAction::Read(source.to_owned()), error);
		let path = win32::literal_path(source).map_err(describe)?;
		let metadata = fs::metadata(&path).map_err(describe)?;
		let name = match path.file_name() {
			Some(name) => name
				.to_str()
				.ok_or_else(|| Error::Invalid(InvalidInput::NotUnicode(source.to_owned())))?,
			None => "",
		};
		// An archive with such a path could not be opened again.
		if !name.is_empty() && !is_safe_component(name) {
			return Err(Error::Invalid(InvalidInput::UnstorableName(
				source.to_owned(),
			)));
		}
		// A source without a name is a drive root: its contents go to the archive root.
		let root = match path.parent() {
			Some(parent) if !name.is_empty() => parent.to_path_buf(),
			_ => path.clone(),
		};
		Ok(Source {
			name: name.to_owned(),
			root,
			metadata,
			path,
		})
	}
}

/// Where something in the file system goes in the archive.
struct Place {
	root: u32,
	archive_path: String,
}

/// A directory that has not been read yet.
struct PendingDirectory {
	place: Place,
	path: PathBuf,
}

/// The directories that the scanning threads have yet to read.
struct Queue {
	state: Mutex<QueueState>,
	changed: Condvar,
}

struct QueueState {
	waiting: Vec<PendingDirectory>,
	/// Directories being read now; each may still add to the waiting ones.
	in_progress: usize,
}

impl Queue {
	fn new(waiting: Vec<PendingDirectory>) -> Self {
		Queue {
			state: Mutex::new(QueueState {
				waiting,
				in_progress: 0,
			}),
			changed: Condvar::new(),
		}
	}

	/// Takes a directory to read, waiting for one if others are still being read;
	/// `None` when all have been read.
	fn take(&self) -> Option<PendingDirectory> {
		let mut state = self.state.lock().expect(POISONED);
		loop {
			if let Some(directory) = state.waiting.pop() {
				state.in_progress += 1;
				return Some(directory);
			}
			if state.in_progress == 0 {
				return None;
			}
			state = self.changed.wait(state).expect(POISONED);
		}
	}

	/// Marks a taken directory as read and moves the directories found in it to the
	/// waiting ones.
	fn finish(&self, subdirectories: &mut Vec<PendingDirectory>) {
		let mut state = self.state.lock().expect(POISONED);
		state.waiting.append(subdirectories);
		state.in_progress -= 1;
		drop(state);
		self.changed.notify_all();
	}
}

/// One scanning thread.
struct Walker<'a> {
	progress: &'a Progress,
	found: Found,
	/// Directories found and not yet handed over to the queue.
	subdirectories: Vec<PendingDirectory>,
}

impl<'a> Walker<'a> {
	fn new(progress: &'a Progress) -> Self {
		Walker {
			progress,
			found: Found::default(),
			subdirectories: Vec::new(),
		}
	}

	/// Reads directories from the queue until none is left.
	fn walk(mut self, queue: &Queue) -> Found {
		while let Some(directory) = queue.take() {
			// After a cancellation the queue is only emptied.
			if !self.progress.is_cancelled() {
				self.read(directory);
			}
			queue.finish(&mut self.subdirectories);
		}
		self.found
	}

	fn read(&mut self, directory: PendingDirectory) {
		let entries = match fs::read_dir(&directory.path) {
			Ok(entries) => entries,
			Err(error) => return self.fail(directory.place.archive_path, SkipReason::of(&error)),
		};
		let mut is_empty = true;
		for entry in entries {
			if self.progress.is_cancelled() {
				return;
			}
			is_empty = false;
			self.visit_entry(&directory.place, entry);
		}
		if is_empty && !directory.place.archive_path.is_empty() {
			self.found
				.empty_directories
				.push(directory.place.archive_path);
		}
	}

	fn visit_entry(&mut self, parent: &Place, entry: io::Result<DirEntry>) {
		// Reading the metadata of a directory entry costs no system call on Windows.
		let (metadata, entry) = match entry.and_then(|entry| Ok((entry.metadata()?, entry))) {
			Ok(found) => found,
			Err(error) => return self.fail(parent.archive_path.clone(), SkipReason::of(&error)),
		};
		let name = entry.file_name();
		match name.to_str().filter(|name| is_safe_component(name)) {
			Some(name) => {
				let place = Place {
					root: parent.root,
					archive_path: child_path(&parent.archive_path, name),
				};
				self.visit(place, &metadata, || entry.path());
			}
			None => self.fail(
				child_path(&parent.archive_path, &name.to_string_lossy()),
				SkipReason::UnstorableName,
			),
		}
	}

	/// Records a file, or sets a directory aside to be read; `path` is only asked
	/// for the path of a directory.
	fn visit(&mut self, place: Place, metadata: &Metadata, path: impl FnOnce() -> PathBuf) {
		if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
			self.fail(place.archive_path, SkipReason::ReparsePoint);
		} else if metadata.is_dir() {
			self.progress.directory_found();
			self.subdirectories.push(PendingDirectory {
				place,
				path: path(),
			});
		} else {
			self.progress.file_found(metadata.len());
			self.found.files.push(SourceFile {
				root: place.root,
				path: place.archive_path,
				size: metadata.len(),
				modified: metadata.last_write_time(),
				attributes: metadata.file_attributes(),
			});
		}
	}

	fn fail(&mut self, path: String, reason: SkipReason) {
		self.progress.file_skipped();
		self.found.failures.push(Failure { path, reason });
	}
}

/// The archive path of something with the given name in a directory.
fn child_path(directory: &str, name: &str) -> String {
	if directory.is_empty() {
		return name.to_owned();
	}
	let mut path = String::with_capacity(directory.len() + 1 + name.len());
	path.push_str(directory);
	path.push('\\');
	path.push_str(name);
	path
}

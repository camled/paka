use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::ErrorKind;
use std::iter::Chain;
use std::ops::Range;
use std::option;
use std::path::Path;
use std::sync::OnceLock;

use zstd::bulk::Decompressor;

use crate::archive_path::ArchivePath;
use crate::encryption::{Key, LOCKED_KEY_LEN, LockedKey, Password, Purpose, SEAL_LEN, Seal};
use crate::error::{Error, Failure, InvalidInput, IoAction};
use crate::extract::{self, ExtractMemory, ExtractOptions};
use crate::format::{
	FOOTER_LEN, Footer, HEADER_LEN, Header, Index, NO_BLOCK, PathPool, not_an_archive,
};
use crate::positional::read_exact_at;
use crate::progress::Progress;
use crate::search::FoldedPaths;
use crate::statistics::{self, Statistics};

/// An archive opened for listing, searching and extracting.
pub struct Archive {
	pub(crate) file: File,
	pub(crate) index: Index,
	/// Size of the archive in bytes, as its header gives it; the file may be
	/// longer.
	pub(crate) len: u64,
	/// What decrypts the blocks; none for an archive that is not encrypted.
	pub(crate) key: Option<Key>,
	/// Built on the first search.
	folded_paths: OnceLock<FoldedPaths>,
	/// For every file, the first file in path order with the same data; built on
	/// the first question about it.
	originals: OnceLock<Vec<u32>>,
}

/// One file of an archive.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
	/// Path inside the archive.
	pub path: ArchivePath<'a>,
	/// Size in bytes.
	pub size: u64,
	/// Creation time in FILETIME units.
	pub created: u64,
	/// Modification time in FILETIME units.
	pub modified: u64,
	/// Windows file attributes.
	pub attributes: u32,
	/// Whether the archive holds the data; false for a file that could not be read
	/// when packing.
	pub is_stored: bool,
}

/// What a directory of an archive carries besides what lies in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectoryStamp {
	/// Creation time in FILETIME units.
	pub created: u64,
	/// Modification time in FILETIME units.
	pub modified: u64,
	/// Windows file attributes.
	pub attributes: u32,
}

/// One link of an archive.
#[derive(Clone, Copy, Debug)]
pub struct Link<'a> {
	/// Path inside the archive, with `\\` separators.
	pub path: &'a str,
	/// Where it leads: a path inside the archive if what it leads to was packed
	/// with it, and else the path the file system kept.
	pub target: &'a str,
}

/// The part of an archive to extract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
	/// File numbers, ascending and unique.
	pub(crate) files: Vec<u32>,
	/// Directory numbers, ascending and unique.
	pub(crate) directories: Vec<u32>,
	/// Link numbers, ascending and unique.
	pub(crate) links: Vec<u32>,
}

impl Selection {
	/// This selection together with another of the same archive.
	pub fn with(mut self, other: Selection) -> Selection {
		self.files.extend(other.files);
		self.directories.extend(other.directories);
		self.links.extend(other.links);
		Selection {
			files: ascending_unique(self.files),
			directories: ascending_unique(self.directories),
			links: ascending_unique(self.links),
		}
	}
}

impl Archive {
	/// Opens an archive that is not encrypted and loads its index; an encrypted one
	/// gives [`Error::PasswordNeeded`].
	pub fn open(path: &Path) -> Result<Self, Error> {
		Self::open_with(path, None)
	}

	/// Opens an archive and loads its index, with its password if it is encrypted;
	/// another password gives [`Error::WrongPassword`], and any for an archive that is
	/// not encrypted [`InvalidInput::NotEncrypted`].
	pub fn open_with(path: &Path, password: Option<&Password>) -> Result<Self, Error> {
		let file = File::open(path).map_err(|error| cannot_read(path, error))?;
		let loader = IndexLoader { file: &file, path };
		let header = loader.header()?;
		let len = header.archive_len;
		let key = loader.key(header, password)?;
		let index = loader.load(len, key.as_ref())?;
		Ok(Archive {
			file,
			index,
			len,
			key,
			folded_paths: OnceLock::new(),
			originals: OnceLock::new(),
		})
	}

	/// Checks that the archive at `path` takes the password, or none, as
	/// [`Archive::open_with`] does, without loading its index.
	pub fn check_password(path: &Path, password: Option<&Password>) -> Result<(), Error> {
		let file = File::open(path).map_err(|error| cannot_read(path, error))?;
		let loader = IndexLoader { file: &file, path };
		loader.key(loader.header()?, password).map(|_| ())
	}

	/// Whether the file at `path` goes on after the end of its archive: files are
	/// being added to it, or adding them was interrupted. The archive holds what it
	/// held before.
	pub fn has_unfinished_addition(path: &Path) -> Result<bool, Error> {
		let file = File::open(path).map_err(|error| cannot_read(path, error))?;
		let loader = IndexLoader { file: &file, path };
		Ok(loader.header()?.archive_len < loader.file_len()?)
	}

	/// Number of files in the archive. Files are numbered from zero in path order.
	pub fn file_count(&self) -> u32 {
		self.index.file_count()
	}

	/// Describes a file.
	///
	/// # Panics
	///
	/// If `file` is not below [`Archive::file_count`].
	pub fn entry(&self, file: u32) -> Entry<'_> {
		let position = file as usize;
		Entry {
			path: self.index.path(file),
			size: self.index.lengths[position],
			created: self.index.stamps.created[position],
			modified: self.index.stamps.modified[position],
			attributes: self.index.stamps.attributes[position],
			is_stored: self.index.file_block[position] != NO_BLOCK,
		}
	}

	/// The links at a path or below it, in path order; all of them for an empty path.
	pub fn links(&self, path: &str) -> impl Iterator<Item = Link<'_>> {
		let links = &self.index.links;
		numbers_in(&links.paths, &normalized(path)).map(|link| Link {
			path: links.paths.get(link as usize),
			target: links.target(link as usize),
		})
	}

	/// How many bytes of the archive hold the data of a file: what its own blocks
	/// take, or its share of a block it shares with other files, in proportion to
	/// its size.
	///
	/// # Panics
	///
	/// If `file` is not below [`Archive::file_count`].
	pub fn packed_size(&self, file: u32) -> u64 {
		let index = &self.index;
		let block = index.file_block[file as usize];
		// An empty file may share a block that holds no bytes at all.
		if block == NO_BLOCK || index.lengths[file as usize] == 0 {
			return 0;
		}
		if index.is_chunked(file) {
			let blocks = block as usize..(block + index.chunk_count(file)) as usize;
			let packed = index.block_packed[blocks].iter().copied().map(u64::from);
			return packed.sum();
		}
		let share = u128::from(index.block_packed[block as usize])
			* u128::from(index.lengths[file as usize])
			/ u128::from(index.block_raw[block as usize]);
		share as u64
	}

	/// The file before this one in path order whose data this file shares, having
	/// the same contents; `None` for a file whose data is its own.
	///
	/// # Panics
	///
	/// If `file` is not below [`Archive::file_count`].
	pub fn original(&self, file: u32) -> Option<u32> {
		let original = self.originals()[file as usize];
		(original != file).then_some(original)
	}

	/// Figures about the whole archive.
	pub fn statistics(&self) -> Statistics {
		statistics::of(&self.index, self.originals(), self.len)
	}

	fn originals(&self) -> &[u32] {
		self.originals.get_or_init(|| originals(&self.index))
	}

	/// Numbers of the files whose path contains the fragment, ignoring case, ascending.
	pub fn find(&self, fragment: &str) -> impl Iterator<Item = u32> {
		let parents = self.index.files.parents();
		self.folded_paths().find(parents, fragment)
	}

	/// Numbers of the files whose path ends with `ending`, ignoring case, ascending.
	pub fn find_ending(&self, ending: &str) -> impl Iterator<Item = u32> {
		let parents = self.index.files.parents();
		self.folded_paths().find_ending(parents, ending)
	}

	fn folded_paths(&self) -> &FoldedPaths {
		self.folded_paths
			.get_or_init(|| FoldedPaths::new(&self.index))
	}

	/// The files below a directory, at any depth; all of them for an empty path.
	pub fn directory(&self, directory: &str) -> Range<u32> {
		let directory = normalized(directory);
		if directory.is_empty() {
			return 0..self.file_count();
		}
		let prefix = format!("{directory}\\");
		let is_before = |path: ArchivePath| path.compared_to(&prefix).is_lt();
		let start = self.first_file_not(is_before);
		let end = self.first_file_not(|path| is_before(path) || path.starts_with(&prefix));
		start..end
	}

	/// The directories the archive lists at a path or below it, in path order;
	/// all of them for an empty path. A directory that holds files may be listed
	/// or not; an empty one is there only by being listed.
	pub fn listed_directories(&self, path: &str) -> impl Iterator<Item = &str> {
		let paths = &self.index.directories.paths;
		numbers_in(paths, &normalized(path)).map(|directory| paths.get(directory as usize))
	}

	/// When the directory at a path was modified, and its attributes;
	/// `None` where the archive lists no directory.
	pub fn directory_stamp(&self, directory: &str) -> Option<DirectoryStamp> {
		let directories = &self.index.directories;
		let stamp = directories
			.stamps
			.get(number_of(&directories.paths, &normalized(directory))?);
		Some(DirectoryStamp {
			created: stamp.created,
			modified: stamp.modified,
			attributes: stamp.attributes,
		})
	}

	/// Selects everything.
	pub fn select_all(&self) -> Selection {
		Selection {
			files: (0..self.file_count()).collect(),
			directories: (0..self.index.directories.len() as u32).collect(),
			links: (0..self.index.links.len() as u32).collect(),
		}
	}

	/// Selects the files with the given numbers.
	///
	/// # Panics
	///
	/// If a number is not below [`Archive::file_count`].
	pub fn select_files(&self, files: impl IntoIterator<Item = u32>) -> Selection {
		let files = ascending_unique(files.into_iter().collect());
		assert!(
			files.last().is_none_or(|&last| last < self.file_count()),
			"a selected file is not in the archive"
		);
		Selection {
			directories: self.directories_holding(&files).collect(),
			files,
			links: Vec::new(),
		}
	}

	/// Selects the named files and directories; a directory brings everything below it.
	/// Paths are matched exactly, including case.
	pub fn select_paths(&self, paths: &[impl AsRef<str>]) -> Result<Selection, Error> {
		let (mut files, mut directories, mut links) = (Vec::new(), Vec::new(), Vec::new());
		for path in paths {
			let path = normalized(path.as_ref());
			let selected_before = files.len() + directories.len() + links.len();
			files.extend(self.file(&path));
			files.extend(self.directory(&path));
			directories.extend(numbers_in(&self.index.directories.paths, &path));
			links.extend(numbers_in(&self.index.links.paths, &path));
			if files.len() + directories.len() + links.len() == selected_before {
				return Err(Error::Invalid(InvalidInput::NotInArchive(path)));
			}
		}
		let files = ascending_unique(files);
		directories.extend(self.directories_holding(&files));
		Ok(Selection {
			files,
			directories: ascending_unique(directories),
			links: ascending_unique(links),
		})
	}

	/// The numbers of the directories the files lie in, at any depth, ascending:
	/// extracted with a file, they get their times and attributes too.
	fn directories_holding(&self, files: &[u32]) -> impl Iterator<Item = u32> {
		let mut holding = HashSet::new();
		let parents = files.iter().map(|&file| self.index.path(file).directory());
		for parent in parents.filter(|parent| !parent.is_empty()) {
			statistics::insert_with_ancestors(&mut holding, parent);
		}
		let directories = self.index.directories.paths.iter().zip(0..);
		directories
			.filter(move |(path, _)| holding.contains(path))
			.map(|(_, number)| number)
	}

	/// The memory extracting the selection takes.
	pub fn extract_memory(&self, selection: &Selection) -> ExtractMemory {
		extract::memory(&self.index, selection)
	}

	/// Writes the selected files below the destination directory.
	///
	/// The options say what becomes of the files already there. Returns the files
	/// that could not be written, and why; everything else has been extracted.
	pub fn extract(
		&self,
		selection: &Selection,
		options: &ExtractOptions,
		progress: &Progress,
	) -> Result<Vec<Failure>, Error> {
		extract::extract(self, selection, options, progress)
	}

	fn file(&self, path: &str) -> Option<u32> {
		let file = self.first_file_not(|candidate| candidate.compared_to(path).is_lt());
		(file < self.file_count() && self.index.path(file) == path).then_some(file)
	}

	/// The number of the first file whose path does not satisfy a predicate that
	/// holds for a leading part of the files.
	fn first_file_not(&self, is_before: impl Fn(ArchivePath) -> bool) -> u32 {
		first_not(self.file_count() as usize, |file| {
			is_before(self.index.path(file as u32))
		}) as u32
	}
}

/// The number of a path in a pool of sorted paths.
fn number_of(pool: &PathPool, path: &str) -> Option<usize> {
	let number = first_path_not(pool, |candidate| candidate < path);
	(number < pool.len() && pool.get(number) == path).then_some(number)
}

/// The number of the first path of a pool that does not satisfy a predicate that
/// holds for a leading part of its sorted paths.
fn first_path_not(pool: &PathPool, is_before: impl Fn(&str) -> bool) -> usize {
	first_not(pool.len(), |number| is_before(pool.get(number)))
}

/// The first of the numbers below `count` that does not satisfy a predicate that
/// holds for a leading part of them; `count` when all do.
fn first_not(count: usize, is_before: impl Fn(usize) -> bool) -> usize {
	let (mut low, mut high) = (0, count);
	while low < high {
		let middle = low + (high - low) / 2;
		if is_before(middle) {
			low = middle + 1;
		} else {
			high = middle;
		}
	}
	low
}

/// The number of a path, if it is there, then those of the paths below it.
type Numbers = Chain<option::IntoIter<u32>, Range<u32>>;

/// The numbers of the sorted paths of a pool at the path or below it; all of them
/// for an empty path.
fn numbers_in(pool: &PathPool, path: &str) -> Numbers {
	match path.is_empty() {
		true => None.into_iter().chain(0..pool.len() as u32),
		false => numbers_at(pool, path),
	}
}

/// The numbers of the sorted paths of a pool at the path or below it. The two are
/// looked up apart, as other paths lie between them: `a b` between `a` and `a\c`.
fn numbers_at(pool: &PathPool, path: &str) -> Numbers {
	let prefix = format!("{path}\\");
	let is_before = |candidate: &str| candidate < prefix.as_str();
	let start = first_path_not(pool, is_before);
	let end = first_path_not(pool, |candidate| {
		is_before(candidate) || candidate.starts_with(&prefix)
	});
	let at = number_of(pool, path).map(|number| number as u32);
	at.into_iter().chain(start as u32..end as u32)
}

/// For every file, the first file with the same data: the same place in the same
/// block, of the same length. Empty files hold no data to share.
fn originals(index: &Index) -> Vec<u32> {
	let mut first_at = HashMap::new();
	(0..index.file_count())
		.map(|file| {
			let position = file as usize;
			let place = (
				index.file_block[position],
				index.file_offset[position],
				index.lengths[position],
			);
			match place {
				(NO_BLOCK, _, _) | (_, _, 0) => file,
				_ => *first_at.entry(place).or_insert(file),
			}
		})
		.collect()
}

fn ascending_unique(mut numbers: Vec<u32>) -> Vec<u32> {
	numbers.sort_unstable();
	numbers.dedup();
	numbers
}

/// An archive path as stored: `\` separators, none trailing.
fn normalized(path: &str) -> String {
	path.replace('/', "\\").trim_end_matches('\\').to_owned()
}

fn cannot_read(path: &Path, error: std::io::Error) -> Error {
	Error::io(IoAction::Read(path.to_owned()), error)
}

fn footer_position(len: u64) -> Result<u64, Error> {
	len.checked_sub(FOOTER_LEN as u64)
		.filter(|&position| position >= HEADER_LEN as u64)
		.ok_or_else(not_an_archive)
}

/// The compressed index of an encrypted archive, decrypted in place after its seal.
fn decrypted_index<'a>(key: &Key, stored: &'a mut [u8]) -> Result<&'a [u8], Error> {
	let damaged = || Error::Corrupt("the index is damaged".into());
	let (seal, packed) = stored
		.split_first_chunk_mut::<SEAL_LEN>()
		.ok_or_else(damaged)?;
	match key.decrypt(Purpose::Index, Seal::decode(*seal), packed)? {
		true => Ok(packed),
		false => Err(damaged()),
	}
}

struct IndexLoader<'a> {
	file: &'a File,
	path: &'a Path,
}

impl IndexLoader<'_> {
	/// The header, which gives an archive no longer than the file.
	fn header(&self) -> Result<Header, Error> {
		let mut header = [0; HEADER_LEN];
		match read_exact_at(self.file, 0, &mut header) {
			Err(error) if error.kind() == ErrorKind::UnexpectedEof => Err(not_an_archive()),
			read => read.map_err(|error| cannot_read(self.path, error)),
		}?;
		let header = Header::decode(&header)?;
		// The size after the header: adding files writes the header last, so a file
		// read in this order is never shorter than its header says.
		match header.archive_len <= self.file_len()? {
			true => Ok(header),
			false => Err(Error::Corrupt("the archive is incomplete".into())),
		}
	}

	fn file_len(&self) -> Result<u64, Error> {
		let metadata = self.file.metadata();
		metadata
			.map(|metadata| metadata.len())
			.map_err(|error| cannot_read(self.path, error))
	}

	/// The key of an encrypted archive, which lies after the header; `None` for an
	/// archive that is not encrypted.
	fn key(&self, header: Header, password: Option<&Password>) -> Result<Option<Key>, Error> {
		let password = match (header.is_encrypted, password) {
			(true, Some(password)) => password,
			(true, None) => return Err(Error::PasswordNeeded),
			(false, Some(_)) => return Err(Error::Invalid(InvalidInput::NotEncrypted)),
			(false, None) => return Ok(None),
		};
		if header.archive_len < (HEADER_LEN + LOCKED_KEY_LEN) as u64 {
			return Err(not_an_archive());
		}
		let locked = self.read(HEADER_LEN as u64, LOCKED_KEY_LEN)?;
		LockedKey::decode(locked.as_slice().try_into().expect("read fills the buffer"))
			.unlock(password)
			.map(Some)
	}

	fn load(&self, len: u64, key: Option<&Key>) -> Result<Index, Error> {
		let footer_position = footer_position(len)?;
		let footer = self.read(footer_position, FOOTER_LEN)?;
		let footer = Footer::decode(footer.as_slice().try_into().expect("read fills the buffer"))?;
		let index_end = footer
			.index_position
			.checked_add(u64::from(footer.index_packed_len));
		if index_end != Some(footer_position) {
			return Err(Error::Corrupt("the index is misplaced".into()));
		}
		let mut stored = self.read(footer.index_position, footer.index_packed_len as usize)?;
		let packed = match key {
			Some(key) => decrypted_index(key, &mut stored)?,
			None => &stored,
		};
		let mut raw = Vec::new();
		raw.try_reserve_exact(footer.index_raw_len as usize)
			.map_err(|_| cannot_read(self.path, ErrorKind::OutOfMemory.into()))?;
		Decompressor::new()
			.and_then(|mut decompressor| decompressor.decompress_to_buffer(packed, &mut raw))
			.map_err(|error| Error::Corrupt(format!("the index cannot be read: {error}")))?;
		let index = Index::decode(&raw, footer.index_position)?;
		if key.is_some() {
			index.ensure_sealed()?;
		}
		Ok(index)
	}

	fn read(&self, position: u64, len: usize) -> Result<Vec<u8>, Error> {
		let mut bytes = vec![0; len];
		read_exact_at(self.file, position, &mut bytes)
			.map_err(|error| cannot_read(self.path, error))?;
		Ok(bytes)
	}
}

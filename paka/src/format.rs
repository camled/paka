//! On-disk layout of an archive:
//!
//! ```text
//! [header][block][block]...[index][footer]
//! ```
//!
//! An encrypted archive, of [`ENCRYPTED_VERSION`], has its key, locked with the
//! password, after the header. Its blocks and its index are encrypted once they are
//! compressed. The seal of the index lies before it; those of the blocks are a
//! section of the index, so that no block can be changed or put in the place of
//! another.
//!
//! The header ends with the length of the archive, written once everything before
//! it is: bytes after that length are left by adding files that was interrupted,
//! and a reader ignores them.
//!
//! Blocks are independent frames of the [`Codec`] they name, the index is a frame
//! of Zstandard. The file table is sorted by path, so the files below a directory
//! are a contiguous range of it. Where the data of a file lies is up to the
//! packer: every file names its block and its place there. A block may leave
//! parts of its data to other blocks that store the same bytes: the index lists
//! them, and the block stores only the rest.
//!
//! The format grows so that a reader knows what it cannot read:
//! - a new codec takes a new number, and a reader refuses a codec it does not know;
//!   what a codec needs for decoding goes into its frames when it can, as with
//!   Zstandard, which needs nothing more; what it needs from outside them, such as
//!   a shared dictionary, goes into a section of the index, which a reader that
//!   does not know the codec skips, refusing its blocks anyway;
//! - a feature that a reader must not ignore, as encryption is, raises the version
//!   in the header, and a reader refuses a version it does not know; a writer gives
//!   the lowest version that describes the archive, so that a reader that knows less
//!   still reads archives that use nothing new;
//! - data that a reader may ignore, such as a new property of files, goes into a
//!   section after the fixed part of the index, and a reader skips sections it does
//!   not know; it adds no files to such an archive, as the new index would lose
//!   them.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::mem;
use std::ops::Range;

use crate::archive_path::{ArchivePath, SEPARATOR};
use crate::encryption::{SEAL_LEN, Seal};
use crate::error::{Error, InvalidInput};
use crate::path_key::{PathKey, TakenPaths};
use crate::win32::Stamp;

/// Length of the header: [`MAGIC`], the version as a 32-bit number and the length
/// of the archive as a 64-bit number.
pub(crate) const HEADER_LEN: usize = 16;
pub(crate) const FOOTER_LEN: usize = 24;
/// Block number of a file whose data is not in the archive.
pub(crate) const NO_BLOCK: u32 = u32::MAX;

const MAGIC: [u8; 4] = *b"PAKA";
const VERSION: u32 = 1;
/// The version of an archive that is encrypted.
const ENCRYPTED_VERSION: u32 = 2;
/// The tag of the section of the index that holds the seals of the blocks.
const SEALS_SECTION: u32 = 1;
/// Stands for the owner of a block that no file has claimed.
const NO_FILE: u32 = u32::MAX;
const FOOTER_MAGIC: [u8; 8] = *b"\0\0\0\x01AKAP";
/// Stands for the directory of a path that lies in no listed directory.
const UNLISTED: u32 = 0;
/// The longest block an archive may have, before compression.
pub(crate) const MAX_BLOCK_LEN: u32 = 1 << 30;
/// Encoded sizes of the fixed-width parts of the index.
const COUNTS_LEN: usize = 11 * 4;
const FILE_RECORD_LEN: usize = 4 + 4 + 8 + 8 + 8 + 4 + 4 + 4;
const BLOCK_RECORD_LEN: usize = 8 + 4 + 4 + 1;
const DIRECTORY_RECORD_LEN: usize = 4 + 4 + 8 + 8 + 4;
const LINK_RECORD_LEN: usize = 4 + 4 + 1 + 1;
const REPEAT_RECORD_LEN: usize = 5 * 4;
const SECTION_HEADER_LEN: usize = 2 * 4;

/// The start of an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Header {
	pub is_encrypted: bool,
	/// The length of the archive in bytes.
	pub archive_len: u64,
}

impl Header {
	pub fn encode(self) -> [u8; HEADER_LEN] {
		let version = match self.is_encrypted {
			true => ENCRYPTED_VERSION,
			false => VERSION,
		};
		let mut bytes = [0; HEADER_LEN];
		bytes[..4].copy_from_slice(&MAGIC);
		bytes[4..8].copy_from_slice(&version.to_le_bytes());
		bytes[8..].copy_from_slice(&self.archive_len.to_le_bytes());
		bytes
	}

	/// Checks that the header starts a Paka archive that this version can read.
	pub fn decode(bytes: &[u8; HEADER_LEN]) -> Result<Self, Error> {
		let mut reader = Reader { bytes };
		if reader.take(MAGIC.len())? != MAGIC {
			return Err(not_an_archive());
		}
		let is_encrypted = match reader.number(u32::from_le_bytes)? {
			VERSION => false,
			ENCRYPTED_VERSION => true,
			version if version > ENCRYPTED_VERSION => return Err(needs_newer_version()),
			_ => return Err(not_an_archive()),
		};
		Ok(Header {
			is_encrypted,
			archive_len: reader.number(u64::from_le_bytes)?,
		})
	}
}

pub(crate) fn not_an_archive() -> Error {
	Error::Corrupt("this is not a Paka archive".into())
}

fn needs_newer_version() -> Error {
	Error::Unsupported("it needs a newer version of Paka".into())
}

/// How a block is compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Codec {
	/// Zstandard.
	Zstd = 1,
	/// LZMA2 in an .xz frame, which names its dictionary and filters.
	Lzma2 = 2,
}

impl Codec {
	fn decode(id: u8) -> Result<Self, Error> {
		match id {
			1 => Ok(Codec::Zstd),
			2 => Ok(Codec::Lzma2),
			_ => Err(needs_newer_version()),
		}
	}
}

/// Fixed-size trailer locating the index.
pub(crate) struct Footer {
	pub index_position: u64,
	pub index_packed_len: u32,
	pub index_raw_len: u32,
}

impl Footer {
	pub fn encode(&self) -> [u8; FOOTER_LEN] {
		let mut bytes = [0; FOOTER_LEN];
		bytes[..8].copy_from_slice(&self.index_position.to_le_bytes());
		bytes[8..12].copy_from_slice(&self.index_packed_len.to_le_bytes());
		bytes[12..16].copy_from_slice(&self.index_raw_len.to_le_bytes());
		bytes[16..].copy_from_slice(&FOOTER_MAGIC);
		bytes
	}

	pub fn decode(bytes: &[u8; FOOTER_LEN]) -> Result<Self, Error> {
		let (fields, magic) = bytes.split_at(FOOTER_LEN - FOOTER_MAGIC.len());
		ensure(magic == FOOTER_MAGIC, "the archive is incomplete")?;
		let mut reader = Reader { bytes: fields };
		Ok(Footer {
			index_position: reader.number(u64::from_le_bytes)?,
			index_packed_len: reader.number(u32::from_le_bytes)?,
			index_raw_len: reader.number(u32::from_le_bytes)?,
		})
	}
}

/// Paths stored back to back in one string, addressed by their end offsets.
#[derive(Default)]
pub(crate) struct PathPool {
	text: String,
	ends: Vec<u32>,
}

impl PathPool {
	pub fn push(&mut self, path: &str) -> Result<(), Error> {
		self.text.push_str(path);
		let end = u32::try_from(self.text.len())
			.map_err(|_| Error::Invalid(InvalidInput::PathsTooLong))?;
		self.ends.push(end);
		Ok(())
	}

	pub fn len(&self) -> usize {
		self.ends.len()
	}

	pub fn get(&self, index: usize) -> &str {
		&self.text[self.range(index)]
	}

	fn range(&self, index: usize) -> Range<usize> {
		let start = match index {
			0 => 0,
			_ => self.ends[index - 1] as usize,
		};
		start..self.ends[index] as usize
	}

	/// The number of the path among the first `limit` paths, found when those are
	/// sorted.
	fn position_before(&self, limit: usize, path: &str) -> Option<usize> {
		let (mut low, mut high) = (0, limit);
		while low < high {
			let middle = low + (high - low) / 2;
			match self.get(middle).cmp(path) {
				Ordering::Less => low = middle + 1,
				Ordering::Greater => high = middle,
				Ordering::Equal => return Some(middle),
			}
		}
		None
	}

	/// Appends the whole text of the path.
	fn push_whole(&mut self, path: ArchivePath) -> Result<(), Error> {
		if !path.directory().is_empty() {
			self.text.push_str(path.directory());
			self.text.push(SEPARATOR);
		}
		self.push(path.name())
	}

	/// Appends the path of the name in the directory that is the path numbered
	/// `directory` here.
	fn push_below_own(&mut self, directory: usize, name: &str) -> Result<(), Error> {
		self.text.extend_from_within(self.range(directory));
		self.text.push(SEPARATOR);
		self.push(name)
	}

	pub fn iter(&self) -> impl Iterator<Item = &str> {
		(0..self.len()).map(|index| self.get(index))
	}

	fn validate_offsets(&self) -> Result<(), Error> {
		let mut previous = 0;
		for &end in &self.ends {
			ensure(
				end >= previous && self.text.is_char_boundary(end as usize),
				"invalid path offsets",
			)?;
			previous = end;
		}
		ensure(previous as usize == self.text.len(), "invalid path offsets")
	}

	fn is_strictly_sorted(&self) -> bool {
		self.iter().zip(self.iter().skip(1)).all(|(a, b)| a < b)
	}
}

/// Paths as an archive stores them: each as its name and the number, counted from
/// one, of the listed directory it lies in, since whole paths would repeat the
/// paths of the directories. A path that lies in no listed directory is its own
/// name, with [`UNLISTED`] for the directory.
#[derive(Default)]
pub(crate) struct Placed {
	parents: Vec<u32>,
	names: PathPool,
}

impl Placed {
	/// The listed directories, each placed among those before it.
	fn of_listed(listed: &PathPool) -> Self {
		let mut placed = Placed::default();
		let mut placing = Placing::default();
		for (at, path) in listed.iter().map(ArchivePath::from).enumerate() {
			let parent = placing.place(path.directory(), listed, at);
			let fits = placed.push(path, parent);
			fits.expect("names are no longer than the paths they are parts of");
		}
		placed
	}

	/// For every path, the number, counted from one, of the listed directory it
	/// lies in, or zero for none.
	pub fn parents(&self) -> &[u32] {
		&self.parents
	}

	/// For every path, its name, or all of it if it lies in no listed directory.
	pub fn names(&self) -> &PathPool {
		&self.names
	}

	/// Appends a path that lies in the listed directory of the number given, or
	/// in none.
	fn push(&mut self, path: ArchivePath, parent: Option<usize>) -> Result<(), Error> {
		match parent {
			Some(parent) => {
				self.names.push(path.name())?;
				self.parents.push(parent as u32 + 1);
			}
			None => {
				self.names.push_whole(path)?;
				self.parents.push(UNLISTED);
			}
		}
		Ok(())
	}

	/// Appends a path of paths that are placed among the same directories.
	fn push_from(&mut self, source: &Placed, at: usize) -> Result<(), Error> {
		self.names.push(source.names.get(at))?;
		self.parents.push(source.parents[at]);
		Ok(())
	}

	fn decode(parents: Vec<u32>, name_ends: Vec<u32>, text: String) -> Result<Self, Error> {
		let names = PathPool {
			text,
			ends: name_ends,
		};
		names.validate_offsets()?;
		let placed = Placed { parents, names };
		ensure(placed.is_safe(), "unsafe path")?;
		Ok(placed)
	}

	/// Whether every path is safe when the directories it is placed in are. The
	/// names are checked, as checking the restored paths would check the path of
	/// a directory once for every file in it.
	fn is_safe(&self) -> bool {
		let mut placed = self.parents.iter().zip(self.names.iter());
		placed.all(|(&parent, name)| match parent {
			UNLISTED => is_safe_path(name),
			_ => is_safe_component(name),
		})
	}

	/// Whether every path lies in one of the first listed directories, as many
	/// as given, or in none.
	fn lies_among(&self, listed: usize) -> bool {
		self.parents.iter().all(|&parent| parent as usize <= listed)
	}

	/// The whole paths, which are the listed directories themselves: each lies
	/// in one that comes before it.
	fn listed(&self) -> Result<PathPool, Error> {
		let mut paths = PathPool::default();
		for (&parent, name) in self.parents.iter().zip(self.names.iter()) {
			let pushed = match parent {
				UNLISTED => paths.push(name),
				_ => {
					ensure((parent as usize) <= paths.len(), NO_SUCH_DIRECTORY)?;
					paths.push_below_own(parent as usize - 1, name)
				}
			};
			pushed.map_err(|error| match error {
				Error::Invalid(_) => Error::Corrupt("paths are too long".into()),
				other => other,
			})?;
		}
		Ok(paths)
	}
}

const NO_SUCH_DIRECTORY: &str = "a path lies in a directory that is not listed";

/// Finds the listed directories that paths lie in. Paths of one directory follow
/// one another, so the last answer serves most.
#[derive(Default)]
struct Placing<'a> {
	last: Option<(&'a str, Option<usize>)>,
}

impl<'a> Placing<'a> {
	/// The number of the directory among the first paths of `listed`, which are
	/// sorted, as many of them as `limit` gives.
	fn place(&mut self, directory: &'a str, listed: &PathPool, limit: usize) -> Option<usize> {
		if directory.is_empty() {
			return None;
		}
		match self.last {
			Some((last, found)) if last == directory => found,
			_ => {
				let found = listed.position_before(limit, directory);
				self.last = Some((directory, found));
				found
			}
		}
	}
}

/// Whether a name can be one component of an archive path. Names that Win32 would
/// normalize into something else (`.`, `..`, trailing dots and spaces) are refused,
/// so no archive path can lead outside the extraction directory.
pub(crate) fn is_safe_component(name: &str) -> bool {
	!name.is_empty() && !name.ends_with(['.', ' ']) && !name.contains(['\\', '/', ':', '\0'])
}

pub(crate) fn is_safe_path(path: &str) -> bool {
	path.split('\\').all(is_safe_component)
}

/// The times and the attributes of files or of directories, a column of each.
#[derive(Default)]
pub(crate) struct Stamps {
	/// Creation times in FILETIME units.
	pub created: Vec<u64>,
	/// Modification times in FILETIME units.
	pub modified: Vec<u64>,
	pub attributes: Vec<u32>,
}

impl Stamps {
	pub fn push(&mut self, stamp: Stamp) {
		self.created.push(stamp.created);
		self.modified.push(stamp.modified);
		self.attributes.push(stamp.attributes);
	}

	pub fn get(&self, at: usize) -> Stamp {
		Stamp {
			created: self.created[at],
			modified: self.modified[at],
			attributes: self.attributes[at],
		}
	}

	fn encode_into(&self, out: &mut Vec<u8>) {
		put(out, &self.created, u64::to_le_bytes);
		put(out, &self.modified, u64::to_le_bytes);
		put(out, &self.attributes, u32::to_le_bytes);
	}

	fn decode(reader: &mut Reader, count: u32) -> Result<Self, Error> {
		Ok(Stamps {
			created: reader.numbers(count, u64::from_le_bytes)?,
			modified: reader.numbers(count, u64::from_le_bytes)?,
			attributes: reader.numbers(count, u32::from_le_bytes)?,
		})
	}
}

/// The directories that were packed, each with its times and attributes: those
/// with nothing in them come back too.
#[derive(Default)]
pub(crate) struct Directories {
	pub paths: PathPool,
	pub stamps: Stamps,
}

impl Directories {
	pub fn push(&mut self, path: &str, stamp: Stamp) -> Result<(), Error> {
		self.paths.push(path)?;
		self.stamps.push(stamp);
		Ok(())
	}

	pub fn len(&self) -> usize {
		self.paths.len()
	}

	fn push_from(&mut self, source: &Directories, at: usize) -> Result<(), Error> {
		self.push(source.paths.get(at), source.stamps.get(at))
	}
}

/// What a link is in the file system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LinkKind {
	/// A symbolic link to a file.
	File = 0,
	/// A symbolic link to a directory.
	Directory = 1,
	/// A junction: a directory that stands for another, given by its full path.
	Junction = 2,
}

impl LinkKind {
	fn decode(number: u8) -> Result<Self, Error> {
		match number {
			0 => Ok(LinkKind::File),
			1 => Ok(LinkKind::Directory),
			2 => Ok(LinkKind::Junction),
			_ => Err(Error::Corrupt("unknown kind of link".into())),
		}
	}
}

/// The links that were packed: none is followed, each comes back as a link.
#[derive(Default)]
pub(crate) struct Links {
	pub paths: PathPool,
	targets: PathPool,
	pub kinds: Vec<LinkKind>,
	/// Whether the target is a path in the archive, which moves with the place
	/// the archive is extracted to, and not a path of the file system.
	pub is_inside: Vec<bool>,
}

impl Links {
	pub fn push(
		&mut self,
		path: &str,
		kind: LinkKind,
		target: &str,
		is_inside: bool,
	) -> Result<(), Error> {
		self.paths.push(path)?;
		self.targets.push(target)?;
		self.kinds.push(kind);
		self.is_inside.push(is_inside);
		Ok(())
	}

	pub fn len(&self) -> usize {
		self.paths.len()
	}

	pub fn target(&self, link: usize) -> &str {
		self.targets.get(link)
	}

	fn push_from(&mut self, source: &Links, link: usize) -> Result<(), Error> {
		self.push(
			source.paths.get(link),
			source.kinds[link],
			source.target(link),
			source.is_inside[link],
		)
	}

	fn validate(&self) -> Result<(), Error> {
		self.paths.validate_offsets()?;
		ensure(self.paths.iter().all(is_safe_path), "unsafe path")?;
		ensure(self.paths.is_strictly_sorted(), "links are not sorted")?;
		self.targets.validate_offsets()?;
		let inside = self.targets.iter().zip(&self.is_inside);
		ensure(
			inside
				.filter(|&(_, &is_inside)| is_inside)
				.all(|(target, _)| is_safe_path(target)),
			"unsafe target of a link",
		)
	}
}

/// A part of a block that another block stores: the block holds the rest of its
/// data itself, and the archive the part only once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Repeat {
	/// The block the part belongs to.
	pub block: u32,
	/// Where the part lies in the data of that block.
	pub position: u32,
	pub len: u32,
	/// The block that stores it, and where the part lies among what that block
	/// stores itself.
	pub source: u32,
	pub source_offset: u32,
}

/// The parts of blocks that other blocks store, in the order of their blocks and,
/// within a block, of their positions.
#[derive(Default)]
pub(crate) struct Repeats {
	items: Vec<Repeat>,
}

impl Repeats {
	/// The parts, which come in the order of their blocks and positions.
	pub fn new(items: Vec<Repeat>) -> Self {
		Repeats { items }
	}

	/// The parts of the block that other blocks store.
	pub fn of(&self, block: u32) -> &[Repeat] {
		let start = self.items.partition_point(|repeat| repeat.block < block);
		let end = self.items.partition_point(|repeat| repeat.block <= block);
		&self.items[start..end]
	}

	/// The bytes that the parts of the block take.
	pub fn len_in(&self, block: u32) -> u32 {
		self.of(block).iter().map(|repeat| repeat.len).sum()
	}

	/// These parts followed by those of `added`, whose blocks start at `first_block`.
	fn followed_by(&self, added: &Repeats, first_block: u32) -> Repeats {
		let moved = added.items.iter().map(|&repeat| Repeat {
			block: repeat.block + first_block,
			source: repeat.source + first_block,
			..repeat
		});
		Repeats::new(self.items.iter().copied().chain(moved).collect())
	}

	fn encode_into(&self, out: &mut Vec<u8>) {
		let column = |field: fn(&Repeat) -> u32| self.items.iter().map(field).collect::<Vec<_>>();
		put_steps(out, &column(|repeat| repeat.block));
		put(out, &column(|repeat| repeat.position), u32::to_le_bytes);
		put(out, &column(|repeat| repeat.len), u32::to_le_bytes);
		put(out, &column(|repeat| repeat.source), u32::to_le_bytes);
		put(
			out,
			&column(|repeat| repeat.source_offset),
			u32::to_le_bytes,
		);
	}

	fn decode(reader: &mut Reader, count: u32) -> Result<Self, Error> {
		let blocks = reader.steps(count)?;
		let positions = reader.numbers(count, u32::from_le_bytes)?;
		let lens = reader.numbers(count, u32::from_le_bytes)?;
		let sources = reader.numbers(count, u32::from_le_bytes)?;
		let source_offsets = reader.numbers(count, u32::from_le_bytes)?;
		let items = (0..count as usize)
			.map(|at| Repeat {
				block: blocks[at],
				position: positions[at],
				len: lens[at],
				source: sources[at],
				source_offset: source_offsets[at],
			})
			.collect();
		Ok(Repeats::new(items))
	}

	/// Whether every part lies in its block after the one before it, and among
	/// what another block stores itself.
	fn is_consistent(&self, block_raw: &[u32]) -> bool {
		let blocks = block_raw.len() as u32;
		let mut stored = vec![0_u64; block_raw.len()];
		let mut previous_end = (0, 0_u64);
		for repeat in &self.items {
			let end = u64::from(repeat.position) + u64::from(repeat.len);
			let follows = (repeat.block, u64::from(repeat.position)) >= previous_end;
			if !follows
				|| repeat.len == 0
				|| repeat.block >= blocks
				|| repeat.source >= blocks
				|| repeat.source == repeat.block
				|| end > u64::from(block_raw[repeat.block as usize])
			{
				return false;
			}
			stored[repeat.block as usize] += u64::from(repeat.len);
			previous_end = (repeat.block, end);
		}
		for (left, &raw) in stored.iter_mut().zip(block_raw) {
			*left = u64::from(raw) - *left;
		}
		self.items.iter().all(|repeat| {
			u64::from(repeat.source_offset) + u64::from(repeat.len)
				<= stored[repeat.source as usize]
		})
	}
}

/// The rows of two tables in the order of their paths, each given by its table and
/// its place there: every row of `new`, and the rows of `old` whose paths are not
/// replaced.
fn merged_by_path<'a, T>(
	[old, new]: [&'a T; 2],
	paths: impl Fn(&'a T) -> &'a PathPool,
	is_replaced: impl Fn(&str) -> bool,
) -> impl Iterator<Item = (&'a T, usize)> {
	let rows = |table| {
		paths(table)
			.iter()
			.zip(0..)
			.map(move |(path, at)| (path, (table, at)))
	};
	let kept = rows(old).filter(|(path, _)| !is_replaced(path));
	kept.chain(rows(new))
		.collect::<BTreeMap<&str, _>>()
		.into_values()
}

/// The table of contents of an archive, stored as fixed-width columns.
pub(crate) struct Index {
	/// Files at least this long get blocks of their own.
	pub shared_limit: u32,
	/// Length of every block of such a file except the last.
	pub chunk_len: u32,
	/// The paths of the files, placed among the directories.
	pub files: Placed,
	pub lengths: Vec<u64>,
	pub stamps: Stamps,
	/// First block of each file, or [`NO_BLOCK`].
	pub file_block: Vec<u32>,
	/// Position of each file's data within its shared block.
	pub file_offset: Vec<u32>,
	pub block_position: Vec<u64>,
	pub block_packed: Vec<u32>,
	pub block_raw: Vec<u32>,
	pub block_codec: Vec<Codec>,
	/// The seal of every block of an encrypted archive; none of any other.
	pub block_seal: Vec<Seal>,
	/// The parts of blocks that other blocks store.
	pub repeats: Repeats,
	pub directories: Directories,
	pub links: Links,
	/// Whether the index has sections this version does not know.
	pub has_unknown_sections: bool,
}

impl Index {
	pub fn new(shared_limit: u32, chunk_len: u32) -> Self {
		Index {
			shared_limit,
			chunk_len,
			files: Placed::default(),
			lengths: Vec::new(),
			stamps: Stamps::default(),
			file_block: Vec::new(),
			file_offset: Vec::new(),
			block_position: Vec::new(),
			block_packed: Vec::new(),
			block_raw: Vec::new(),
			block_codec: Vec::new(),
			block_seal: Vec::new(),
			repeats: Repeats::default(),
			directories: Directories::default(),
			links: Links::default(),
			has_unknown_sections: false,
		}
	}

	pub fn file_count(&self) -> u32 {
		self.lengths.len() as u32
	}

	pub fn block_count(&self) -> u32 {
		self.block_raw.len() as u32
	}

	/// Whether the file has blocks of its own instead of sharing one.
	pub fn is_chunked(&self, file: u32) -> bool {
		self.lengths[file as usize] >= u64::from(self.shared_limit)
	}

	pub fn chunk_count(&self, file: u32) -> u32 {
		self.lengths[file as usize].div_ceil(u64::from(self.chunk_len)) as u32
	}

	/// The path of the file.
	pub fn path(&self, file: u32) -> ArchivePath<'_> {
		let name = self.files.names.get(file as usize);
		match self.files.parents[file as usize] {
			UNLISTED => ArchivePath::from(name),
			parent => ArchivePath::below(self.directories.paths.get(parent as usize - 1), name),
		}
	}

	/// The paths of the files, in their order.
	pub fn paths(&self) -> impl Iterator<Item = ArchivePath<'_>> {
		(0..self.file_count()).map(|file| self.path(file))
	}

	/// The directories that hold files without being listed.
	pub fn unlisted_directories(&self) -> impl Iterator<Item = &str> {
		let files = self.files.parents.iter().zip(self.files.names.iter());
		files
			.filter(|&(&parent, _)| parent == UNLISTED)
			.map(|(_, path)| ArchivePath::from(path).directory())
			.filter(|directory| !directory.is_empty())
	}

	/// Appends the paths of files, which come in their order, placing them among
	/// the directories: those have to be all there.
	pub fn push_paths<'a>(&mut self, paths: impl Iterator<Item = &'a str>) -> Result<(), Error> {
		let listed = &self.directories.paths;
		let mut placing = Placing::default();
		for path in paths.map(ArchivePath::from) {
			let parent = placing.place(path.directory(), listed, listed.len());
			self.files.push(path, parent)?;
		}
		Ok(())
	}

	/// Total size of the files whose data the archive holds.
	pub fn stored_bytes(&self) -> u64 {
		let files = self.file_block.iter().zip(&self.lengths);
		files
			.filter(|&(&block, _)| block != NO_BLOCK)
			.map(|(_, &len)| len)
			.sum()
	}

	/// The index of the archive once `added` is appended to it: the blocks of
	/// `added` follow these, and its files and links take the place of the files
	/// and links with the same paths, as Windows compares them; so does a
	/// directory of a directory.
	pub fn with_added(&self, added: &Index) -> Result<Index, Error> {
		let mut merged = Index::new(self.shared_limit, self.chunk_len);
		merged.block_position = [&self.block_position[..], &added.block_position].concat();
		merged.block_packed = [&self.block_packed[..], &added.block_packed].concat();
		merged.block_raw = [&self.block_raw[..], &added.block_raw].concat();
		merged.block_codec = [&self.block_codec[..], &added.block_codec].concat();
		merged.block_seal = [&self.block_seal[..], &added.block_seal].concat();
		let first_added_block = self.block_count();
		merged.repeats = self.repeats.followed_by(&added.repeats, first_added_block);
		let directories: HashSet<PathKey> =
			added.directories.paths.iter().map(PathKey::of).collect();
		for (from, at) in merged_by_path(
			[&self.directories, &added.directories],
			|directories| &directories.paths,
			|path| directories.contains(&PathKey::of(path)),
		) {
			merged.directories.push_from(from, at)?;
		}
		let links = added.links.paths.iter().map(PathKey::of);
		let replaced: HashSet<PathKey> = added.paths().map(PathKey::of).chain(links).collect();
		let mut kept = (0..self.file_count())
			.filter(|&file| !replaced.contains(&PathKey::of(self.path(file))))
			.peekable();
		let mut new = (0..added.file_count()).peekable();
		let mut placing = Placing::default();
		while kept.peek().is_some() || new.peek().is_some() {
			let old_path = kept.peek().map(|&old| self.path(old));
			let is_next = |&new: &u32| old_path.is_none_or(|old_path| added.path(new) < old_path);
			match new.next_if(is_next) {
				Some(new) => merged.push_file(added, new, first_added_block, &mut placing)?,
				None => {
					let old = kept.next().expect("a kept file is left");
					merged.push_file(self, old, 0, &mut placing)?;
				}
			}
		}
		let links = [&self.links, &added.links];
		for (from, at) in merged_by_path(
			links,
			|links| &links.paths,
			|path| replaced.contains(&PathKey::of(path)),
		) {
			merged.links.push_from(from, at)?;
		}
		Ok(merged)
	}

	/// Whether a file, a directory or another link lies where a link is or below
	/// it: extracting it would write through the link, outside the destination.
	fn has_entry_at_a_link(&self) -> bool {
		if self.links.len() == 0 {
			return false;
		}
		// A link takes its path as a file does. The other entries are looked up
		// among the links, which are few: sorting all the entries by their keys took
		// over half of the time of opening a large archive.
		let Some(taken) = TakenPaths::apart(self.links.paths.iter()) else {
			return true;
		};
		let mut directories = self.directories.paths.iter();
		directories.any(|path| taken.holds(path)) || self.paths().any(|path| taken.holds(path))
	}

	/// The index without the files whose paths `is_removed` names; what the blocks
	/// hold of them stays there, unused.
	pub fn without_files(self, is_removed: impl Fn(ArchivePath) -> bool) -> Result<Index, Error> {
		let mut kept = Index::new(self.shared_limit, self.chunk_len);
		for file in (0..self.file_count()).filter(|&file| !is_removed(self.path(file))) {
			kept.files.push_from(&self.files, file as usize)?;
			kept.push_record(&self, file, 0);
		}
		Ok(Index {
			files: kept.files,
			lengths: kept.lengths,
			stamps: kept.stamps,
			file_block: kept.file_block,
			file_offset: kept.file_offset,
			..self
		})
	}

	/// Copies a file of another index, whose blocks start at `first_block` here,
	/// placing it among the directories: those have to be all there.
	fn push_file<'a>(
		&mut self,
		source: &'a Index,
		file: u32,
		first_block: u32,
		placing: &mut Placing<'a>,
	) -> Result<(), Error> {
		let path = source.path(file);
		let listed = &self.directories.paths;
		let parent = placing.place(path.directory(), listed, listed.len());
		self.files.push(path, parent)?;
		self.push_record(source, file, first_block);
		Ok(())
	}

	/// Copies what another index, whose blocks start at `first_block` here, tells
	/// of a file besides its path.
	fn push_record(&mut self, source: &Index, file: u32, first_block: u32) {
		let file = file as usize;
		self.lengths.push(source.lengths[file]);
		self.stamps.push(source.stamps.get(file));
		self.file_block.push(match source.file_block[file] {
			NO_BLOCK => NO_BLOCK,
			block => block + first_block,
		});
		self.file_offset.push(source.file_offset[file]);
	}

	pub fn encode(&self) -> Vec<u8> {
		let files = &self.files;
		let directories = Placed::of_listed(&self.directories.paths);
		let texts = [
			&files.names.text,
			&directories.names.text,
			&self.links.paths.text,
			&self.links.targets.text,
		];
		let mut out = Vec::with_capacity(
			COUNTS_LEN
				+ self.lengths.len() * FILE_RECORD_LEN
				+ self.block_raw.len() * BLOCK_RECORD_LEN
				+ self.repeats.items.len() * REPEAT_RECORD_LEN
				+ self.directories.len() * DIRECTORY_RECORD_LEN
				+ self.links.len() * LINK_RECORD_LEN
				+ texts.iter().map(|text| text.len()).sum::<usize>()
				+ SECTION_HEADER_LEN
				+ self.block_seal.len() * SEAL_LEN,
		);
		put(
			&mut out,
			&[
				self.shared_limit,
				self.chunk_len,
				self.file_count(),
				self.block_count(),
				self.directories.len() as u32,
				files.names.text.len() as u32,
				directories.names.text.len() as u32,
				self.links.len() as u32,
				self.links.paths.text.len() as u32,
				self.links.targets.text.len() as u32,
				self.repeats.items.len() as u32,
			],
			u32::to_le_bytes,
		);
		put_steps(&mut out, &files.parents);
		put_steps(&mut out, &files.names.ends);
		put(&mut out, &self.lengths, u64::to_le_bytes);
		self.stamps.encode_into(&mut out);
		put(&mut out, &self.file_block, u32::to_le_bytes);
		for (file, offset) in self.file_offset.iter().enumerate() {
			let gap = offset.wrapping_sub(self.offset_after_previous(file));
			out.extend_from_slice(&gap.to_le_bytes());
		}
		put(&mut out, &self.block_position, u64::to_le_bytes);
		put(&mut out, &self.block_packed, u32::to_le_bytes);
		put(&mut out, &self.block_raw, u32::to_le_bytes);
		put(&mut out, &self.block_codec, |codec| [codec as u8]);
		self.repeats.encode_into(&mut out);
		put_steps(&mut out, &directories.parents);
		put_steps(&mut out, &directories.names.ends);
		self.directories.stamps.encode_into(&mut out);
		put_steps(&mut out, &self.links.paths.ends);
		put_steps(&mut out, &self.links.targets.ends);
		put(&mut out, &self.links.kinds, |kind| [kind as u8]);
		put(&mut out, &self.links.is_inside, |is_inside| {
			[u8::from(is_inside)]
		});
		for text in texts {
			out.extend_from_slice(text.as_bytes());
		}
		if !self.block_seal.is_empty() {
			let len = self.block_seal.len() * SEAL_LEN;
			put(&mut out, &[SEALS_SECTION, len as u32], u32::to_le_bytes);
			put(&mut out, &self.block_seal, Seal::encode);
		}
		out
	}

	/// Where the data of the file would begin if it followed the data of the file
	/// before it in the same block, as it does for small files packed in the order
	/// of their paths. The archive stores how far from there it begins, which is
	/// then zero.
	fn offset_after_previous(&self, file: usize) -> u32 {
		match file.checked_sub(1) {
			Some(previous) if self.file_block[previous] == self.file_block[file] => {
				self.file_offset[previous].wrapping_add(self.lengths[previous] as u32)
			}
			_ => 0,
		}
	}

	/// Decodes and fully validates an index; `data_end` is where block data ends in
	/// the archive. A decoded index can be trusted by the extraction code.
	pub fn decode(bytes: &[u8], data_end: u64) -> Result<Self, Error> {
		let mut reader = Reader { bytes };
		let shared_limit = reader.number(u32::from_le_bytes)?;
		let chunk_len = reader.number(u32::from_le_bytes)?;
		let files = reader.number(u32::from_le_bytes)?;
		let blocks = reader.number(u32::from_le_bytes)?;
		let directories = reader.number(u32::from_le_bytes)?;
		let paths_len = reader.number(u32::from_le_bytes)?;
		let directories_len = reader.number(u32::from_le_bytes)?;
		let links = reader.number(u32::from_le_bytes)?;
		let link_paths_len = reader.number(u32::from_le_bytes)?;
		let link_targets_len = reader.number(u32::from_le_bytes)?;
		let repeats = reader.number(u32::from_le_bytes)?;
		let file_parents = reader.steps(files)?;
		let name_ends = reader.steps(files)?;
		let lengths = reader.numbers(files, u64::from_le_bytes)?;
		let stamps = Stamps::decode(&mut reader, files)?;
		let file_block = reader.numbers(files, u32::from_le_bytes)?;
		let file_offset = reader.numbers(files, u32::from_le_bytes)?;
		let block_position = reader.numbers(blocks, u64::from_le_bytes)?;
		let block_packed = reader.numbers(blocks, u32::from_le_bytes)?;
		let block_raw = reader.numbers(blocks, u32::from_le_bytes)?;
		let block_codec = reader.numbers(blocks, u8::from_le_bytes)?;
		let repeats = Repeats::decode(&mut reader, repeats)?;
		let directory_parents = reader.steps(directories)?;
		let directory_name_ends = reader.steps(directories)?;
		let directory_stamps = Stamps::decode(&mut reader, directories)?;
		let link_path_ends = reader.steps(links)?;
		let link_target_ends = reader.steps(links)?;
		let link_kinds = reader.numbers(links, u8::from_le_bytes)?;
		let link_is_inside = reader.numbers(links, u8::from_le_bytes)?;
		let files = Placed::decode(file_parents, name_ends, reader.text(paths_len)?)?;
		let directories = Placed::decode(
			directory_parents,
			directory_name_ends,
			reader.text(directories_len)?,
		)?;
		let directory_paths = directories.listed()?;
		ensure(files.lies_among(directory_paths.len()), NO_SUCH_DIRECTORY)?;
		let mut index = Index {
			shared_limit,
			chunk_len,
			files,
			lengths,
			stamps,
			file_block,
			file_offset,
			block_position,
			block_packed,
			block_raw,
			block_codec: block_codec
				.into_iter()
				.map(Codec::decode)
				.collect::<Result<_, _>>()?,
			block_seal: Vec::new(),
			repeats,
			directories: Directories {
				paths: directory_paths,
				stamps: directory_stamps,
			},
			links: Links {
				paths: PathPool {
					text: reader.text(link_paths_len)?,
					ends: link_path_ends,
				},
				targets: PathPool {
					text: reader.text(link_targets_len)?,
					ends: link_target_ends,
				},
				kinds: link_kinds
					.into_iter()
					.map(LinkKind::decode)
					.collect::<Result<_, _>>()?,
				is_inside: link_is_inside.into_iter().map(|flag| flag != 0).collect(),
			},
			has_unknown_sections: false,
		};
		for file in 0..index.file_offset.len() {
			index.file_offset[file] =
				index.file_offset[file].wrapping_add(index.offset_after_previous(file));
		}
		index.read_sections(&mut reader)?;
		index.validate(data_end)?;
		Ok(index)
	}

	/// Reads the sections after the fixed part of the index, each a 32-bit tag and a
	/// 32-bit length followed by its data, and skips those this version does not
	/// know.
	fn read_sections(&mut self, reader: &mut Reader) -> Result<(), Error> {
		while !reader.bytes.is_empty() {
			let tag = reader.number(u32::from_le_bytes)?;
			let len = reader.number(u32::from_le_bytes)?;
			let data = reader.take(len as usize)?;
			match tag {
				SEALS_SECTION => {
					let (seals, rest) = data.as_chunks();
					ensure(rest.is_empty(), "invalid seals of blocks")?;
					self.block_seal = seals.iter().copied().map(Seal::decode).collect();
				}
				_ => self.has_unknown_sections = true,
			}
		}
		Ok(())
	}

	/// Checks that every block has a seal, as in an encrypted archive.
	pub fn ensure_sealed(&self) -> Result<(), Error> {
		ensure(
			self.block_seal.len() == self.block_raw.len(),
			"a block has no seal",
		)
	}

	fn validate(&self, data_end: u64) -> Result<(), Error> {
		ensure(
			[self.shared_limit, self.chunk_len]
				.iter()
				.all(|len| (1..=MAX_BLOCK_LEN).contains(len)),
			"invalid block sizes",
		)?;
		// The paths of files and of directories were found safe as they were read.
		ensure(self.is_sorted(), "paths are not sorted")?;
		self.links.validate()?;
		ensure(!self.has_entry_at_a_link(), "an entry lies where a link is")?;
		self.validate_blocks(data_end)?;
		let mut chunk_owners = vec![NO_FILE; self.block_raw.len()];
		(0..self.file_count()).try_for_each(|file| {
			ensure(
				self.is_file_consistent(file, &mut chunk_owners),
				"invalid file description",
			)
		})
	}

	/// Whether the files are in the order of their paths, none of which is there
	/// twice. Files of one directory are told apart by their names.
	fn is_sorted(&self) -> bool {
		let (parents, names) = (&self.files.parents, &self.files.names);
		(1..self.lengths.len()).all(|file| match parents[file - 1] == parents[file] {
			true => names.get(file - 1) < names.get(file),
			false => self.path(file as u32 - 1) < self.path(file as u32),
		})
	}

	fn validate_blocks(&self, data_end: u64) -> Result<(), Error> {
		for block in 0..self.block_raw.len() {
			ensure(
				self.block_raw[block] <= MAX_BLOCK_LEN,
				"invalid block description",
			)?;
			ensure(
				self.is_block_inside(block, data_end),
				"a block lies outside the data area",
			)?;
		}
		ensure(
			self.repeats.is_consistent(&self.block_raw),
			"invalid parts of blocks",
		)
	}

	/// A block that was never written (its file was skipped) has no packed bytes.
	fn is_block_inside(&self, block: usize, data_end: u64) -> bool {
		let packed = u64::from(self.block_packed[block]);
		let position = self.block_position[block];
		packed == 0
			|| (position >= HEADER_LEN as u64
				&& position
					.checked_add(packed)
					.is_some_and(|end| end <= data_end))
	}

	/// `chunk_owners` names, for every block, the file whose chunks were found to
	/// begin or continue there.
	fn is_file_consistent(&self, file: u32, chunk_owners: &mut [u32]) -> bool {
		match self.file_block[file as usize] {
			NO_BLOCK => true,
			block if self.is_chunked(file) => match chunk_owners.get(block as usize) {
				None => false,
				Some(&NO_FILE) => self.claim_chunks(file, block, chunk_owners),
				Some(&owner) => self.has_same_chunks(file, owner),
			},
			block => self.is_shared_file_consistent(file, block),
		}
	}

	/// Whether the file can share its chunks with their owner. Checking the chunks
	/// once, for the owner, keeps the validation linear in the size of the index.
	fn has_same_chunks(&self, file: u32, owner: u32) -> bool {
		self.file_block[file as usize] == self.file_block[owner as usize]
			&& self.lengths[file as usize] == self.lengths[owner as usize]
	}

	fn is_shared_file_consistent(&self, file: u32, block: u32) -> bool {
		block < self.block_count()
			&& self.block_packed[block as usize] != 0
			&& u64::from(self.file_offset[file as usize]) + self.lengths[file as usize]
				<= u64::from(self.block_raw[block as usize])
	}

	/// Makes the file the owner of its chunks, if they are consistent and nobody
	/// else's.
	fn claim_chunks(&self, file: u32, first_block: u32, chunk_owners: &mut [u32]) -> bool {
		let len = self.lengths[file as usize];
		let chunk_len = u64::from(self.chunk_len);
		let blocks_left = &mut chunk_owners[first_block as usize..];
		let chunks = len.div_ceil(chunk_len);
		if chunks > blocks_left.len() as u64 {
			return false;
		}
		let owners = blocks_left[..chunks as usize].iter_mut();
		owners
			.zip(first_block as usize..)
			.zip(0..)
			.all(|((owner, block), chunk)| {
				let is_free = mem::replace(owner, file) == NO_FILE;
				is_free
					&& self.block_packed[block] != 0
					&& u64::from(self.block_raw[block]) == (len - chunk * chunk_len).min(chunk_len)
			})
	}
}

fn ensure(condition: bool, problem: &str) -> Result<(), Error> {
	if condition {
		Ok(())
	} else {
		Err(Error::Corrupt(problem.into()))
	}
}

fn put<T: Copy, const N: usize>(out: &mut Vec<u8>, values: &[T], encode: fn(T) -> [u8; N]) {
	for &value in values {
		out.extend_from_slice(&encode(value));
	}
}

/// Writes every number as its distance from the one before it, the first from
/// zero: numbers that grow evenly or repeat compress far better so.
fn put_steps(out: &mut Vec<u8>, values: &[u32]) {
	let mut previous = 0;
	for &value in values {
		out.extend_from_slice(&value.wrapping_sub(previous).to_le_bytes());
		previous = value;
	}
}

struct Reader<'a> {
	bytes: &'a [u8],
}

impl<'a> Reader<'a> {
	fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
		ensure(len <= self.bytes.len(), "the index is truncated")?;
		let (head, tail) = self.bytes.split_at(len);
		self.bytes = tail;
		Ok(head)
	}

	fn number<T, const N: usize>(&mut self, decode: fn([u8; N]) -> T) -> Result<T, Error> {
		let bytes = self.take(N)?;
		Ok(decode(bytes.try_into().expect("take returns N bytes")))
	}

	fn numbers<T, const N: usize>(
		&mut self,
		count: u32,
		decode: fn([u8; N]) -> T,
	) -> Result<Vec<T>, Error> {
		let (values, _) = self.take(count as usize * N)?.as_chunks::<N>();
		Ok(values.iter().map(|&value| decode(value)).collect())
	}

	/// Reads numbers written by [`put_steps`].
	fn steps(&mut self, count: u32) -> Result<Vec<u32>, Error> {
		let mut values = self.numbers(count, u32::from_le_bytes)?;
		let mut previous = 0_u32;
		for value in &mut values {
			*value = value.wrapping_add(previous);
			previous = *value;
		}
		Ok(values)
	}

	fn text(&mut self, len: u32) -> Result<String, Error> {
		String::from_utf8(self.take(len as usize)?.to_vec())
			.map_err(|_| Error::Corrupt("paths are not valid UTF-8".into()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const DATA_END: u64 = 100;
	const CHUNK_LEN: u32 = 2;

	/// An index of one file, which lies in no listed directory: its path is kept
	/// as it is given, even one that no archive may have.
	fn index_with_one_file(path: &str) -> Index {
		let mut index = Index::new(1 << 20, 4 << 20);
		index.files.names.push(path).unwrap();
		index.files.parents.push(UNLISTED);
		index.lengths.push(3);
		index.stamps.push(Stamp::default());
		index.file_block.push(0);
		index.file_offset.push(0);
		index.block_raw.push(3);
		index.block_position.push(HEADER_LEN as u64);
		index.block_packed.push(12);
		index.block_codec.push(Codec::Zstd);
		index
	}

	/// An index of files with blocks of their own, each given by its length and its
	/// first block.
	fn index_with_chunked_files(files: &[(u64, u32)], block_raw: &[u32]) -> Index {
		let mut index = Index::new(1, CHUNK_LEN);
		let paths: Vec<String> = (0..files.len())
			.map(|number| format!("file{number}"))
			.collect();
		index.push_paths(paths.iter().map(String::as_str)).unwrap();
		for &(len, first_block) in files {
			index.lengths.push(len);
			index.stamps.push(Stamp::default());
			index.file_block.push(first_block);
			index.file_offset.push(0);
		}
		index.block_raw = block_raw.to_vec();
		index.block_position = vec![HEADER_LEN as u64; block_raw.len()];
		index.block_packed = vec![12; block_raw.len()];
		index.block_codec = vec![Codec::Zstd; block_raw.len()];
		index
	}

	fn decode(index: &Index) -> Result<Index, Error> {
		Index::decode(&index.encode(), DATA_END)
	}

	#[test]
	fn decoding_restores_an_encoded_index() {
		let decoded = decode(&index_with_one_file("dir\\file.txt")).unwrap();

		assert_eq!(decoded.path(0), "dir\\file.txt");
		assert_eq!(decoded.lengths, [3]);
		assert_eq!(decoded.block_packed, [12]);
		assert_eq!(decoded.block_codec, [Codec::Zstd]);
	}

	#[test]
	fn the_header_written_can_be_read() {
		for is_encrypted in [false, true] {
			let header = Header {
				is_encrypted,
				archive_len: 1234,
			};
			assert_eq!(Header::decode(&header.encode()).unwrap(), header);
		}
	}

	#[test]
	fn a_header_of_version_zero_is_not_of_an_archive() {
		let header = Header {
			is_encrypted: false,
			archive_len: 1234,
		};
		let mut encoded = header.encode();
		encoded[MAGIC.len()] = 0;

		assert!(matches!(Header::decode(&encoded), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_skips_a_section_it_does_not_know() {
		let mut encoded = index_with_one_file("file.txt").encode();
		let section_data = b"later";
		encoded.extend_from_slice(&7u32.to_le_bytes());
		encoded.extend_from_slice(&(section_data.len() as u32).to_le_bytes());
		encoded.extend_from_slice(section_data);

		let decoded = Index::decode(&encoded, DATA_END).unwrap();

		assert!(decoded.has_unknown_sections);
	}

	#[test]
	fn the_seals_of_blocks_survive_encoding() {
		let mut index = index_with_one_file("file.txt");
		index.block_seal = vec![Seal::decode(std::array::from_fn(|at| at as u8))];

		let decoded = decode(&index).unwrap();

		assert_eq!(decoded.block_seal, index.block_seal);
		assert!(!decoded.has_unknown_sections);
	}

	#[test]
	fn a_block_without_a_seal_is_told_apart() {
		let index = index_with_one_file("file.txt");

		assert!(matches!(index.ensure_sealed(), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_block_of_an_unknown_codec() {
		let encoded = index_with_one_file("file.txt").encode();
		let codec_position = COUNTS_LEN + FILE_RECORD_LEN + BLOCK_RECORD_LEN - 1;
		let mut changed = encoded.clone();
		changed[codec_position] = Codec::Lzma2 as u8 + 1;

		assert_eq!(encoded[codec_position], Codec::Zstd as u8);
		assert!(matches!(
			Index::decode(&changed, DATA_END),
			Err(Error::Unsupported(_))
		));
	}

	#[test]
	fn decoding_rejects_a_path_leading_outside_the_destination() {
		for path in [
			"..\\evil.txt",
			"dir\\..\\..\\evil.txt",
			"C:\\evil.txt",
			"\\evil.txt",
		] {
			assert!(
				matches!(decode(&index_with_one_file(path)), Err(Error::Corrupt(_))),
				"{path} was accepted"
			);
		}
	}

	#[test]
	fn decoding_rejects_an_unsafe_name_of_a_file_in_a_listed_directory() {
		let index = index_with_shared_files(&[("dir\\..", 1, 0)], &["dir"]);

		assert_eq!(index.files.parents(), [1]);
		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_an_unsafe_name_of_a_directory_in_a_listed_directory() {
		let mut index = index_with_one_file("file.txt");
		let directories = &mut index.directories;
		directories.push("dir", Stamp::default()).unwrap();
		directories.push("dir\\sub.", Stamp::default()).unwrap();

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_file_below_a_link() {
		let mut index = index_with_one_file("link\\file.txt");
		let target = "C:\\target";
		index
			.links
			.push("link", LinkKind::Junction, target, false)
			.unwrap();

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_link_inside_that_leads_outside_the_destination() {
		let mut index = index_with_one_file("file.txt");
		let target = "..\\outside";
		index
			.links
			.push("link", LinkKind::Junction, target, true)
			.unwrap();

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn directories_and_links_survive_encoding() {
		let mut index = index_with_one_file("file.txt");
		let stamp = Stamp {
			created: 5,
			modified: 7,
			attributes: 2,
		};
		index.directories.push("hidden", stamp).unwrap();
		index
			.links
			.push("link", LinkKind::Directory, "hidden", true)
			.unwrap();

		let decoded = decode(&index).unwrap();

		assert_eq!(decoded.directories.paths.get(0), "hidden");
		assert_eq!(decoded.directories.stamps.get(0), stamp);
		assert_eq!(
			(decoded.links.paths.get(0), decoded.links.target(0)),
			("link", "hidden")
		);
		assert_eq!(
			(decoded.links.kinds[0], decoded.links.is_inside[0]),
			(LinkKind::Directory, true)
		);
	}

	/// An index of files that share one block of a hundred bytes, each given by
	/// its path, its length and its place in the block, and of the directories.
	fn index_with_shared_files(files: &[(&str, u64, u32)], directories: &[&str]) -> Index {
		let mut index = Index::new(1 << 20, 4 << 20);
		for directory in directories {
			index.directories.push(directory, Stamp::default()).unwrap();
		}
		index
			.push_paths(files.iter().map(|&(path, _, _)| path))
			.unwrap();
		for &(_, len, offset) in files {
			index.lengths.push(len);
			index.stamps.push(Stamp::default());
			index.file_block.push(0);
			index.file_offset.push(offset);
		}
		index.block_raw.push(100);
		index.block_position.push(HEADER_LEN as u64);
		index.block_packed.push(12);
		index.block_codec.push(Codec::Zstd);
		index
	}

	#[test]
	fn paths_in_and_outside_listed_directories_survive_encoding() {
		let paths = [
			"a\\b\\deep.txt",
			"a\\near.txt",
			"top.txt",
			"unlisted\\file.txt",
		];
		let directories = ["a", "a\\b", "lone\\below"];
		let index = index_with_shared_files(&paths.map(|path| (path, 1, 0)), &directories);

		let decoded = decode(&index).unwrap();

		assert_eq!(decoded.paths().collect::<Vec<_>>(), paths);
		assert_eq!(decoded.files.parents(), [2, 1, 0, 0]);
		assert_eq!(
			decoded.directories.paths.iter().collect::<Vec<_>>(),
			["a", "a\\b", "lone\\below"]
		);
	}

	#[test]
	fn the_places_of_files_in_a_block_survive_encoding() {
		let files = [
			("after.txt", 5, 10),
			("before.txt", 10, 0),
			("gap.txt", 3, 40),
		];
		let index = index_with_shared_files(&files, &[]);

		let decoded = decode(&index).unwrap();

		assert_eq!(decoded.file_offset, [10, 0, 40]);
	}

	#[test]
	fn decoding_rejects_a_directory_placed_in_one_that_follows_it() {
		let mut index = Index::new(1 << 20, 4 << 20);
		index.directories.push("a", Stamp::default()).unwrap();
		let mut encoded = index.encode();
		encoded[COUNTS_LEN] = 1;

		let result = Index::decode(&encoded, DATA_END);

		assert!(matches!(result, Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_file_placed_in_a_directory_that_is_not_listed() {
		let mut encoded = index_with_one_file("file.txt").encode();
		encoded[COUNTS_LEN] = 1;

		let result = Index::decode(&encoded, DATA_END);

		assert!(matches!(result, Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_block_outside_the_data_area() {
		let mut index = index_with_one_file("file.txt");
		index.block_position[0] = DATA_END - 5;

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_file_extending_past_its_block() {
		let mut index = index_with_one_file("file.txt");
		index.lengths[0] = 4;

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_accepts_files_that_share_their_chunks() {
		let index = index_with_chunked_files(&[(3, 0), (3, 0)], &[2, 1]);

		assert!(decode(&index).is_ok());
	}

	#[test]
	fn decoding_rejects_a_file_with_more_chunks_than_there_are_blocks() {
		let index = index_with_chunked_files(&[(u64::MAX, 0)], &[2]);

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_files_of_different_lengths_in_the_same_chunks() {
		let index = index_with_chunked_files(&[(4, 0), (3, 0)], &[2, 2]);

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_file_that_begins_in_the_chunks_of_another() {
		let index = index_with_chunked_files(&[(4, 0), (2, 1)], &[2, 2]);

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}

	#[test]
	fn decoding_rejects_a_truncated_index() {
		let encoded = index_with_one_file("file.txt").encode();

		let result = Index::decode(&encoded[..encoded.len() - 1], DATA_END);

		assert!(matches!(result, Err(Error::Corrupt(_))));
	}
	/// An index of two blocks of 100 bytes without files, the second of which has
	/// the given part stored in the first.
	fn index_with_repeat(source_offset: u32, len: u32) -> (Index, Repeat) {
		let mut index = Index::new(1 << 20, 4 << 20);
		index.block_raw = vec![100, 100];
		index.block_position = vec![HEADER_LEN as u64; 2];
		index.block_packed = vec![12; 2];
		index.block_codec = vec![Codec::Zstd; 2];
		let repeat = Repeat {
			block: 1,
			position: 10,
			len,
			source: 0,
			source_offset,
		};
		index.repeats = Repeats::new(vec![repeat]);
		(index, repeat)
	}

	#[test]
	fn decoding_restores_the_parts_of_blocks_that_others_store() {
		let (index, repeat) = index_with_repeat(60, 40);

		let decoded = decode(&index).unwrap();

		assert_eq!(decoded.repeats.of(1), [repeat]);
		assert!(decoded.repeats.of(0).is_empty());
	}

	#[test]
	fn decoding_rejects_a_part_beyond_what_its_source_stores() {
		let (index, _) = index_with_repeat(61, 40);

		assert!(matches!(decode(&index), Err(Error::Corrupt(_))));
	}
}

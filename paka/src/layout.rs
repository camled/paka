use std::collections::HashMap;

use crate::duplicates::Verdict;
use crate::error::Error;
use crate::format::{Index, NO_BLOCK};
use crate::pack::BlockSizes;
use crate::scan::{Scan, SourceFile};

/// A part of a planned block: the data of a file, or a part of it.
pub(crate) struct Piece {
	/// The file whose data it is.
	pub file: u32,
	/// The other files with the same contents, to read it from when the file
	/// cannot be read.
	pub copies: Vec<u32>,
	/// Where the data begins in the file.
	pub position: u64,
	/// Where it goes in the block.
	pub offset: u32,
	pub len: u32,
}

/// A block planned for good, as packing reads it.
pub(crate) struct PlannedBlock {
	pub number: u32,
	pub raw_len: u32,
	/// How many files are complete once the block has been packed.
	pub files_ending: u64,
	pub pieces: Vec<Piece>,
}

/// What comparing found of the files of one length.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Compared {
	/// The files that are copies of another, and their bytes.
	pub copies: u64,
	pub copy_bytes: u64,
	/// The bytes that are copies if all the files hold the same: those of every
	/// file but one.
	pub most_copy_bytes: u64,
}

/// Plans where the data of every scanned file goes in the archive, in the order of
/// storage, as far as it is known which files are copies of others. The blocks
/// come out as they would if that were known of every file from the start.
///
/// Files of one type, and among them files of one name, are stored next to each
/// other: similar data in one block compresses better than the mix of types that a
/// directory holds.
pub(crate) struct Plan {
	index: Index,
	/// Every file, in the order of storage.
	order: Vec<u32>,
	/// The position in `order` of the next file to place.
	next: usize,
	/// For every file, the file its data is stored with; `None` until it is known.
	originals: Vec<Option<u32>>,
	/// The copies of the files that have any, in the order of their numbers.
	copies: HashMap<u32, Vec<u32>>,
	/// The files placed, in the order in which their data is stored.
	stored: Vec<u32>,
	/// For every block, the position in `stored` of the first file it holds.
	block_first: Vec<u32>,
	/// Whether the last block is a shared one that may take more files.
	shared_is_open: bool,
	/// The blocks handed out.
	released: u32,
}

impl Plan {
	/// A plan of the scanned files in blocks of the given sizes, in which the
	/// originals of the `compared` files are not known yet: the others are their own.
	pub fn new(
		scan: &Scan,
		blocks: BlockSizes,
		compared: impl Iterator<Item = u32>,
	) -> Result<Self, Error> {
		let index = describe(scan, blocks)?;
		let mut order: Vec<u32> = (0..index.file_count()).collect();
		order.sort_by_cached_key(|&file| (storage_key(&index, file), file));
		let mut originals: Vec<Option<u32>> = (0..index.file_count()).map(Some).collect();
		for file in compared {
			originals[file as usize] = None;
		}
		Ok(Plan {
			index,
			order,
			next: 0,
			originals,
			copies: HashMap::new(),
			stored: Vec::new(),
			block_first: Vec::new(),
			shared_is_open: false,
			released: 0,
		})
	}

	/// The position of every file in the order of storage.
	pub fn ranks(&self) -> Vec<u32> {
		let mut ranks = vec![0; self.order.len()];
		for (rank, &file) in (0..).zip(&self.order) {
			ranks[file as usize] = rank;
		}
		ranks
	}

	/// The files in the order of storage, each with its size.
	pub fn sizes(&self) -> Vec<(u32, u64)> {
		let size = |&file: &u32| (file, self.index.lengths[file as usize]);
		self.order.iter().map(size).collect()
	}

	/// The most blocks the files may take.
	pub fn most_blocks(&self) -> usize {
		let index = &self.index;
		let blocks_of = |file| match index.is_chunked(file) {
			true => index.chunk_count(file) as usize,
			false => 1,
		};
		(0..index.file_count()).map(blocks_of).sum()
	}

	/// The size the largest block of the files may take.
	pub fn largest_block(&self) -> usize {
		let index = &self.index;
		let (longest, shared_bytes) =
			(0..index.file_count()).fold((0, 0), |(longest, shared_bytes), file| {
				let len = index.lengths[file as usize];
				match index.is_chunked(file) {
					true => (longest.max(len), shared_bytes),
					false => (longest, shared_bytes + len),
				}
			});
		let largest = longest
			.min(u64::from(index.chunk_len))
			.max(shared_bytes.min(u64::from(index.shared_limit)));
		largest as usize
	}

	/// Takes in the verdicts on the compared files of one length; tells which of
	/// them are copies of another file.
	pub fn take_in(&mut self, verdicts: &[Verdict]) -> Compared {
		let len = verdicts
			.first()
			.map_or(0, |first| self.index.lengths[first.file as usize]);
		let mut copies = 0;
		for &Verdict { file, original } in verdicts {
			self.originals[file as usize] = Some(original);
			if original != file {
				copies += 1;
				self.copies.entry(original).or_default().push(file);
			}
		}
		Compared {
			copies,
			copy_bytes: copies * len,
			most_copy_bytes: (verdicts.len() as u64).saturating_sub(1) * len,
		}
	}

	/// Places the files up to the first whose original is not known; hands out the
	/// blocks that no file placed later can join.
	pub fn advance(&mut self) -> Vec<PlannedBlock> {
		while let Some(&file) = self.order.get(self.next) {
			let Some(original) = self.originals[file as usize] else {
				break;
			};
			self.next += 1;
			if original == file {
				self.place(file);
			}
		}
		let open = u32::from(self.next < self.order.len() && self.shared_is_open);
		let complete = self.index.block_count() - open;
		let blocks = (self.released..complete)
			.map(|block| self.planned(block))
			.collect();
		self.released = complete;
		blocks
	}

	/// The index of the archive, every copy stored with its original; none when
	/// comparing ended, as on cancelling, before every file was placed.
	pub fn into_index(self) -> Option<Index> {
		let mut index = self.index;
		for (file, original) in self.originals.iter().enumerate() {
			let original = (*original)? as usize;
			index.file_block[file] = index.file_block[original];
			index.file_offset[file] = index.file_offset[original];
		}
		Some(index)
	}

	fn place(&mut self, file: u32) {
		let position = self.stored.len() as u32;
		self.stored.push(file);
		if self.index.is_chunked(file) {
			self.place_in_own_blocks(position, file);
		} else {
			self.place_in_shared_block(position, file);
		}
	}

	fn place_in_own_blocks(&mut self, position: u32, file: u32) {
		self.index.file_block[file as usize] = self.index.block_count();
		let mut remaining = self.index.lengths[file as usize];
		while remaining > 0 {
			let len = remaining.min(u64::from(self.index.chunk_len));
			self.push_block(position, len as u32);
			remaining -= len;
		}
		self.shared_is_open = false;
	}

	fn place_in_shared_block(&mut self, position: u32, file: u32) {
		let size = self.index.lengths[file as usize] as u32;
		let filled = self.index.block_raw.last().copied().unwrap_or(0);
		if !self.shared_is_open || filled + size > self.index.shared_limit {
			self.push_block(position, 0);
			self.shared_is_open = true;
		}
		let block = self.index.block_count() - 1;
		self.index.file_block[file as usize] = block;
		self.index.file_offset[file as usize] = self.index.block_raw[block as usize];
		self.index.block_raw[block as usize] += size;
	}

	/// Plans a block; where it lands in the archive is known only after packing.
	fn push_block(&mut self, first: u32, raw_len: u32) {
		self.index.block_raw.push(raw_len);
		self.block_first.push(first);
	}

	/// A block as packing reads it.
	fn planned(&self, block: u32) -> PlannedBlock {
		let index = &self.index;
		let first_file = self.first_file(block);
		let raw_len = index.block_raw[block as usize];
		let piece = |file: u32, position, offset, len| Piece {
			file,
			copies: self.copies.get(&file).cloned().unwrap_or_default(),
			position,
			offset,
			len,
		};
		let pieces = if index.is_chunked(first_file) {
			let chunk = block - index.file_block[first_file as usize];
			let position = u64::from(chunk) * u64::from(index.chunk_len);
			vec![piece(first_file, position, 0, raw_len)]
		} else {
			let len = |file: u32| index.lengths[file as usize] as u32;
			let offset = |file: u32| index.file_offset[file as usize];
			self.shared_files(block)
				.iter()
				.map(|&file| piece(file, 0, offset(file), len(file)))
				.collect()
		};
		PlannedBlock {
			number: block,
			raw_len,
			files_ending: self.files_ending_in(block),
			pieces,
		}
	}

	/// The file whose data begins the block.
	fn first_file(&self, block: u32) -> u32 {
		self.stored[self.block_first[block as usize] as usize]
	}

	/// The files stored in a shared block.
	fn shared_files(&self, block: u32) -> &[u32] {
		let first = self.block_first[block as usize] as usize;
		let end = match self.block_first.get(block as usize + 1) {
			Some(&next) => next as usize,
			None => self.stored.len(),
		};
		&self.stored[first..end]
	}

	/// How many files are complete once the block has been packed.
	fn files_ending_in(&self, block: u32) -> u64 {
		if self.index.is_chunked(self.first_file(block)) {
			let first = self.block_first[block as usize];
			u64::from(self.block_first.get(block as usize + 1) != Some(&first))
		} else {
			self.shared_files(block).len() as u64
		}
	}
}

/// An index of the scanned files and directories in which no file has its data yet.
fn describe(scan: &Scan, blocks: BlockSizes) -> Result<Index, Error> {
	let mut index = Index::new(blocks.small, blocks.large);
	for directory in scan.directories() {
		index.directories.push(&directory.path, directory.stamp)?;
	}
	index.push_paths(scan.files().iter().map(SourceFile::path))?;
	for source in scan.files() {
		index.lengths.push(source.size());
		index.stamps.push(source.stamp);
	}
	for link in scan.links() {
		index
			.links
			.push(&link.path, link.kind, &link.target, link.is_inside)?;
	}
	index.file_block = vec![NO_BLOCK; scan.files().len()];
	index.file_offset = vec![0; scan.files().len()];
	Ok(index)
}

/// What the stored files are ordered by: the files with blocks of their own come
/// first, so that they do not cut the shared blocks of their type short; then the
/// extension and the name. Files with the same key follow in the order of their
/// numbers, which is the order of their paths and far cheaper to compare.
fn storage_key(index: &Index, file: u32) -> (bool, &str, &str) {
	let name = index.path(file).name();
	let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
	(!index.is_chunked(file), extension, name)
}

use crate::error::Error;
use crate::format::{Index, NO_BLOCK};
use crate::pack::BlockSizes;
use crate::scan::Scan;

/// Where the data of every scanned file goes in the archive.
pub(crate) struct Layout {
	pub index: Index,
	/// The files in the order in which their data is stored.
	stored: Vec<u32>,
	/// For every block, the position in `stored` of the first file it holds.
	block_first: Vec<u32>,
}

impl Layout {
	/// The file whose data begins the block.
	pub fn first_file(&self, block: u32) -> u32 {
		self.stored[self.block_first[block as usize] as usize]
	}

	/// The files stored in a shared block.
	pub fn shared_files(&self, block: u32) -> &[u32] {
		let first = self.block_first[block as usize] as usize;
		let end = match self.block_first.get(block as usize + 1) {
			Some(&next) => next as usize,
			None => self.stored.len(),
		};
		&self.stored[first..end]
	}

	/// How many files are complete once the block has been packed.
	pub fn files_ending_in(&self, block: u32) -> u64 {
		if self.index.is_chunked(self.first_file(block)) {
			let first = self.block_first[block as usize];
			u64::from(self.block_first.get(block as usize + 1) != Some(&first))
		} else {
			self.shared_files(block).len() as u64
		}
	}
}

/// Assigns every scanned file to blocks of the given sizes; `originals` names, for
/// every file, the file its data is stored with.
///
/// Files of one type, and among them files of one name, are stored next to each
/// other: similar data in one block compresses better than the mix of types that a
/// directory holds.
pub(crate) fn plan(scan: &Scan, blocks: BlockSizes, originals: &[u32]) -> Result<Layout, Error> {
	let index = describe(scan, blocks)?;
	let mut keyed: Vec<_> = (0..index.file_count())
		.filter(|&file| originals[file as usize] == file)
		.map(|file| (storage_key(&index, file), file))
		.collect();
	keyed.sort_unstable();
	let stored: Vec<u32> = keyed.into_iter().map(|(_, file)| file).collect();
	let mut planner = Planner {
		index,
		block_first: Vec::new(),
		shared_is_open: false,
	};
	for (position, &file) in stored.iter().enumerate() {
		planner.place(position as u32, file);
	}
	let mut index = planner.index;
	for (file, &original) in originals.iter().enumerate() {
		index.file_block[file] = index.file_block[original as usize];
		index.file_offset[file] = index.file_offset[original as usize];
	}
	Ok(Layout {
		index,
		stored,
		block_first: planner.block_first,
	})
}

/// An index of the scanned files and directories in which no file has its data yet.
fn describe(scan: &Scan, blocks: BlockSizes) -> Result<Index, Error> {
	let mut index = Index::new(blocks.small, blocks.large);
	for source in scan.files() {
		index.paths.push(source.path())?;
		index.lengths.push(source.size());
		index.modified.push(source.modified);
		index.attributes.push(source.attributes);
	}
	for directory in scan.empty_directories() {
		index.empty_directories.push(directory)?;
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
	let path = index.paths.get(file as usize);
	let name = path.rsplit_once('\\').map_or(path, |(_, name)| name);
	let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
	(!index.is_chunked(file), extension, name)
}

struct Planner {
	index: Index,
	block_first: Vec<u32>,
	/// Whether the last block is a shared one that may take more files.
	shared_is_open: bool,
}

impl Planner {
	/// Places the file that has the given position among the stored ones.
	fn place(&mut self, position: u32, file: u32) {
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
}

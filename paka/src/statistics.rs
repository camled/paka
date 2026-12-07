//! Figures about a whole archive.

use std::collections::HashSet;

use crate::format::{Index, NO_BLOCK, PathPool};

const SEPARATOR: char = '\\';

/// Figures about a whole archive, as [`crate::Archive::statistics`] gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statistics {
	/// Files listed in the archive, stored or not.
	pub files: u64,
	/// Directories, with or without files.
	pub directories: u64,
	/// Total size of the stored files.
	pub size: u64,
	/// Bytes the compressed blocks take.
	pub packed: u64,
	/// Number of compressed blocks.
	pub blocks: u32,
	/// Files that could not be read when packing, listed without their data.
	pub unstored: u64,
	/// Files stored as copies of an earlier file with the same contents.
	pub duplicates: u64,
	/// Total size of those copies, which the archive holds only once.
	pub duplicate_size: u64,
	/// Size of the archive file, index included.
	pub archive_size: u64,
}

/// `originals` names, for every file, the first file with the same data.
pub(crate) fn of(index: &Index, originals: &[u32], archive_size: u64) -> Statistics {
	let files = index.lengths.iter().zip(&index.file_block);
	let stored_lengths = files
		.filter(|&(_, &block)| block != NO_BLOCK)
		.map(|(&len, _)| len);
	let unstored = index.file_block.iter().filter(|&&block| block == NO_BLOCK);
	let (duplicates, duplicate_size) = (0..)
		.zip(originals)
		.filter(|&(file, &original)| original != file)
		.fold((0, 0), |(count, size), (file, _)| {
			(count + 1, size + index.lengths[file as usize])
		});
	Statistics {
		files: u64::from(index.file_count()),
		directories: directory_count(&index.paths, &index.empty_directories),
		size: stored_lengths.sum(),
		packed: index.block_packed.iter().copied().map(u64::from).sum(),
		blocks: index.block_count(),
		unstored: unstored.count() as u64,
		duplicates,
		duplicate_size,
		archive_size,
	}
}

/// The directories that hold the files and the empty directories, at any depth.
fn directory_count(files: &PathPool, empty_directories: &PathPool) -> u64 {
	let mut directories = HashSet::new();
	let parents = files.iter().filter_map(|path| path.rsplit_once(SEPARATOR));
	for parent in parents
		.map(|(parent, _)| parent)
		.chain(empty_directories.iter())
	{
		insert_with_ancestors(&mut directories, parent);
	}
	directories.len() as u64
}

/// Stops at the first directory already known, whose ancestors are known too.
fn insert_with_ancestors<'a>(directories: &mut HashSet<&'a str>, directory: &'a str) {
	let mut current = Some(directory);
	while let Some(directory) = current
		&& directories.insert(directory)
	{
		current = directory.rsplit_once(SEPARATOR).map(|(parent, _)| parent);
	}
}

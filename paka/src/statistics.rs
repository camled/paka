//! Figures about a whole archive.

use std::collections::HashSet;
use std::ops::RangeInclusive;

use crate::format::{Codec, Index, NO_BLOCK, PathPool};

const SEPARATOR: char = '\\';

/// Figures about a whole archive, as [`crate::Archive::statistics`] gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statistics {
	/// Files listed in the archive, stored or not.
	pub files: u64,
	/// Directories, with or without files.
	pub directories: u64,
	/// Links, which lead to a file or a directory.
	pub links: u64,
	/// Total size of the stored files.
	pub size: u64,
	/// Bytes the compressed blocks take.
	pub packed: u64,
	/// Number of compressed blocks.
	pub blocks: u32,
	/// The size of the largest block before compression; none without blocks.
	pub largest_block: u32,
	/// Files that could not be read when packing, listed without their data.
	pub unstored: u64,
	/// Files stored as copies of an earlier file with the same contents.
	pub duplicates: u64,
	/// Total size of those copies, which the archive holds only once.
	pub duplicate_size: u64,
	/// Size of the archive file, index included.
	pub archive_size: u64,
	/// The codecs the blocks are compressed with, in the order of their first block.
	pub codecs: Vec<CodecUse>,
	/// When the files were modified, from the earliest to the latest, in FILETIME
	/// units; `None` for an archive without files.
	pub modified: Option<RangeInclusive<u64>>,
	/// Whether the archive has sections a later version of Paka wrote, which this
	/// one skips.
	pub has_unknown_sections: bool,
}

/// How much of an archive a codec compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodecUse {
	pub codec: Codec,
	/// The bytes of the files in its blocks.
	pub bytes: u64,
	/// The size of its blocks in the archive.
	pub packed_bytes: u64,
}

/// `originals` names, for every file, the first file with the same data.
pub(crate) fn of(index: &Index, originals: &[u32], archive_size: u64) -> Statistics {
	let unstored = index.file_block.iter().filter(|&&block| block == NO_BLOCK);
	let (duplicates, duplicate_size) = (0..)
		.zip(originals)
		.filter(|&(file, &original)| original != file)
		.fold((0, 0), |(count, size), (file, _)| {
			(count + 1, size + index.lengths[file as usize])
		});
	Statistics {
		files: u64::from(index.file_count()),
		directories: directory_count(&index.paths, &index.directories.paths),
		links: index.links.len() as u64,
		size: index.stored_bytes(),
		packed: index.block_packed.iter().copied().map(u64::from).sum(),
		blocks: index.block_count(),
		largest_block: index.block_raw.iter().copied().max().unwrap_or(0),
		unstored: unstored.count() as u64,
		duplicates,
		duplicate_size,
		archive_size,
		codecs: codec_uses(index),
		modified: modified_range(&index.stamps.modified),
		has_unknown_sections: index.has_unknown_sections,
	}
}

fn modified_range(modified: &[u64]) -> Option<RangeInclusive<u64>> {
	let earliest = modified.iter().copied().min()?;
	let latest = modified.iter().copied().max()?;
	Some(earliest..=latest)
}

fn codec_uses(index: &Index) -> Vec<CodecUse> {
	let mut uses: Vec<CodecUse> = Vec::new();
	let blocks = index
		.block_codec
		.iter()
		.zip(&index.block_raw)
		.zip(&index.block_packed);
	for ((&codec, &raw), &packed) in blocks {
		match uses.iter_mut().find(|used| used.codec == codec) {
			Some(used) => {
				used.bytes += u64::from(raw);
				used.packed_bytes += u64::from(packed);
			}
			None => uses.push(CodecUse {
				codec,
				bytes: u64::from(raw),
				packed_bytes: u64::from(packed),
			}),
		}
	}
	uses
}

/// The directories that hold the files and the directories stored, at any depth.
fn directory_count(files: &PathPool, stored: &PathPool) -> u64 {
	let mut directories = HashSet::new();
	let parents = files.iter().filter_map(|path| path.rsplit_once(SEPARATOR));
	for parent in parents.map(|(parent, _)| parent).chain(stored.iter()) {
		insert_with_ancestors(&mut directories, parent);
	}
	directories.len() as u64
}

/// Stops at the first directory already known, whose ancestors are known too.
pub(crate) fn insert_with_ancestors<'a>(directories: &mut HashSet<&'a str>, directory: &'a str) {
	let mut current = Some(directory);
	while let Some(directory) = current
		&& directories.insert(directory)
	{
		current = directory.rsplit_once(SEPARATOR).map(|(parent, _)| parent);
	}
}

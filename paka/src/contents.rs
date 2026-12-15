//! Reading single archived files piece by piece.

use std::sync::Arc;

use crate::archive::Archive;
use crate::block::{BlockLoader, SharedStores};
use crate::error::{Error, InvalidInput};
use crate::format::NO_BLOCK;

/// Reads the contents of archived files piece by piece, the way a stream is read.
/// The block read last is kept, so reading in turn the files that share a block
/// decompresses it once.
pub struct ContentReader {
	archive: Arc<Archive>,
	loader: BlockLoader,
	/// The block the loader holds.
	loaded: Option<u32>,
}

/// Where a piece of a file's contents lies.
struct Piece {
	block: u32,
	/// Position in the block's data.
	start: usize,
	/// Bytes of the file from there to the end of the block.
	len: usize,
}

impl ContentReader {
	/// A reader of the files of the archive; it reads nothing yet.
	pub fn new(archive: Arc<Archive>) -> Result<Self, Error> {
		Ok(ContentReader {
			archive,
			loader: BlockLoader::new()?,
			loaded: None,
		})
	}

	/// Copies the contents of a file from `position` on into `target`, as far as
	/// one block reaches. Returns how many bytes were copied: none at the end of
	/// the file.
	///
	/// # Panics
	///
	/// If `file` is not below [`Archive::file_count`].
	pub fn read(&mut self, file: u32, position: u64, target: &mut [u8]) -> Result<usize, Error> {
		let Some(piece) = self.piece(file, position)? else {
			return Ok(0);
		};
		if self.loaded != Some(piece.block) {
			self.loaded = None;
			self.loader
				.load(&self.archive, &SharedStores::default(), piece.block)?;
			self.loaded = Some(piece.block);
		}
		let len = piece.len.min(target.len());
		target[..len].copy_from_slice(&self.loader.raw()[piece.start..piece.start + len]);
		Ok(len)
	}

	/// The piece of the file that begins at the position; `None` past its end.
	fn piece(&self, file: u32, position: u64) -> Result<Option<Piece>, Error> {
		let index = &self.archive.index;
		let remaining = index.lengths[file as usize].saturating_sub(position);
		if remaining == 0 {
			return Ok(None);
		}
		let first_block = index.file_block[file as usize];
		if first_block == NO_BLOCK {
			let path = index.path(file).to_string();
			return Err(Error::Invalid(InvalidInput::NoData(path)));
		}
		let piece = if index.is_chunked(file) {
			let chunk_len = u64::from(index.chunk_len);
			let start = position % chunk_len;
			Piece {
				block: first_block + (position / chunk_len) as u32,
				start: start as usize,
				len: remaining.min(chunk_len - start) as usize,
			}
		} else {
			Piece {
				block: first_block,
				start: index.file_offset[file as usize] as usize + position as usize,
				len: remaining as usize,
			}
		};
		Ok(Some(piece))
	}
}

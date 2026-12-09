//! Reading the blocks of an archive.

use std::io;
use std::time::{Duration, Instant};

use crate::archive::Archive;
use crate::codec::Decoder;
use crate::error::{Error, IoAction};
use crate::positional::read_exact_at;

/// A decoder and the buffers of one block, reused from block to block.
pub(crate) struct BlockLoader {
	decoder: Decoder,
	packed: Vec<u8>,
	/// Grows to the largest block loaded; the loaded one takes its first `raw_len`
	/// bytes.
	raw: Vec<u8>,
	raw_len: usize,
}

/// How long loading a block took.
pub(crate) struct LoadTimes {
	pub read: Duration,
	pub decompression: Duration,
}

impl BlockLoader {
	pub fn new() -> Result<Self, Error> {
		Ok(BlockLoader {
			decoder: Decoder::new()?,
			packed: Vec::new(),
			raw: Vec::new(),
			raw_len: 0,
		})
	}

	/// Reads a block from the archive and decompresses it; [`BlockLoader::raw`]
	/// then holds its data.
	pub fn load(&mut self, archive: &Archive, block: u32) -> Result<LoadTimes, Error> {
		let index = &archive.index;
		let packed = sized(&mut self.packed, index.block_packed[block as usize])?;
		let raw = sized(&mut self.raw, index.block_raw[block as usize])?;
		let read_started = Instant::now();
		read_exact_at(&archive.file, index.block_position[block as usize], packed)
			.map_err(|error| Error::io(IoAction::ReadArchive, error))?;
		let decompress_started = Instant::now();
		let codec = index.block_codec[block as usize];
		let decompressed = self.decoder.decode(codec, packed, raw);
		if decompressed.ok() != Some(raw.len()) {
			return Err(Error::Corrupt(format!("block {block} is damaged")));
		}
		self.raw_len = raw.len();
		Ok(LoadTimes {
			read: decompress_started - read_started,
			decompression: decompress_started.elapsed(),
		})
	}

	/// The data of the block loaded last.
	pub fn raw(&self) -> &[u8] {
		&self.raw[..self.raw_len]
	}
}

/// The first `len` bytes of a buffer, which grows to hold them. The buffers follow
/// the blocks that a thread meets, so extracting a small file takes little memory
/// whatever else the archive holds.
fn sized(buffer: &mut Vec<u8>, len: u32) -> Result<&mut [u8], Error> {
	let len = len as usize;
	if let Some(missing) = len.checked_sub(buffer.len()) {
		let out_of_memory =
			|_| Error::io(IoAction::ExtractBlock, io::ErrorKind::OutOfMemory.into());
		buffer.try_reserve_exact(missing).map_err(out_of_memory)?;
		buffer.resize(len, 0);
	}
	Ok(&mut buffer[..len])
}

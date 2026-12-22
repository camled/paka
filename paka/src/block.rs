//! Reading the blocks of an archive.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::archive::Archive;
use crate::codec::{Decoder, decoding_memory};
use crate::encryption::Purpose;
use crate::error::{Error, IoAction};
use crate::format::{Index, Repeat};
use crate::positional::read_exact_at;

const POISONED: &str = "an extracting thread panicked while holding the data of a block";

/// A decoder and the buffers of one block, reused from block to block.
pub(crate) struct BlockLoader {
	decoding: Decoding,
	/// Grows to the largest block loaded; the loaded one takes its first `raw_len`
	/// bytes.
	raw: Vec<u8>,
	raw_len: usize,
}

/// A decoder with the buffers it reads from and decompresses into.
struct Decoding {
	decoder: Decoder,
	packed: Vec<u8>,
	/// What a block stores itself, when other blocks store parts of its data.
	stored: Vec<u8>,
}

/// How long loading a block took.
#[derive(Default)]
pub(crate) struct LoadTimes {
	pub read: Duration,
	pub decompression: Duration,
}

/// What the loads of a set of blocks share: the data that blocks store themselves
/// and that several of the loads need, decompressed once and kept until the last of
/// them, as far as the memory given to it reaches.
#[derive(Default)]
pub(crate) struct SharedStores {
	stores: HashMap<u32, SharedStore>,
	kept_bytes: AtomicU64,
	most_kept_bytes: u64,
}

struct SharedStore {
	uses_left: AtomicU32,
	data: Mutex<Option<Arc<Vec<u8>>>>,
}

/// What a block stores itself, decompressed: kept for other loads, or in the
/// loader's own buffer.
enum Stored<'a> {
	Shared(Arc<Vec<u8>>),
	Own(&'a [u8]),
}

impl BlockLoader {
	pub fn new() -> Result<Self, Error> {
		Ok(BlockLoader {
			decoding: Decoding {
				decoder: Decoder::new()?,
				packed: Vec::new(),
				stored: Vec::new(),
			},
			raw: Vec::new(),
			raw_len: 0,
		})
	}

	/// Reads a block from the archive and decompresses it, with the parts of it that
	/// other blocks store; [`BlockLoader::raw`] then holds its data.
	pub fn load(
		&mut self,
		archive: &Archive,
		shared: &SharedStores,
		block: u32,
	) -> Result<LoadTimes, Error> {
		let index = &archive.index;
		let raw = sized(&mut self.raw, index.block_raw[block as usize])?;
		self.raw_len = raw.len();
		let repeats = index.repeats.of(block);
		let mut times = LoadTimes::default();
		if repeats.is_empty() && !shared.keeps(block) {
			self.decoding.decode(archive, block, raw, &mut times)?;
			return Ok(times);
		}
		let stored = self.decoding.stored(archive, shared, block, &mut times)?;
		spread(stored.bytes(), repeats, raw);
		for source in sources(index, block) {
			let stored = self.decoding.stored(archive, shared, source, &mut times)?;
			for repeat in repeats.iter().filter(|repeat| repeat.source == source) {
				let from = repeat.source_offset as usize;
				let to = repeat.position as usize;
				let len = repeat.len as usize;
				raw[to..to + len].copy_from_slice(&stored.bytes()[from..from + len]);
			}
		}
		Ok(times)
	}

	/// The data of the block loaded last.
	pub fn raw(&self) -> &[u8] {
		&self.raw[..self.raw_len]
	}
}

impl Decoding {
	/// What the block stores itself: kept for the loads that share it, or else
	/// decompressed into the own buffer.
	fn stored<'a>(
		&'a mut self,
		archive: &Archive,
		shared: &SharedStores,
		block: u32,
		times: &mut LoadTimes,
	) -> Result<Stored<'a>, Error> {
		let len = stored_len(&archive.index, block);
		let decode = |out: &mut [u8]| self.decode(archive, block, out, times);
		if let Some(data) = shared.take(block, len, decode)? {
			return Ok(Stored::Shared(data));
		}
		let mut own = std::mem::take(&mut self.stored);
		let decoded = sized(&mut own, len).and_then(|out| self.decode(archive, block, out, times));
		self.stored = own;
		decoded?;
		Ok(Stored::Own(&self.stored[..len as usize]))
	}

	/// Reads the block from the archive, decrypts it if the archive is encrypted, and
	/// decompresses what it stores into `out`, which is as long as that.
	fn decode(
		&mut self,
		archive: &Archive,
		block: u32,
		out: &mut [u8],
		times: &mut LoadTimes,
	) -> Result<(), Error> {
		let index = &archive.index;
		let packed = sized(&mut self.packed, index.block_packed[block as usize])?;
		let read_started = Instant::now();
		read_exact_at(&archive.file, index.block_position[block as usize], packed)
			.map_err(|error| Error::io(IoAction::ReadArchive, error))?;
		let decompress_started = Instant::now();
		let damaged = || Error::Corrupt(format!("block {block} is damaged"));
		if let Some(key) = &archive.key
			&& !key.decrypt(Purpose::Block, index.block_seal[block as usize], packed)?
		{
			return Err(damaged());
		}
		let codec = index.block_codec[block as usize];
		if self.decoder.decode(codec, packed, out).ok() != Some(out.len()) {
			return Err(damaged());
		}
		times.read += decompress_started - read_started;
		times.decompression += decompress_started.elapsed();
		Ok(())
	}
}

impl Stored<'_> {
	fn bytes(&self) -> &[u8] {
		match self {
			Stored::Shared(data) => data,
			Stored::Own(data) => data,
		}
	}
}

impl SharedStores {
	/// Shares what the given blocks need of one another among their loads, keeping
	/// at most `most_kept_bytes` of it at a time.
	pub fn new(
		index: &Index,
		blocks: impl Iterator<Item = u32> + Clone,
		most_kept_bytes: u64,
	) -> Self {
		let mut needs: HashMap<u32, u32> = HashMap::new();
		for block in blocks.clone() {
			for source in sources(index, block) {
				*needs.entry(source).or_default() += 1;
			}
		}
		for block in blocks {
			if let Some(uses) = needs.get_mut(&block) {
				*uses += 1;
			}
		}
		let stores = needs
			.into_iter()
			.filter(|&(_, uses)| uses > 1)
			.map(|(block, uses)| {
				let store = SharedStore {
					uses_left: AtomicU32::new(uses),
					data: Mutex::default(),
				};
				(block, store)
			})
			.collect();
		SharedStores {
			stores,
			kept_bytes: AtomicU64::new(0),
			most_kept_bytes,
		}
	}

	fn keeps(&self, block: u32) -> bool {
		self.stores.contains_key(&block)
	}

	/// The `len` bytes the block stores itself, for one of the loads that share them:
	/// decompressed by `decode` for the first of them, and let go after the last.
	/// `None` when the loads do not share them, or the memory for them is taken.
	fn take(
		&self,
		block: u32,
		len: u32,
		decode: impl FnOnce(&mut [u8]) -> Result<(), Error>,
	) -> Result<Option<Arc<Vec<u8>>>, Error> {
		let Some(store) = self.stores.get(&block) else {
			return Ok(None);
		};
		let mut data = store.data.lock().expect(POISONED);
		if data.is_none() && self.reserve(u64::from(len)) {
			let mut kept = Vec::new();
			decode(sized(&mut kept, len)?)?;
			*data = Some(Arc::new(kept));
		}
		let taken = data.clone();
		if store.uses_left.fetch_sub(1, Relaxed) == 1
			&& let Some(kept) = data.take()
		{
			self.kept_bytes.fetch_sub(kept.len() as u64, Relaxed);
		}
		Ok(taken)
	}

	/// Whether `bytes` more may be kept; they count as kept if so.
	fn reserve(&self, bytes: u64) -> bool {
		let kept = self.kept_bytes.fetch_add(bytes, Relaxed) + bytes;
		if kept > self.most_kept_bytes {
			self.kept_bytes.fetch_sub(bytes, Relaxed);
			return false;
		}
		true
	}
}

/// The memory loading the block takes: its data, and what the blocks it is read
/// from take compressed, decompressed and in their decoder.
pub(crate) fn loading_memory(index: &Index, block: u32) -> u64 {
	let repeats = index.repeats.of(block);
	let read = std::iter::once(block).chain(repeats.iter().map(|repeat| repeat.source));
	let decoding = |block: u32| {
		let stored = stored_len(index, block) as usize;
		u64::from(index.block_packed[block as usize])
			+ decoding_memory(index.block_codec[block as usize], stored)
	};
	let stored = match repeats.is_empty() {
		true => 0,
		false => read
			.clone()
			.map(|block| u64::from(stored_len(index, block)))
			.max()
			.unwrap_or(0),
	};
	u64::from(index.block_raw[block as usize]) + read.map(decoding).max().unwrap_or(0) + stored
}

/// The blocks that store parts of the block's data, each once.
fn sources(index: &Index, block: u32) -> Vec<u32> {
	let mut sources: Vec<u32> = index
		.repeats
		.of(block)
		.iter()
		.map(|repeat| repeat.source)
		.collect();
	sources.sort_unstable();
	sources.dedup();
	sources
}

/// The bytes the block stores itself.
fn stored_len(index: &Index, block: u32) -> u32 {
	index.block_raw[block as usize] - index.repeats.len_in(block)
}

/// Puts what a block stores itself in the places of its data that the repeats,
/// which come in the order of their positions, leave free.
fn spread(stored: &[u8], repeats: &[Repeat], raw: &mut [u8]) {
	let (mut taken, mut at) = (0, 0);
	for repeat in repeats {
		let gap = repeat.position as usize - at;
		raw[at..at + gap].copy_from_slice(&stored[taken..taken + gap]);
		taken += gap;
		at = (repeat.position + repeat.len) as usize;
	}
	raw[at..].copy_from_slice(&stored[taken..]);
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

#[cfg(test)]
mod tests {
	use std::cell::Cell;

	use super::*;
	use crate::format::Repeats;

	/// Blocks 1 and 2 both take a part of block 0.
	fn index_with_two_takers() -> Index {
		let mut index = Index::new(1 << 20, 4 << 20);
		index.block_raw = vec![100; 3];
		let repeat = |block| Repeat {
			block,
			position: 0,
			len: 10,
			source: 0,
			source_offset: 0,
		};
		index.repeats = Repeats::new(vec![repeat(1), repeat(2)]);
		index
	}

	fn take_counting(shared: &SharedStores, decoded: &Cell<u32>) -> bool {
		let decode = |_: &mut [u8]| {
			decoded.set(decoded.get() + 1);
			Ok(())
		};
		shared.take(0, 100, decode).unwrap().is_some()
	}

	#[test]
	fn a_block_that_several_loads_take_parts_of_is_decompressed_once() {
		let shared = SharedStores::new(&index_with_two_takers(), [1, 2].into_iter(), 1 << 20);
		let decoded = Cell::new(0);

		assert!(take_counting(&shared, &decoded));
		assert!(take_counting(&shared, &decoded));

		assert_eq!(decoded.get(), 1);
		assert_eq!(shared.kept_bytes.load(Relaxed), 0);
	}

	#[test]
	fn a_block_beyond_the_memory_given_is_not_kept() {
		let shared = SharedStores::new(&index_with_two_takers(), [1, 2].into_iter(), 99);
		let decoded = Cell::new(0);

		assert!(!take_counting(&shared, &decoded));
		assert_eq!(decoded.get(), 0);
	}

	#[test]
	fn a_block_only_one_load_takes_parts_of_is_not_kept() {
		let shared = SharedStores::new(&index_with_two_takers(), [1].into_iter(), 1 << 20);

		assert!(!shared.keeps(0));
	}
}

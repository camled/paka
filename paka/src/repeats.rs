//! Finding the parts of blocks that another block of the archive stores already,
//! wherever the two lie: the compression of a block sees only the block, and only
//! as far back as its window reaches.
//!
//! Blocks are cut into pieces where their contents say, so that the same bytes are
//! cut the same way wherever they lie in a file. A piece that another block stored
//! first is taken out of the block, which the index records as a [`Repeat`].

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use crate::format::Repeat;

/// No piece is shorter, but the last of a block.
const SHORTEST_PIECE: usize = 2 << 10;
/// No piece is longer: data without boundaries, such as a run of zeros, is cut so.
pub(crate) const LONGEST_PIECE: usize = 64 << 10;
/// A piece ends where the rolling hash has this many high bits clear, about once
/// in 16 KiB.
const BOUNDARY_BITS: u32 = 14;
/// The most pieces remembered, about 64 GiB of data, so that the memory they take
/// stays within some hundred megabytes; later pieces are found among them but not
/// remembered.
const MOST_PIECES: usize = 1 << 22;
/// A block takes pieces from another only if they make at least the part of its
/// data this divides it into, since extracting it decompresses that block whole:
/// scattered pieces of many blocks cost more decompression than they save.
const SOURCE_SHARE_DIVISOR: usize = 256;
const POISONED: &str = "a packing thread panicked while holding the pieces";

/// The values the rolling hash adds for every byte: a fixed table, so that
/// archives come out the same from run to run.
const GEAR: [u64; 256] = gear();

/// The pieces stored so far, by their contents, as the packing threads find them.
#[derive(Default)]
pub(crate) struct RepeatFinder {
	pieces: Mutex<HashMap<PieceKey, Place>>,
}

/// Where a block stores a piece among what it stores itself.
#[derive(Clone, Copy)]
struct Place {
	block: u32,
	offset: u32,
}

impl RepeatFinder {
	/// Takes out of the data of the block the pieces that another block stores, if
	/// that block stores enough of them, moving what is left to the front of `data`;
	/// tells where the pieces taken out lie. A piece it stores itself is remembered
	/// for the blocks after.
	pub fn take_out(&self, block: u32, data: &mut [u8]) -> Vec<Repeat> {
		let pieces = pieces(data);
		let mut repeats: Vec<Repeat> = Vec::new();
		let mut kept = 0;
		{
			let mut known = self.pieces.lock().expect(POISONED);
			let sources = worthwhile_sources(&known, block, &pieces);
			for &(range, key) in &pieces {
				let len = (range.1 - range.0) as u32;
				match known.get(&key) {
					Some(place) if sources.contains(&place.block) => {
						add(
							&mut repeats,
							Repeat {
								block,
								position: range.0 as u32,
								len,
								source: place.block,
								source_offset: place.offset,
							},
						);
					}
					found => {
						if found.is_none() && known.len() < MOST_PIECES {
							known.insert(
								key,
								Place {
									block,
									offset: kept,
								},
							);
						}
						kept += len;
					}
				}
			}
		}
		if !repeats.is_empty() {
			keep_stored(data, &repeats);
		}
		repeats
	}
}

/// The other blocks that store enough of the pieces of the block to take them from.
fn worthwhile_sources(
	known: &HashMap<PieceKey, Place>,
	block: u32,
	pieces: &[((usize, usize), PieceKey)],
) -> HashSet<u32> {
	let block_len = pieces.last().map_or(0, |&((_, end), _)| end);
	let mut given: HashMap<u32, usize> = HashMap::new();
	for &((start, end), key) in pieces {
		if let Some(place) = known.get(&key)
			&& place.block != block
		{
			*given.entry(place.block).or_default() += end - start;
		}
	}
	given
		.into_iter()
		.filter(|&(_, len)| len * SOURCE_SHARE_DIVISOR >= block_len)
		.map(|(source, _)| source)
		.collect()
}

/// Appends a repeat, joining it to the last one when it continues it.
fn add(repeats: &mut Vec<Repeat>, repeat: Repeat) {
	match repeats.last_mut() {
		Some(last)
			if last.position + last.len == repeat.position
				&& last.source == repeat.source
				&& last.source_offset + last.len == repeat.source_offset =>
		{
			last.len += repeat.len;
		}
		_ => repeats.push(repeat),
	}
}

/// Moves the data around the repeats, which come in the order of their positions,
/// to the front, in its order.
fn keep_stored(data: &mut [u8], repeats: &[Repeat]) {
	let (mut kept, mut at) = (0, 0);
	for repeat in repeats {
		let position = repeat.position as usize;
		data.copy_within(at..position, kept);
		kept += position - at;
		at = position + repeat.len as usize;
	}
	data.copy_within(at.., kept);
}

/// What tells a piece by its contents: the start of their hash.
pub(crate) type PieceKey = [u8; 16];

/// The keys of the pieces of the data, in their order.
pub(crate) fn piece_keys(data: &[u8]) -> Vec<PieceKey> {
	pieces(data).into_iter().map(|(_, key)| key).collect()
}

/// The pieces at the start of the data that stay as they are whatever follows it:
/// where they end, and their keys. What is left is shorter than [`LONGEST_PIECE`].
pub(crate) fn finished_pieces(data: &[u8]) -> (usize, Vec<PieceKey>) {
	let mut keys = Vec::with_capacity(data.len() >> BOUNDARY_BITS);
	let mut end = 0;
	while data.len() - end >= LONGEST_PIECE {
		let (len, key) = first_piece(&data[end..]);
		keys.push(key);
		end += len;
	}
	(end, keys)
}

/// The pieces of the data, each as its range and the key of its contents.
fn pieces(data: &[u8]) -> Vec<((usize, usize), PieceKey)> {
	let mut pieces = Vec::with_capacity((data.len() >> BOUNDARY_BITS) + 1);
	let mut start = 0;
	while start < data.len() {
		let (len, key) = first_piece(&data[start..]);
		pieces.push(((start, start + len), key));
		start += len;
	}
	pieces
}

/// The length of the piece the data begins with and the key of its contents.
fn first_piece(data: &[u8]) -> (usize, PieceKey) {
	let len = piece_len(data);
	let key = blake3::hash(&data[..len]).as_bytes()[..16]
		.try_into()
		.expect("a hash has 32 bytes");
	(len, key)
}

/// The length of the piece the data begins with.
fn piece_len(data: &[u8]) -> usize {
	if data.len() <= SHORTEST_PIECE {
		return data.len();
	}
	let end = data.len().min(LONGEST_PIECE);
	let mut hash = 0_u64;
	for (at, &byte) in data[..end].iter().enumerate().skip(SHORTEST_PIECE) {
		hash = (hash << 1).wrapping_add(GEAR[byte as usize]);
		if hash >> (64 - BOUNDARY_BITS) == 0 {
			return at + 1;
		}
	}
	end
}

/// Random-looking values made by SplitMix64 from fixed seeds.
const fn gear() -> [u64; 256] {
	let mut table = [0; 256];
	let mut state = 0x9E37_79B9_7F4A_7C15_u64;
	let mut at = 0;
	while at < 256 {
		state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
		let mut mixed = state;
		mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
		mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
		table[at] = mixed ^ (mixed >> 31);
		at += 1;
	}
	table
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Data that does not repeat itself, made by a simple generator.
	fn noise(len: usize, seed: u64) -> Vec<u8> {
		let mut state = seed;
		(0..len)
			.map(|_| {
				state = state
					.wrapping_mul(6_364_136_223_846_793_005)
					.wrapping_add(1);
				(state >> 56) as u8
			})
			.collect()
	}

	#[test]
	fn a_block_with_the_data_of_an_earlier_one_stores_none_of_it() {
		let finder = RepeatFinder::default();
		let data = noise(1 << 20, 1);
		let mut first = data.clone();
		assert!(finder.take_out(0, &mut first).is_empty());
		let mut second = data.clone();
		let repeats = finder.take_out(1, &mut second);
		let taken: u32 = repeats.iter().map(|repeat| repeat.len).sum();
		assert_eq!(taken as usize, data.len());
		assert!(repeats.iter().all(|repeat| repeat.source == 0));
	}

	#[test]
	fn data_moved_within_a_file_is_found_past_the_pieces_it_shifts() {
		let finder = RepeatFinder::default();
		let data = noise(1 << 20, 2);
		finder.take_out(0, &mut data.clone());
		let mut shifted = [noise(1000, 3), data.clone()].concat();
		let repeats = finder.take_out(1, &mut shifted);
		let taken: usize = repeats.iter().map(|repeat| repeat.len as usize).sum();
		assert!(taken > data.len() - 2 * LONGEST_PIECE, "taken {taken}");
	}

	#[test]
	fn what_a_block_stores_comes_first_in_its_order() {
		let finder = RepeatFinder::default();
		let shared = noise(256 << 10, 4);
		finder.take_out(0, &mut shared.clone());
		let (head, tail) = (noise(100 << 10, 5), noise(100 << 10, 6));
		let mut data = [head.clone(), shared, tail.clone()].concat();
		let repeats = finder.take_out(1, &mut data);
		let taken: usize = repeats.iter().map(|repeat| repeat.len as usize).sum();
		let stored = &data[..data.len() - taken];
		assert!(stored.starts_with(&head[..head.len() - LONGEST_PIECE]));
		assert!(stored.ends_with(&tail[LONGEST_PIECE..]));
	}

	#[test]
	fn a_block_keeps_the_pieces_of_a_block_that_gives_it_too_little() {
		let finder = RepeatFinder::default();
		let source = noise(1 << 20, 8);
		finder.take_out(0, &mut source.clone());
		let mut data = [source[..64 << 10].to_vec(), noise(16 << 20, 9)].concat();
		assert!(finder.take_out(1, &mut data).is_empty());
	}

	#[test]
	fn a_piece_repeated_within_its_block_stays_there() {
		let finder = RepeatFinder::default();
		let piece = noise(256 << 10, 7);
		let mut data = [piece.clone(), piece].concat();
		assert!(finder.take_out(0, &mut data).is_empty());
	}
}

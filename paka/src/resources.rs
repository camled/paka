//! What packing takes from the computer: memory, and blocks sized to the threads.

use crate::error::Error;
use crate::win32;

/// Blocks no smaller than this: below it the codecs lose much of what they find.
const SMALLEST_AUTO_BLOCK: u64 = 4 << 20;
/// Blocks no larger than this: a larger one gains little, takes long to extract a
/// single file from, and takes the codecs much memory.
const LARGEST_AUTO_BLOCK: u64 = 64 << 20;
/// How many blocks each thread gets at least, so that the threads finish together.
const BLOCKS_PER_THREAD: u64 = 4;

/// The memory packing may take: half of what is available, the other half is left
/// to the system and the other programs.
pub(crate) fn memory_budget() -> Result<u64, Error> {
	let available = win32::available_memory()
		.map_err(|error| Error::io("Cannot learn the available memory", error))?;
	Ok(available / 2)
}

/// How many threads taking `per_thread` bytes each fit in `budget`, at least one.
pub(crate) fn threads_fitting(budget: u64, per_thread: u64) -> usize {
	(budget / per_thread.max(1)).max(1) as usize
}

/// The block size for `total` bytes packed on `threads`: a power of two that gives
/// each thread several blocks, within 4 MiB and 64 MiB.
pub(crate) fn block_size_for(total: u64, threads: usize) -> u32 {
	let per_block = total / (BLOCKS_PER_THREAD * threads.max(1) as u64);
	let size = per_block.clamp(SMALLEST_AUTO_BLOCK, LARGEST_AUTO_BLOCK);
	// The largest power of two that does not exceed it.
	(1u64 << size.ilog2()) as u32
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn little_data_gets_the_smallest_blocks() {
		assert_eq!(block_size_for(1 << 20, 24), 4 << 20);
	}

	#[test]
	fn much_data_gets_the_largest_blocks() {
		assert_eq!(block_size_for(32 << 30, 24), 64 << 20);
	}

	#[test]
	fn the_block_size_gives_each_thread_several_blocks() {
		// 2 GiB on 24 threads: 21.3 MiB a block, rounded down to a power of two.
		assert_eq!(block_size_for(2 << 30, 24), 16 << 20);
	}

	#[test]
	fn at_least_one_thread_fits() {
		assert_eq!(threads_fitting(1 << 20, 1 << 30), 1);
		assert_eq!(threads_fitting(10 << 30, 1 << 30), 10);
	}
}

//! What packing takes from the computer: memory, and blocks sized to the threads.

use crate::error::{Error, IoAction};
use crate::win32;

/// Blocks no smaller than this: a smaller one misses the repeats that lie farther
/// apart, and saves a small archive a second at most.
const SMALLEST_AUTO_BLOCK: u64 = 64 << 20;
/// Blocks no larger than this: larger ones leave most threads without a block and
/// take several times longer to pack.
pub(crate) const LARGEST_AUTO_BLOCK: usize = 256 << 20;

/// The memory packing may take: four fifths of what is available, the rest is left
/// to the system and the other programs. What packing is counted to take is the
/// most it can, about twice what it does take.
fn memory_budget() -> Result<u64, Error> {
	let available =
		win32::available_memory().map_err(|error| Error::io(IoAction::LearnMemory, error))?;
	Ok(available / 5 * 4)
}

/// How many of the `threads` run within the memory budget when each takes
/// `per_worker` bytes.
pub(crate) fn workers_fitting(threads: usize, per_worker: u64) -> Result<usize, Error> {
	Ok(threads.min(threads_fitting(memory_budget()?, per_worker)))
}

/// How many threads taking `per_thread` bytes each fit in `budget`, at least one.
fn threads_fitting(budget: u64, per_thread: u64) -> usize {
	(budget / per_thread.max(1)).max(1) as usize
}

/// The block size for `total` bytes packed on `threads`: the power of two nearest
/// the size that gives each thread `blocks_per_thread` blocks, within 64 MiB and
/// 256 MiB.
pub(crate) fn block_size_for(total: u64, threads: usize, blocks_per_thread: u64) -> u32 {
	let per_block = total / (blocks_per_thread * threads.max(1) as u64);
	let size = per_block.clamp(SMALLEST_AUTO_BLOCK, LARGEST_AUTO_BLOCK as u64);
	// Nearest by ratio, not by difference: what a block gains and costs grows with
	// the ratio of its sizes.
	(1u64 << (size as f64).log2().round() as u32) as u32
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn little_data_gets_the_smallest_blocks() {
		assert_eq!(block_size_for(1 << 20, 24, 4), 64 << 20);
	}

	#[test]
	fn much_data_gets_the_largest_blocks() {
		assert_eq!(block_size_for(64 << 30, 24, 4), 256 << 20);
	}

	#[test]
	fn the_block_size_gives_each_thread_several_blocks() {
		// 10 GiB on 24 threads: 106.7 MiB a block, nearer 128 MiB than 64 MiB.
		assert_eq!(block_size_for(10 << 30, 24, 4), 128 << 20);
	}

	#[test]
	fn a_block_size_nearer_the_smaller_power_of_two_is_rounded_down() {
		// 8 GiB on 24 threads: 85.3 MiB a block, nearer 64 MiB than 128 MiB.
		assert_eq!(block_size_for(8 << 30, 24, 4), 64 << 20);
	}

	#[test]
	fn fewer_blocks_a_thread_make_the_blocks_larger() {
		// 8 GiB on 24 threads, two blocks each: 170.7 MiB, nearer 128 MiB.
		assert_eq!(block_size_for(8 << 30, 24, 2), 128 << 20);
	}

	#[test]
	fn at_least_one_thread_fits() {
		assert_eq!(threads_fitting(1 << 20, 1 << 30), 1);
		assert_eq!(threads_fitting(10 << 30, 1 << 30), 10);
	}
}

//! What packing takes from the computer: memory, and blocks sized to the threads.

use std::sync::{Condvar, Mutex};

use crate::error::{Error, IoAction};
use crate::win32;

/// Blocks no smaller than this: a smaller one misses the repeats that lie farther
/// apart, and saves a small archive a second at most.
const SMALLEST_AUTO_BLOCK: u64 = 64 << 20;
/// Blocks no larger than this: larger ones leave most threads without a block and
/// take several times longer to pack.
pub(crate) const LARGEST_AUTO_BLOCK: usize = 256 << 20;
const POISONED: &str = "a packing thread panicked while holding the memory of the codecs";

/// The memory packing may take: four fifths of what is available, the rest is left
/// to the system and the other programs. What packing is counted to take is the
/// most it can, about twice what it does take.
fn memory_budget() -> Result<u64, Error> {
	let available =
		win32::available_memory().map_err(|error| Error::io(IoAction::LearnMemory, error))?;
	Ok(available / 5 * 4)
}

/// How packing shares the memory budget.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MemoryPlan {
	/// The threads that run: fewer than asked when the buffers of more do not fit.
	pub workers: usize,
	/// What the buffers leave to the codecs of all the threads together.
	pub codec_memory: u64,
}

impl MemoryPlan {
	/// The plan for `threads` that keep `per_worker` bytes each for the whole run.
	pub(crate) fn for_threads(threads: usize, per_worker: u64) -> Result<Self, Error> {
		Ok(MemoryPlan::within(memory_budget()?, threads, per_worker))
	}

	fn within(budget: u64, threads: usize, per_worker: u64) -> Self {
		let workers = threads.min(threads_fitting(budget, per_worker));
		MemoryPlan {
			workers,
			codec_memory: budget.saturating_sub(workers as u64 * per_worker),
		}
	}
}

/// The memory the codecs of the packing threads share. A thread whose codec needs
/// more than is free waits for another to finish its block, so that every thread
/// packs with the codecs that take little, and only as many at once with those
/// that take much as the memory holds.
pub(crate) struct CodecMemory {
	capacity: u64,
	free: Mutex<u64>,
	freed: Condvar,
}

impl CodecMemory {
	pub(crate) const fn new(capacity: u64) -> Self {
		CodecMemory {
			capacity,
			free: Mutex::new(capacity),
			freed: Condvar::new(),
		}
	}

	/// Takes `bytes` until the lease is dropped, once that much is free. More than
	/// the whole is taken as the whole, so that such a codec runs, alone.
	pub(crate) fn lease(&self, bytes: u64) -> CodecLease<'_> {
		let bytes = bytes.min(self.capacity);
		let mut free = self.free.lock().expect(POISONED);
		while *free < bytes {
			free = self.freed.wait(free).expect(POISONED);
		}
		*free -= bytes;
		CodecLease {
			memory: self,
			bytes,
		}
	}
}

/// Memory of the codecs taken for one block; dropping it gives the memory back.
pub(crate) struct CodecLease<'a> {
	memory: &'a CodecMemory,
	bytes: u64,
}

impl Drop for CodecLease<'_> {
	fn drop(&mut self) {
		*self.memory.free.lock().expect(POISONED) += self.bytes;
		self.memory.freed.notify_all();
	}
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
	fn the_codecs_get_what_the_buffers_of_the_threads_leave() {
		let plan = MemoryPlan::within(10 << 30, 4, 1 << 30);

		assert_eq!(
			plan,
			MemoryPlan {
				workers: 4,
				codec_memory: 6 << 30
			}
		);
	}

	#[test]
	fn threads_whose_buffers_do_not_fit_are_left_out() {
		let plan = MemoryPlan::within(10 << 30, 24, 1 << 30);

		assert_eq!(
			plan,
			MemoryPlan {
				workers: 10,
				codec_memory: 0
			}
		);
	}

	#[test]
	fn memory_of_the_codecs_is_free_again_once_its_lease_is_dropped() {
		let memory = CodecMemory::new(100);

		let lease = memory.lease(60);
		assert_eq!(*memory.free.lock().unwrap(), 40);
		drop(lease);

		assert_eq!(*memory.free.lock().unwrap(), 100);
	}

	#[test]
	fn a_codec_that_needs_more_than_the_whole_memory_takes_the_whole() {
		let memory = CodecMemory::new(100);

		let _lease = memory.lease(500);

		assert_eq!(*memory.free.lock().unwrap(), 0);
	}

	#[test]
	fn a_codec_waits_for_the_memory_another_holds() {
		let memory = CodecMemory::new(100);
		let held = memory.lease(100);

		std::thread::scope(|scope| {
			let waiting = scope.spawn(|| drop(memory.lease(100)));
			drop(held);
			waiting.join().unwrap();
		});

		assert_eq!(*memory.free.lock().unwrap(), 100);
	}

	#[test]
	fn at_least_one_thread_fits() {
		assert_eq!(threads_fitting(1 << 20, 1 << 30), 1);
		assert_eq!(threads_fitting(10 << 30, 1 << 30), 10);
	}
}

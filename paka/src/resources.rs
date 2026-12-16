//! What packing takes from the computer: memory, and blocks sized to the threads.

use std::sync::{Condvar, Mutex};

use crate::error::{Error, IoAction};
use crate::win32;

/// Blocks no smaller than this: a smaller one misses the repeats that lie farther
/// apart, and saves a small archive a second at most.
pub(crate) const SMALLEST_AUTO_BLOCK: u64 = 64 << 20;
const POISONED: &str = "a packing thread panicked while holding the memory of the codecs";

/// The bytes a packing thread is counted to take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThreadMemory {
	/// Kept for the whole run.
	pub kept: u64,
	/// Taken by the codec while it compresses a block, on average of the threads.
	pub codec: u64,
}

impl ThreadMemory {
	fn total(&self) -> u64 {
		self.kept + self.codec
	}
}

/// The memory packing may take: four fifths of what is available, the rest is left
/// to the system and the other programs. What packing is counted to take is the
/// most it can, about twice what it does take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MemoryBudget(u64);

impl MemoryBudget {
	/// The budget of the memory available now.
	pub(crate) fn available() -> Result<Self, Error> {
		let available =
			win32::available_memory().map_err(|error| Error::io(IoAction::LearnMemory, error))?;
		Ok(MemoryBudget(available / 5 * 4))
	}

	/// The plan for up to `threads` that take `per_thread` each.
	pub(crate) fn plan(&self, threads: usize, per_thread: ThreadMemory) -> MemoryPlan {
		let workers = threads.min(self.threads_fitting(per_thread));
		MemoryPlan {
			workers,
			codec_memory: self.0.saturating_sub(workers as u64 * per_thread.kept),
		}
	}

	/// The largest block, `largest` or a half, a quarter… of it, in which all the
	/// `threads` fit, each taking what `per_thread` tells of the block; the smallest
	/// block of automatic compression when they fit in none.
	pub(crate) fn largest_block(
		&self,
		threads: usize,
		largest: usize,
		per_thread: impl Fn(usize) -> ThreadMemory,
	) -> usize {
		let mut block = largest;
		while block as u64 > SMALLEST_AUTO_BLOCK
			&& self.threads_fitting(per_thread(block)) < threads
		{
			block /= 2;
		}
		block
	}

	/// How many threads that take `per_thread` each fit, at least one.
	fn threads_fitting(&self, per_thread: ThreadMemory) -> usize {
		(self.0 / per_thread.total().max(1)).max(1) as usize
	}
}

/// How packing shares the memory budget.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MemoryPlan {
	/// The threads that run: fewer than asked when more do not fit.
	pub workers: usize,
	/// What the buffers leave to the codecs of all the threads together.
	pub codec_memory: u64,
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

/// The block size of automatic compression: the power of two nearest `wanted`,
/// within 64 MiB and `largest`.
pub(crate) fn block_size_near(wanted: u64, largest: usize) -> u32 {
	let size = wanted.clamp(SMALLEST_AUTO_BLOCK, largest as u64);
	// Nearest by ratio, not by difference: what a block gains and costs grows with
	// the ratio of its sizes.
	(1u64 << (size as f64).log2().round() as u32) as u32
}

#[cfg(test)]
mod tests {
	use super::*;

	const LARGEST: usize = 256 << 20;
	const GIB: u64 = 1 << 30;
	const BUDGET: MemoryBudget = MemoryBudget(10 * GIB);

	/// A thread that keeps as much as its codec takes.
	const THREAD: ThreadMemory = ThreadMemory {
		kept: GIB,
		codec: GIB,
	};

	/// A thread that takes four times its block.
	fn four_blocks(block: usize) -> ThreadMemory {
		ThreadMemory {
			kept: 2 * block as u64,
			codec: 2 * block as u64,
		}
	}

	#[test]
	fn a_block_wanted_smaller_than_the_smallest_is_the_smallest() {
		assert_eq!(block_size_near(1 << 20, LARGEST), 64 << 20);
	}

	#[test]
	fn a_block_wanted_larger_than_the_largest_is_the_largest() {
		assert_eq!(block_size_near(1 << 30, LARGEST), 256 << 20);
		assert_eq!(block_size_near(1 << 30, 128 << 20), 128 << 20);
	}

	#[test]
	fn a_block_size_nearer_the_larger_power_of_two_is_rounded_up() {
		assert_eq!(block_size_near(107 << 20, LARGEST), 128 << 20);
	}

	#[test]
	fn a_block_size_nearer_the_smaller_power_of_two_is_rounded_down() {
		assert_eq!(block_size_near(85 << 20, LARGEST), 64 << 20);
	}

	#[test]
	fn the_codecs_get_what_the_buffers_of_the_threads_leave() {
		let plan = BUDGET.plan(4, THREAD);

		assert_eq!(
			plan,
			MemoryPlan {
				workers: 4,
				codec_memory: 6 * GIB
			}
		);
	}

	#[test]
	fn threads_whose_buffers_and_codecs_do_not_fit_are_left_out() {
		let plan = BUDGET.plan(24, THREAD);

		assert_eq!(
			plan,
			MemoryPlan {
				workers: 5,
				codec_memory: 5 * GIB
			}
		);
	}

	#[test]
	fn at_least_one_thread_runs() {
		assert_eq!(MemoryBudget(GIB).plan(24, THREAD).workers, 1);
	}

	#[test]
	fn blocks_are_halved_until_all_the_threads_fit() {
		assert_eq!(BUDGET.largest_block(10, LARGEST, four_blocks), 256 << 20);
		assert_eq!(BUDGET.largest_block(11, LARGEST, four_blocks), 128 << 20);
	}

	#[test]
	fn blocks_are_no_smaller_than_the_smallest_where_the_threads_do_not_fit() {
		assert_eq!(BUDGET.largest_block(1000, LARGEST, four_blocks), 64 << 20);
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
}

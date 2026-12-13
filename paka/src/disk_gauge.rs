//! Measures the disks before packing, on samples of the files: how long a sample
//! takes to read alone, and how fast the disks give samples to every thread
//! reading at once.
//! Where the disks serve one read at a time, the threads wait for them, and the
//! codec may take that time for nothing; where they serve many reads at once, the
//! threads do not wait. Neither do they where the system copies the data from its
//! cache: the processors do the reading.

use std::iter;
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::positional::read_exact_at;
use crate::progress::Progress;
use crate::scan::Scan;
use crate::{win32, workers};

/// What a thread reads of the files at most to measure the disks, in this many
/// stretches spread over them: the files that are stored first tell little of the
/// rest.
const SAMPLE_LEN: u64 = 16 << 20;
const STRETCHES: u64 = 4;
/// The most of the files the threads read to measure the disks, as a share of
/// their bytes: packing reads it once more, from the cache of the system where
/// that keeps it.
const SAMPLED_SHARE: u64 = 64;
/// A smaller sample of a thread tells too little: the disks are not measured.
const LEAST_SAMPLE_LEN: u64 = 1 << 20;

/// What the disks gave on the samples of the files read before packing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiskSpeed {
	/// The seconds a byte that reading takes with no other read going on.
	pub solo_seconds: f64,
	/// The bytes a second the disks gave with every other thread reading at once.
	pub concurrent_speed: f64,
	/// The share of the time the threads read at once that they took no
	/// processor: they waited for the disks.
	pub idle_share: f64,
}

/// A part of a file read to measure the disks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Part {
	pub file: u32,
	pub range: Range<u64>,
}

/// What each of the `threads` reads to measure the disks: stretches of the files,
/// given by their sizes in the order of storage, spread evenly over their bytes,
/// those of the threads in turn. None when the files are too small to tell.
pub(crate) fn samples(sizes: &[(u32, u64)], threads: usize) -> Option<Vec<Vec<Part>>> {
	let threads = threads as u64;
	let total: u64 = sizes.iter().map(|&(_, size)| size).sum();
	let sample = SAMPLE_LEN.min(total / SAMPLED_SHARE / threads);
	if sample < LEAST_SAMPLE_LEN {
		return None;
	}
	let ends: Vec<u64> = sizes
		.iter()
		.scan(0, |end, &(_, size)| {
			*end += size;
			Some(*end)
		})
		.collect();
	let spacing = total / (STRETCHES * threads);
	let stretch = |place: u64| {
		let start = place * spacing;
		parts_within(sizes, &ends, start..start + sample / STRETCHES)
	};
	let sample_of = |thread| (0..STRETCHES).flat_map(move |turn| stretch(turn * threads + thread));
	Some(
		(0..threads)
			.map(|thread| sample_of(thread).collect())
			.collect(),
	)
}

/// The parts of the files that the bytes of `range` fall into, counted over the
/// files in their order; `ends` tells where each file ends in that count.
fn parts_within<'a>(
	sizes: &'a [(u32, u64)],
	ends: &'a [u64],
	range: Range<u64>,
) -> impl Iterator<Item = Part> + 'a {
	let Range { start, end } = range;
	let first = ends.partition_point(|&file_end| file_end <= start);
	let files = sizes[first..].iter().zip(&ends[first..]);
	let reached = files.take_while(move |&(&(_, size), &file_end)| file_end - size < end);
	let parts = reached.map(move |(&(file, size), &file_end)| {
		let file_start = file_end - size;
		Part {
			file,
			range: start.max(file_start) - file_start..end.min(file_end) - file_start,
		}
	});
	parts.filter(|part| !part.range.is_empty())
}

/// Reads the `samples` of the files, one on each thread: the first alone, then the
/// others at once; gives what the disks gave, and what each thread read. None
/// when they told nothing, as when packing was cancelled.
pub(crate) fn measure(
	scan: &Scan,
	samples: &[Vec<Part>],
	progress: &Progress,
) -> Option<(DiskSpeed, Vec<Vec<u8>>)> {
	let (alone, round) = samples.split_first()?;
	let alone = read_timed(scan, alone, progress);
	let round = workers::run(
		round.len(),
		"a thread measuring the disks panicked",
		|thread| read_timed(scan, &round[thread], progress),
	);
	let disk = DiskSpeed::of(&alone, &round).filter(|_| !progress.is_cancelled())?;
	let raw = iter::once(alone).chain(round).map(|read| read.raw);
	Some((disk, raw.collect()))
}

/// The read of a sample on a thread.
#[derive(Clone, Debug)]
struct SampleRead {
	raw: Vec<u8>,
	end: Instant,
	/// How long the read took, and how much of that the thread had a processor.
	time: Duration,
	cpu_time: Duration,
}

fn read_timed(scan: &Scan, parts: &[Part], progress: &Progress) -> SampleRead {
	let cpu_time_before = win32::thread_cpu_time();
	let started = Instant::now();
	let raw = read(scan, parts, progress);
	let end = Instant::now();
	SampleRead {
		raw,
		end,
		time: end - started,
		cpu_time: win32::thread_cpu_time().saturating_sub(cpu_time_before),
	}
}

/// Reads the parts as packing reads the files, one after another. A part that
/// cannot be read is left out: packing reports it.
fn read(scan: &Scan, parts: &[Part], progress: &Progress) -> Vec<u8> {
	let len = |part: &Part| (part.range.end - part.range.start) as usize;
	let mut raw = Vec::with_capacity(parts.iter().map(len).sum());
	for part in parts.iter().take_while(|_| !progress.is_cancelled()) {
		let start = raw.len();
		raw.resize(start + len(part), 0);
		let source = scan.open_unchanged(&scan.files()[part.file as usize]);
		let read =
			source.and_then(|source| read_exact_at(&source, part.range.start, &mut raw[start..]));
		if read.is_err() {
			raw.truncate(start);
		}
	}
	raw
}

impl DiskSpeed {
	/// What the reads of the samples tell: one `alone`, then those of the `round`,
	/// started together as it ended. None when either read nothing.
	fn of(alone: &SampleRead, round: &[SampleRead]) -> Option<Self> {
		let bytes: usize = round.iter().map(|read| read.raw.len()).sum();
		let end = round.iter().map(|read| read.end).max()?;
		if alone.raw.is_empty() || bytes == 0 {
			return None;
		}
		let seconds = (end - alone.end).as_secs_f64().max(f64::MIN_POSITIVE);
		let time: Duration = round.iter().map(|read| read.time).sum();
		let cpu_time: Duration = round.iter().map(|read| read.cpu_time).sum();
		let read_seconds = time.as_secs_f64().max(f64::MIN_POSITIVE);
		Some(DiskSpeed {
			solo_seconds: alone.time.as_secs_f64() / alone.raw.len() as f64,
			concurrent_speed: bytes as f64 / seconds,
			idle_share: (1.0 - cpu_time.as_secs_f64() / read_seconds).max(0.0),
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const MIB: u64 = 1 << 20;

	/// The read of a mebibyte ending `waiting + copying` seconds after `started`,
	/// the thread waiting for `waiting` seconds and copying for `copying`.
	fn read(started: Instant, waiting: f64, copying: f64) -> SampleRead {
		let time = Duration::from_secs_f64(waiting + copying);
		SampleRead {
			raw: vec![0; MIB as usize],
			end: started + time,
			time,
			cpu_time: Duration::from_secs_f64(copying),
		}
	}

	/// The read of the first sample, alone, in 10 ms.
	fn alone() -> SampleRead {
		read(Instant::now(), 0.01, 0.0)
	}

	#[test]
	fn the_round_tells_the_speed_of_every_thread_reading_at_once() {
		let alone = alone();
		let round = [read(alone.end, 0.01, 0.0), read(alone.end, 0.02, 0.0)];

		let disk = DiskSpeed::of(&alone, &round).unwrap();

		assert!((disk.solo_seconds - 0.01 / MIB as f64).abs() < 1e-15);
		assert!((disk.concurrent_speed - 2.0 * MIB as f64 / 0.02).abs() < 1e-3);
	}

	#[test]
	fn reads_that_keep_their_processors_busy_leave_no_idle_time() {
		let alone = alone();

		let disk = DiskSpeed::of(&alone, &[read(alone.end, 0.0, 0.01)]).unwrap();

		assert_eq!(disk.idle_share, 0.0);
	}

	#[test]
	fn the_idle_share_is_the_part_of_their_time_the_reads_waited() {
		let alone = alone();
		let round = [read(alone.end, 0.0, 0.01), read(alone.end, 0.03, 0.0)];

		let disk = DiskSpeed::of(&alone, &round).unwrap();

		assert!((disk.idle_share - 0.75).abs() < 1e-12);
	}

	#[test]
	fn samples_that_could_not_be_read_tell_nothing() {
		let alone = alone();
		let unread = SampleRead {
			raw: Vec::new(),
			..alone.clone()
		};

		assert_eq!(DiskSpeed::of(&unread, &[read(alone.end, 0.01, 0.0)]), None);
		assert_eq!(DiskSpeed::of(&alone, &[unread]), None);
	}

	#[test]
	fn files_too_small_to_tell_of_the_disks_are_not_sampled() {
		assert_eq!(samples(&[(0, 100 * MIB)], 2), None);
	}

	#[test]
	fn the_stretches_of_the_threads_are_spread_over_the_files_in_turn() {
		let samples = samples(&[(0, 4096 * MIB)], 2).unwrap();

		let starts = |thread: usize| {
			let starts = samples[thread].iter().map(|part| part.range.start / MIB);
			starts.collect::<Vec<_>>()
		};
		assert_eq!(starts(0), [0, 1024, 2048, 3072]);
		assert_eq!(starts(1), [512, 1536, 2560, 3584]);
	}

	#[test]
	fn a_stretch_takes_the_parts_of_the_files_it_runs_over() {
		let samples = samples(&[(7, MIB), (8, 0), (9, 4096 * MIB)], 2).unwrap();

		let first = [
			Part {
				file: 7,
				range: 0..MIB,
			},
			Part {
				file: 9,
				range: 0..3 * MIB,
			},
		];
		assert_eq!(samples[0][..2], first);
	}

	#[test]
	fn the_threads_read_a_small_share_of_little_data() {
		let samples = samples(&[(0, 256 * MIB)], 2).unwrap();

		let sampled = samples.iter().flatten();
		let sampled: u64 = sampled.map(|part| part.range.end - part.range.start).sum();
		assert_eq!(sampled, 256 * MIB / SAMPLED_SHARE);
	}
}

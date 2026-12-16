//! What packing records besides the counters of its progress, and what the counters
//! tell of the choices it made.

mod common;

use common::{DEFAULT_CODEC, Fixture, MEBIBYTE, data, fixed_codec, noise};
use paka::{PackOptions, Progress};

/// The bytes at the beginning of a file that comparing reads first.
const BEGINNING: u64 = 64 << 10;

/// Packs `source` on two threads; returns the progress of packing.
fn pack_on_two_threads(fixture: &Fixture, options: PackOptions) -> Progress {
	let options = PackOptions {
		threads: 2,
		..options
	};
	let progress = Progress::new();
	let sources = [fixture.path("source")];
	paka::scan(&sources, options.threads, &progress)
		.and_then(|scan| scan.pack(&fixture.archive(), &options, &progress))
		.expect("packing succeeds");
	progress
}

/// A source large enough for a block of every one of two threads.
fn large_source() -> Fixture {
	let fixture = Fixture::new();
	fixture.write("source\\large.bin", &data(130 * MEBIBYTE, 1));
	fixture
}

#[test]
fn packing_with_automatic_compression_tells_what_the_disks_gave() {
	let progress = pack_on_two_threads(&large_source(), PackOptions::default());

	let disk = progress.tuning().expect("the disks are measured").disk;
	assert!(disk.concurrent_speed > 0.0);
	assert!(disk.solo_seconds > 0.0);
}

#[test]
fn packing_with_fixed_compression_does_not_measure_the_disks() {
	let progress = pack_on_two_threads(&large_source(), fixed_codec(DEFAULT_CODEC));

	assert_eq!(progress.tuning(), None);
}

#[test]
fn packing_counts_the_files_that_hold_what_an_earlier_one_holds() {
	let fixture = Fixture::new();
	fixture.write("source\\first.bin", &data(MEBIBYTE, 1));
	fixture.write("source\\second.bin", &data(MEBIBYTE, 1));

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.duplicate_files, 1);
	assert_eq!(counters.duplicate_bytes, MEBIBYTE as u64);
}

#[test]
fn files_of_one_length_with_two_contents_are_stored_once_for_each() {
	let fixture = Fixture::new();
	for (name, seed) in [("a1", 1), ("a2", 1), ("b1", 2), ("b2", 2)] {
		fixture.write(&format!("source\\{name}.bin"), &data(MEBIBYTE, seed));
	}

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.duplicate_files, 2);
	assert_eq!(counters.duplicate_bytes, 2 * MEBIBYTE as u64);
}

#[test]
fn files_no_longer_than_their_beginnings_are_found_to_be_copies() {
	let fixture = Fixture::new();
	fixture.write("source\\first.bin", &data(BEGINNING as usize, 1));
	fixture.write("source\\second.bin", &data(BEGINNING as usize, 1));

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.duplicate_files, 1);
}

#[test]
fn files_that_end_within_a_sector_are_compared_to_their_last_byte() {
	// Past the system's cache, the last sector is read whole.
	const LEN: usize = 100_001;
	let fixture = Fixture::new();
	let first = data(LEN, 1);
	let mut second = first.clone();
	second[LEN - 1] ^= 1;
	fixture.write("source\\first.bin", &first);
	fixture.write("source\\second.bin", &first);
	fixture.write("source\\third.bin", &second);

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.duplicate_files, 1);
}

#[test]
fn the_progress_of_packing_leaves_out_the_duplicates_that_are_not_read_again() {
	let fixture = Fixture::new();
	fixture.write("source\\first.bin", &data(MEBIBYTE, 1));
	fixture.write("source\\second.bin", &data(MEBIBYTE, 1));

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.bytes_total, MEBIBYTE as u64);
	assert_eq!(counters.bytes_done, MEBIBYTE as u64);
	assert_eq!(counters.files_done, 2);
}

#[test]
fn finding_similar_files_goes_through_all_that_share_blocks() {
	let fixture = large_source();
	fixture.write("source\\first.bin", &data(MEBIBYTE, 1));
	fixture.write("source\\second.bin", &data(2 * MEBIBYTE, 2));

	let arranging = pack_on_two_threads(&fixture, PackOptions::default())
		.counters()
		.arranging;

	assert_eq!(arranging.done, 3 * MEBIBYTE as u64);
	assert_eq!(arranging.left(), 0);
}

#[test]
fn files_of_the_same_length_that_begin_differently_are_no_duplicates() {
	let fixture = Fixture::new();
	fixture.write("source\\first.bin", &data(MEBIBYTE, 1));
	fixture.write("source\\second.bin", &data(MEBIBYTE, 2));

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.duplicate_files, 0);
}

#[test]
fn files_that_begin_alike_but_end_differently_are_no_duplicates() {
	let fixture = Fixture::new();
	let first = data(MEBIBYTE, 1);
	let mut second = first.clone();
	second[MEBIBYTE - 1] ^= 1;
	fixture.write("source\\first.bin", &first);
	fixture.write("source\\second.bin", &second);

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.duplicate_files, 0);
}

#[test]
fn packing_with_automatic_compression_counts_the_data_that_does_not_compress() {
	let fixture = Fixture::new();
	fixture.write("source\\noise.bin", &noise(10 * MEBIBYTE, 1));

	let counters = pack_on_two_threads(&fixture, PackOptions::default()).counters();

	assert_eq!(counters.incompressible_bytes, 10 * MEBIBYTE as u64);
}

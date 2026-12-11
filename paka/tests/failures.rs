//! What goes wrong: unreadable sources, damaged archives, existing files, cancelling.

mod common;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::time::{Duration, SystemTime};

use common::{DEFAULT_CODEC, Fixture, KIBIBYTE, MEBIBYTE, data, failed_paths, fixed, fixed_codec};
use paka::{Archive, CodecSetting, Error, PackOptions, Progress, default_threads};

const SHARE_WITH_NO_ONE: u32 = 0;
/// A position inside the first block: just past the archive header.
const INSIDE_THE_FIRST_BLOCK: u64 = 20;
const VERSION_POSITION: u64 = 4;

/// Opens the file so that nobody else can.
fn lock(fixture: &Fixture, relative: &str) -> File {
	let mut options = OpenOptions::new();
	options.read(true).share_mode(SHARE_WITH_NO_ONE);
	options.open(fixture.path(relative)).unwrap()
}

fn overwrite_byte(fixture: &Fixture, position: u64) {
	let archive = File::options()
		.read(true)
		.write(true)
		.open(fixture.archive())
		.unwrap();
	let mut byte = [0];
	archive.seek_read(&mut byte, position).unwrap();
	archive.seek_write(&[!byte[0]], position).unwrap();
}

#[test]
fn a_file_that_cannot_be_read_is_left_out_and_reported() {
	let fixture = Fixture::new();
	fixture.write("source\\locked.txt", &data(KIBIBYTE, 1));
	fixture.write("source\\readable.txt", &data(KIBIBYTE, 2));
	let lock = lock(&fixture, "source\\locked.txt");

	let summary = fixture.pack();
	drop(lock);

	assert_eq!(failed_paths(&summary.failures), ["source\\locked.txt"]);
	let archive = fixture.open();
	assert!(!archive.entry(0).is_stored);
	assert!(archive.entry(1).is_stored);
}

#[test]
fn a_file_left_out_takes_nothing_and_is_counted_as_unstored() {
	let fixture = Fixture::new();
	fixture.write("source\\locked.txt", &data(KIBIBYTE, 1));
	let lock = lock(&fixture, "source\\locked.txt");
	fixture.pack();
	drop(lock);

	let archive = fixture.open();

	assert_eq!(archive.packed_size(0), 0);
	assert_eq!(archive.statistics().unstored, 1);
}

#[test]
fn extracting_reports_a_file_left_out_when_packing_and_writes_the_others() {
	let fixture = Fixture::new();
	fixture.write("source\\locked.txt", &data(KIBIBYTE, 1));
	let readable = data(KIBIBYTE, 2);
	fixture.write("source\\readable.txt", &readable);
	let lock = lock(&fixture, "source\\locked.txt");
	fixture.pack();
	drop(lock);

	let failures = fixture.extract_all();

	assert_eq!(failed_paths(&failures), ["source\\locked.txt"]);
	assert!(!fixture.path("extracted\\source\\locked.txt").exists());
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\readable.txt")).unwrap(),
		readable
	);
}

#[test]
fn a_large_file_that_cannot_be_read_is_left_out_and_reported() {
	let fixture = Fixture::new();
	fixture.write("source\\locked.bin", &data(5 * MEBIBYTE, 1));
	let lock = lock(&fixture, "source\\locked.bin");

	let summary = fixture.pack();
	drop(lock);

	assert_eq!(failed_paths(&summary.failures), ["source\\locked.bin"]);
	assert!(!fixture.open().entry(0).is_stored);
}

#[test]
fn a_file_that_grew_after_the_scan_is_stored_as_it_is_when_packed() {
	let fixture = Fixture::new();
	let growing = fixture.write("source\\growing.log", &data(KIBIBYTE, 1));
	fixture.write("source\\other.txt", b"other");
	let progress = Progress::new();
	let scan = paka::scan(&[fixture.path("source")], default_threads(), &progress).unwrap();
	fs::write(&growing, data(2 * KIBIBYTE, 1)).unwrap();

	let summary = scan
		.pack(&fixture.archive(), &PackOptions::default(), &progress)
		.unwrap();
	fixture.extract_all();

	assert!(summary.failures.is_empty(), "{:?}", summary.failures);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_file_rewritten_after_the_scan_is_stored_as_it_is_when_packed() {
	let fixture = Fixture::new();
	let rewritten = fixture.write("source\\rewritten.txt", &data(KIBIBYTE, 1));
	let progress = Progress::new();
	let scan = paka::scan(&[fixture.path("source")], default_threads(), &progress).unwrap();
	fs::write(&rewritten, data(KIBIBYTE, 2)).unwrap();
	let written_later = SystemTime::now() + Duration::from_secs(1);
	let reopened = File::options().write(true).open(&rewritten).unwrap();
	reopened.set_modified(written_later).unwrap();
	drop(reopened);

	let summary = scan
		.pack(&fixture.archive(), &PackOptions::default(), &progress)
		.unwrap();
	fixture.extract_all();

	assert!(summary.failures.is_empty(), "{:?}", summary.failures);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_file_added_to_an_archive_after_it_grew_is_stored_as_it_is_when_added() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	let growing = fixture.write("source\\growing.log", &data(KIBIBYTE, 1));
	let progress = Progress::new();
	let scan = paka::scan(&[fixture.path("source")], default_threads(), &progress).unwrap();
	fs::write(&growing, data(2 * KIBIBYTE, 1)).unwrap();

	let summary = scan
		.add_to(&fixture.archive(), &PackOptions::default(), &progress)
		.unwrap();
	fixture.extract_all();

	assert!(summary.failures.is_empty(), "{:?}", summary.failures);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_file_removed_after_the_scan_is_not_in_the_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	let removed = fixture.write("source\\removed.txt", &data(KIBIBYTE, 1));
	let progress = Progress::new();
	let scan = paka::scan(&[fixture.path("source")], default_threads(), &progress).unwrap();
	fs::remove_file(removed).unwrap();

	let summary = scan
		.pack(&fixture.archive(), &PackOptions::default(), &progress)
		.unwrap();

	fixture.extract_all();

	assert!(summary.failures.is_empty(), "{:?}", summary.failures);
	assert_eq!(fixture.open().file_count(), 1);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_damaged_block_fails_the_extraction() {
	let fixture = Fixture::new();
	fixture.write("source\\file.bin", &data(100 * KIBIBYTE, 1));
	fixture.pack();
	overwrite_byte(&fixture, INSIDE_THE_FIRST_BLOCK);

	let archive = fixture.open();
	let extracted = archive.extract(
		&archive.select_all(),
		&fixture.extract_options(),
		&Progress::new(),
	);

	assert!(matches!(extracted, Err(Error::Corrupt(_))));
}

#[test]
fn a_damaged_index_is_rejected_when_opening() {
	let fixture = Fixture::new();
	fixture.write("source\\file.bin", &data(100 * KIBIBYTE, 1));
	let summary = fixture.pack();
	let inside_the_index = summary.archive_bytes - 40;
	overwrite_byte(&fixture, inside_the_index);

	let opened = Archive::open(&fixture.archive());

	assert!(matches!(opened, Err(Error::Corrupt(_))));
}

#[test]
fn a_truncated_archive_is_rejected_when_opening() {
	let fixture = Fixture::new();
	fixture.write("source\\file.bin", &data(100 * KIBIBYTE, 1));
	let summary = fixture.pack();
	let archive = File::options().write(true).open(fixture.archive()).unwrap();
	archive.set_len(summary.archive_bytes - 1).unwrap();
	drop(archive);

	let opened = Archive::open(&fixture.archive());

	assert!(matches!(opened, Err(Error::Corrupt(_))));
}

#[test]
fn an_archive_of_a_newer_version_is_rejected_when_opening() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"archived");
	fixture.pack();
	overwrite_byte(&fixture, VERSION_POSITION);

	let opened = Archive::open(&fixture.archive());

	assert!(matches!(opened, Err(Error::Unsupported(_))));
}

#[test]
fn a_file_that_is_not_an_archive_is_rejected_when_opening() {
	let fixture = Fixture::new();
	let path = fixture.write("archive.paka", &data(10 * KIBIBYTE, 1));

	let opened = Archive::open(&path);

	assert!(matches!(opened, Err(Error::Corrupt(_))));
}

#[test]
fn an_existing_file_is_kept_and_reported() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.txt", b"archived");
	fixture.write("source\\new.txt", b"archived");
	fixture.pack();
	fixture.write("extracted\\source\\existing.txt", b"already here");

	let failures = fixture.extract_all();

	assert_eq!(failed_paths(&failures), ["source\\existing.txt"]);
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\existing.txt")).unwrap(),
		b"already here"
	);
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\new.txt")).unwrap(),
		b"archived"
	);
}

#[test]
fn an_existing_file_is_not_counted_as_extracted() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.txt", b"archived");
	fixture.write("source\\new.txt", b"archived too");
	fixture.pack();
	fixture.write("extracted\\source\\existing.txt", b"already here");
	let progress = Progress::new();

	fixture.extract_all_with(&progress);

	assert_eq!(
		progress.counters().extracted_bytes,
		b"archived too".len() as u64
	);
}

#[test]
fn an_existing_large_file_is_not_counted_as_extracted() {
	let fixture = Fixture::new();
	let contents = data(5 * MEBIBYTE, 1);
	fixture.write("source\\existing.bin", &contents);
	fixture.write("source\\new.bin", &contents);
	fixture.pack();
	fixture.write("extracted\\source\\existing.bin", b"already here");
	let progress = Progress::new();

	fixture.extract_all_with(&progress);

	assert_eq!(progress.counters().extracted_bytes, contents.len() as u64);
}

#[test]
fn an_existing_large_file_is_kept_and_reported() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.bin", &data(5 * MEBIBYTE, 1));
	fixture.pack();
	fixture.write("extracted\\source\\existing.bin", b"already here");

	let failures = fixture.extract_all();

	assert_eq!(failed_paths(&failures), ["source\\existing.bin"]);
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\existing.bin")).unwrap(),
		b"already here"
	);
}

#[test]
fn an_existing_file_does_not_stop_a_file_with_the_same_contents() {
	let fixture = Fixture::new();
	let contents = data(5 * MEBIBYTE, 1);
	fixture.write("source\\existing.bin", &contents);
	fixture.write("source\\new.bin", &contents);
	fixture.pack();
	fixture.write("extracted\\source\\existing.bin", b"already here");

	let failures = fixture.extract_all();

	assert_eq!(failed_paths(&failures), ["source\\existing.bin"]);
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\existing.bin")).unwrap(),
		b"already here"
	);
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\new.bin")).unwrap(),
		contents
	);
}

#[test]
fn an_existing_archive_is_not_overwritten() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");
	fixture.write("archive.paka", b"already here");

	let packed = fixture.pack_sources(&["source"], &PackOptions::default());

	assert!(matches!(packed, Err(Error::Io { .. })));
	assert_eq!(fs::read(fixture.archive()).unwrap(), b"already here");
}

#[test]
fn cancelled_packing_leaves_no_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\file.bin", &data(100 * KIBIBYTE, 1));
	let scan = paka::scan(
		&[fixture.path("source")],
		default_threads(),
		&Progress::new(),
	)
	.unwrap();
	let progress = Progress::new();
	progress.cancel();

	let packed = scan.pack(&fixture.archive(), &PackOptions::default(), &progress);

	assert!(matches!(packed, Err(Error::Cancelled)));
	assert!(!fixture.archive().exists());
}

#[test]
fn cancelled_packing_of_possible_copies_reports_the_cancellation() {
	let fixture = Fixture::new();
	fixture.write("source\\first.bin", &data(100 * KIBIBYTE, 1));
	fixture.write("source\\second.bin", &data(100 * KIBIBYTE, 2));
	let scan = paka::scan(
		&[fixture.path("source")],
		default_threads(),
		&Progress::new(),
	)
	.unwrap();
	let progress = Progress::new();
	progress.cancel();

	let packed = scan.pack(&fixture.archive(), &PackOptions::default(), &progress);

	assert!(matches!(packed, Err(Error::Cancelled)));
	assert!(!fixture.archive().exists());
}

#[test]
fn a_cancelled_scan_reports_the_cancellation() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");
	let progress = Progress::new();
	progress.cancel();

	let scanned = paka::scan(&[fixture.path("source")], default_threads(), &progress);

	assert!(matches!(scanned, Err(Error::Cancelled)));
}

#[test]
fn cancelled_extraction_writes_no_file() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", b"x");
	fixture.write("source\\large.bin", &data(5 * MEBIBYTE, 1));
	fixture.pack();
	let archive = fixture.open();
	let progress = Progress::new();
	progress.cancel();

	let extracted = archive.extract(&archive.select_all(), &fixture.extract_options(), &progress);

	assert!(matches!(extracted, Err(Error::Cancelled)));
	assert!(common::tree(&fixture.path("extracted")).is_empty());
}

#[test]
fn a_source_that_does_not_exist_is_an_error() {
	let fixture = Fixture::new();

	let scanned = paka::scan(
		&[fixture.path("missing")],
		default_threads(),
		&Progress::new(),
	);

	assert!(matches!(scanned, Err(Error::Io { .. })));
}

#[test]
fn a_source_whose_name_cannot_be_stored_is_an_error() {
	let fixture = Fixture::new();
	fixture.write("file.txt", b"x");
	fs::write(fixture.path("file.txt:stream"), b"y").unwrap();

	let scanned = paka::scan(
		&[fixture.path("file.txt:stream")],
		default_threads(),
		&Progress::new(),
	);

	assert!(matches!(scanned, Err(Error::Invalid(_))));
}

#[test]
fn two_sources_stored_under_the_same_path_are_rejected() {
	let fixture = Fixture::new();
	fixture.write("first\\same.txt", b"x");
	fixture.write("second\\same.txt", b"x");

	let sources = [
		fixture.path("first\\same.txt"),
		fixture.path("second\\same.txt"),
	];
	let scanned = paka::scan(&sources, default_threads(), &Progress::new());

	assert!(matches!(scanned, Err(Error::Invalid(_))));
}

#[test]
fn two_sources_stored_under_paths_differing_in_case_are_rejected() {
	let fixture = Fixture::new();
	fixture.write("first\\same.txt", b"x");
	fixture.write("second\\SAME.txt", b"x");

	let sources = [
		fixture.path("first\\same.txt"),
		fixture.path("second\\SAME.txt"),
	];
	let scanned = paka::scan(&sources, default_threads(), &Progress::new());

	assert!(matches!(scanned, Err(Error::Invalid(_))));
}

#[test]
fn a_source_file_stored_where_another_source_has_a_folder_is_rejected() {
	let fixture = Fixture::new();
	fixture.write("first\\same", b"x");
	fixture.write("second\\same\\inner.txt", b"x");

	let sources = [fixture.path("first\\same"), fixture.path("second\\same")];
	let scanned = paka::scan(&sources, default_threads(), &Progress::new());

	assert!(matches!(scanned, Err(Error::Invalid(_))));
}

#[test]
fn sources_whose_folders_merge_are_accepted() {
	let fixture = Fixture::new();
	fixture.write("first\\same\\one.txt", b"x");
	fixture.write("second\\same\\two.txt", b"x");

	let sources = [fixture.path("first\\same"), fixture.path("second\\same")];
	let scanned = paka::scan(&sources, default_threads(), &Progress::new());

	assert_eq!(scanned.unwrap().files().len(), 2);
}

#[test]
fn sources_that_are_empty_folders_of_the_same_name_are_accepted() {
	let fixture = Fixture::new();
	fixture.create_directory("first\\same");
	fixture.create_directory("second\\same");

	let sources = [fixture.path("first\\same"), fixture.path("second\\same")];
	let scanned = paka::scan(&sources, default_threads(), &Progress::new());

	assert!(scanned.is_ok());
}

#[test]
fn a_level_outside_the_range_is_rejected() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");
	let options = fixed_codec(CodecSetting::Zstd {
		level: paka::ZSTD_LEVELS.end() + 1,
	});

	let packed = fixture.pack_sources(&["source"], &options);

	assert!(matches!(packed, Err(Error::Invalid(_))));
}

#[test]
fn a_block_size_outside_the_range_is_rejected() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");
	let sizes = paka::BLOCK_SIZES;

	for block_size in [sizes.start() - 1, sizes.end() + 1] {
		let options = fixed(DEFAULT_CODEC, block_size);

		let packed = fixture.pack_sources(&["source"], &options);

		assert!(matches!(packed, Err(Error::Invalid(_))), "{block_size}");
	}
}

#[test]
fn packing_with_no_threads_is_rejected() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");
	let options = PackOptions {
		threads: 0,
		..PackOptions::default()
	};

	let scan = paka::scan(
		&[fixture.path("source")],
		default_threads(),
		&Progress::new(),
	)
	.unwrap();

	let packed = scan.pack(&fixture.archive(), &options, &Progress::new());

	assert!(matches!(packed, Err(Error::Invalid(_))));
}

#[test]
fn scanning_with_no_threads_is_rejected() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");

	let scanned = paka::scan(&[fixture.path("source")], 0, &Progress::new());

	assert!(matches!(scanned, Err(Error::Invalid(_))));
}

//! Listing, searching and extracting a part of an archive.

mod common;

use std::fs::{self, File};
use std::time::{Duration, SystemTime};

use common::{Fixture, KIBIBYTE, MEBIBYTE, data};
use paka::{Archive, PackedSize, Statistics};

/// Seconds between 1601-01-01, where FILETIME starts, and the Unix epoch.
const FILETIME_EPOCH_OFFSET: u64 = 11_644_473_600;
const FILETIME_UNITS_PER_SECOND: u64 = 10_000_000;

fn paths(archive: &Archive, files: impl Iterator<Item = u32>) -> Vec<&str> {
	files.map(|file| archive.entry(file).path).collect()
}

fn all_paths(archive: &Archive) -> Vec<&str> {
	paths(archive, 0..archive.file_count())
}

#[test]
fn files_are_numbered_in_path_order() {
	let fixture = Fixture::new();
	for name in ["b.txt", "a\\z.txt", "a.txt", "ab\\c.txt"] {
		fixture.write(&format!("source\\{name}"), b"x");
	}
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		all_paths(&archive),
		[
			"source\\a.txt",
			"source\\a\\z.txt",
			"source\\ab\\c.txt",
			"source\\b.txt"
		]
	);
}

#[test]
fn an_entry_tells_the_size_and_the_modification_time() {
	let fixture = Fixture::new();
	let seconds = 1_500_000_000;
	let path = fixture.write("source\\file.bin", &data(12_345, 1));
	let file = File::options().write(true).open(path).unwrap();
	file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
		.unwrap();
	drop(file);
	fixture.pack();

	let archive = fixture.open();
	let entry = archive.entry(0);

	assert_eq!(entry.size, 12_345);
	assert_eq!(
		entry.modified,
		(seconds + FILETIME_EPOCH_OFFSET) * FILETIME_UNITS_PER_SECOND
	);
	assert!(entry.is_stored);
}

#[test]
fn find_matches_a_fragment_anywhere_in_the_path() {
	let fixture = Fixture::new();
	for name in ["reports\\summary.txt", "notes.txt", "port.cfg"] {
		fixture.write(&format!("source\\{name}"), b"x");
	}
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.find("port")),
		["source\\port.cfg", "source\\reports\\summary.txt"]
	);
}

#[test]
fn find_ignores_case() {
	let fixture = Fixture::new();
	fixture.write("source\\ReadMe.TXT", b"x");
	fixture.write("source\\other.bin", b"x");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.find("readme.txt")),
		["source\\ReadMe.TXT"]
	);
	assert_eq!(
		paths(&archive, archive.find("README")),
		["source\\ReadMe.TXT"]
	);
}

#[test]
fn find_ignores_case_of_non_ascii_letters() {
	let fixture = Fixture::new();
	fixture.write("source\\Zażółć.txt", b"x");
	fixture.write("source\\other.txt", b"x");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.find("ŻÓŁĆ")),
		["source\\Zażółć.txt"]
	);
}

#[test]
fn find_does_not_match_text_spanning_two_paths() {
	let fixture = Fixture::new();
	fixture.write("source\\first", b"x");
	fixture.write("source\\second", b"x");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(archive.find("firstsource").count(), 0);
}

#[test]
fn find_reports_a_path_once_even_if_the_fragment_repeats_in_it() {
	let fixture = Fixture::new();
	fixture.write("source\\aaa\\aaa.txt", b"x");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(archive.find("a").count(), 1);
}

#[test]
fn a_directory_spans_the_files_below_it_and_no_others() {
	let fixture = Fixture::new();
	for name in ["a.txt", "a\\x.txt", "a\\deep\\y.txt", "ab\\z.txt"] {
		fixture.write(&format!("source\\{name}"), b"x");
	}
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.directory("source/a")),
		["source\\a\\deep\\y.txt", "source\\a\\x.txt"]
	);
}

#[test]
fn a_directory_that_is_not_archived_spans_nothing() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", b"x");
	fixture.pack();

	let archive = fixture.open();

	assert!(archive.directory("source\\missing").is_empty());
}

#[test]
fn extracting_one_file_writes_that_file_only() {
	let fixture = Fixture::new();
	fixture.write("source\\wanted.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\neighbour.txt", &data(10 * KIBIBYTE, 2));
	fixture.pack();

	let failures = fixture.extract_paths(&["source\\wanted.txt"]);

	assert!(failures.is_empty());
	let extracted = fixture.extracted_tree();
	assert_eq!(extracted.len(), 1);
	assert_eq!(
		extracted.get(std::path::Path::new("wanted.txt")),
		fixture
			.source_tree()
			.get(std::path::Path::new("wanted.txt"))
	);
}

#[test]
fn extracting_one_large_file_writes_the_same_bytes_as_extracting_everything() {
	let fixture = Fixture::new();
	let contents = data(9 * MEBIBYTE, 1);
	fixture.write("source\\large.bin", &contents);
	fixture.write("source\\small.txt", b"x");
	fixture.pack();

	fixture.extract_paths(&["source/large.bin"]);

	let extracted = fixture.path("extracted\\source\\large.bin");
	assert!(fs::read(extracted).unwrap() == contents);
	assert!(!fixture.path("extracted\\source\\small.txt").exists());
}

#[test]
fn extracting_a_file_stored_with_another_writes_that_file_only() {
	let fixture = Fixture::new();
	let small = data(100 * KIBIBYTE, 1);
	let large = data(5 * MEBIBYTE, 2);
	for directory in ["first", "second"] {
		fixture.write(&format!("source\\{directory}\\small.txt"), &small);
		fixture.write(&format!("source\\{directory}\\large.bin"), &large);
	}
	fixture.pack();

	let failures = fixture.extract_paths(&["source\\second"]);

	assert!(failures.is_empty());
	assert!(!fixture.path("extracted\\source\\first").exists());
	let extracted = |name: &str| fs::read(fixture.path("extracted\\source\\second").join(name));
	assert!(extracted("small.txt").unwrap() == small);
	assert!(extracted("large.bin").unwrap() == large);
}

#[test]
fn extracting_a_directory_writes_everything_below_it() {
	let fixture = Fixture::new();
	fixture.write("source\\wanted\\a.txt", b"a");
	fixture.write("source\\wanted\\deep\\b.txt", b"b");
	fixture.create_directory("source\\wanted\\empty");
	fixture.write("source\\other\\c.txt", b"c");
	fixture.pack();

	fixture.extract_paths(&["source\\wanted"]);

	assert_eq!(
		common::tree(&fixture.path("extracted\\source\\wanted")),
		common::tree(&fixture.path("source\\wanted"))
	);
	assert!(!fixture.path("extracted\\source\\other").exists());
}

#[test]
fn a_file_selected_twice_is_extracted_once() {
	let fixture = Fixture::new();
	fixture.write("source\\dir\\file.txt", b"x");
	fixture.pack();

	let failures = fixture.extract_paths(&["source\\dir\\file.txt", "source\\dir", "source"]);

	assert!(failures.is_empty());
}

#[test]
fn selecting_a_path_that_is_not_archived_is_an_error() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");
	fixture.pack();

	let archive = fixture.open();
	let selection = archive.select_paths(&["source\\missing.txt"]);

	assert!(matches!(selection, Err(paka::Error::Invalid(_))));
}

#[test]
fn a_file_with_blocks_of_its_own_has_an_exact_packed_size() {
	let fixture = Fixture::new();
	fixture.write("source\\large.bin", &data(5 * MEBIBYTE, 1));
	fixture.pack();

	let archive = fixture.open();

	let packed = archive.statistics().packed;
	assert_eq!(archive.packed_size(0), PackedSize::Exact(packed));
}

#[test]
fn files_sharing_a_block_have_packed_sizes_estimated_in_proportion_to_their_sizes() {
	let fixture = Fixture::new();
	fixture.write("source\\a.bin", &data(30 * KIBIBYTE, 1));
	fixture.write("source\\b.bin", &data(10 * KIBIBYTE, 2));
	fixture.pack();

	let archive = fixture.open();

	let packed = archive.statistics().packed;
	assert_eq!(
		archive.packed_size(0),
		PackedSize::Estimated(packed * 3 / 4)
	);
	assert_eq!(archive.packed_size(1), PackedSize::Estimated(packed / 4));
}

#[test]
fn statistics_count_the_files_the_directories_and_their_sizes() {
	let fixture = Fixture::new();
	fixture.write("source\\a\\b\\x.bin", &data(3 * KIBIBYTE, 1));
	fixture.write("source\\y.bin", &data(KIBIBYTE, 2));
	fixture.create_directory("source\\c\\d");
	fixture.pack();

	let archive = fixture.open();
	let statistics = archive.statistics();

	let expected = Statistics {
		files: 2,
		directories: 5,
		size: 4 * KIBIBYTE as u64,
		packed: statistics.packed,
		blocks: 1,
		unstored: 0,
		archive_size: fs::metadata(fixture.archive()).unwrap().len(),
	};
	assert_eq!(statistics, expected);
}

//! Extracting where files already are, in place of them.

mod common;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, SystemTime};

use common::{Fixture, MEBIBYTE, data, failed_paths};

const SHARE_WITH_NO_ONE: u32 = 0;

#[test]
fn a_small_file_takes_the_place_of_an_existing_one() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.txt", b"archived");
	fixture.write("source\\new.txt", b"archived too");
	fixture.pack();
	fixture.write("extracted\\source\\existing.txt", b"already here");

	let failures = fixture.extract_all_replacing();

	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

/// The names of every length modulo four: the name follows the fixed part of the
/// structure that renames a file, and its end falls on every place in a word.
#[test]
fn files_of_names_of_every_length_take_the_place_of_existing_ones() {
	let fixture = Fixture::new();
	let names = ["a.txt", "ab.txt", "abc.txt", "abcd.txt"];
	for name in names {
		fixture.write(&format!("source\\{name}"), b"archived");
		fixture.write(&format!("extracted\\source\\{name}"), b"already here");
	}
	fixture.pack();

	let failures = fixture.extract_all_replacing();

	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_large_file_takes_the_place_of_an_existing_one() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.bin", &data(9 * MEBIBYTE, 1));
	fixture.pack();
	fixture.write("extracted\\source\\existing.bin", b"already here");

	let failures = fixture.extract_all_replacing();

	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_file_takes_the_place_of_a_read_only_one() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.txt", b"archived");
	fixture.pack();
	let existing = fixture.write("extracted\\source\\existing.txt", b"already here");
	let mut permissions = fs::metadata(&existing).unwrap().permissions();
	permissions.set_readonly(true);
	fs::set_permissions(&existing, permissions).unwrap();

	let failures = fixture.extract_all_replacing();

	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_replacing_file_keeps_its_modification_time() {
	let fixture = Fixture::new();
	let source = fixture.write("source\\existing.txt", b"archived");
	let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
	File::options()
		.write(true)
		.open(&source)
		.unwrap()
		.set_modified(modified)
		.unwrap();
	fixture.pack();
	let existing = fixture.write("extracted\\source\\existing.txt", b"already here");

	fixture.extract_all_replacing();

	assert_eq!(
		fs::metadata(existing).unwrap().modified().unwrap(),
		modified
	);
}

#[test]
fn a_file_in_use_is_kept_and_reported_with_no_file_left_behind() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.txt", b"archived");
	fixture.pack();
	let existing = fixture.write("extracted\\source\\existing.txt", b"already here");
	let _in_use = OpenOptions::new()
		.read(true)
		.share_mode(SHARE_WITH_NO_ONE)
		.open(&existing)
		.unwrap();

	let failures = fixture.extract_all_replacing();

	assert_eq!(failed_paths(&failures), ["source\\existing.txt"]);
	let left: Vec<_> = fs::read_dir(fixture.path("extracted\\source"))
		.unwrap()
		.map(|entry| entry.unwrap().file_name())
		.collect();
	assert_eq!(left, ["existing.txt"]);
}

#[test]
fn a_folder_where_a_file_goes_is_kept_and_reported() {
	let fixture = Fixture::new();
	fixture.write("source\\existing.txt", b"archived");
	fixture.pack();
	fixture.create_directory("extracted\\source\\existing.txt");

	let failures = fixture.extract_all_replacing();

	assert_eq!(failed_paths(&failures), ["source\\existing.txt"]);
	assert!(fixture.path("extracted\\source\\existing.txt").is_dir());
}

//! Adding files to an existing archive.

mod common;

use std::fs;

use common::{Fixture, MEBIBYTE, data};
use paka::{Error, Progress};

fn add(fixture: &Fixture, sources: &[&str]) {
	fixture
		.add_sources(sources, &Progress::new())
		.expect("adding succeeds");
}

#[test]
fn added_files_are_extracted_with_the_archived_ones() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	fixture.write("extra\\added.txt", b"added");

	add(&fixture, &["extra"]);
	fixture.extract_all();

	assert_eq!(
		fs::read(fixture.path("extracted\\source\\kept.txt")).unwrap(),
		b"kept"
	);
	assert_eq!(
		fs::read(fixture.path("extracted\\extra\\added.txt")).unwrap(),
		b"added"
	);
}

#[test]
fn an_added_file_takes_the_place_of_the_archived_one_with_its_path() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"old");
	fixture.pack();
	fixture.write("source\\file.txt", b"new contents");

	add(&fixture, &["source"]);
	fixture.extract_all();

	assert_eq!(fixture.open().file_count(), 1);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn added_large_files_are_extracted_from_their_own_blocks() {
	let fixture = Fixture::new();
	fixture.write("source\\large.bin", &data(9 * MEBIBYTE, 1));
	fixture.pack();
	fixture.write("source\\larger.bin", &data(13 * MEBIBYTE, 2));

	add(&fixture, &["source"]);
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_cancelled_addition_leaves_the_archive_as_it_was() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	let archived = fs::read(fixture.archive()).unwrap();
	fixture.write("extra\\added.txt", b"added");
	let progress = Progress::new();
	progress.cancel();

	let added = fixture.add_sources(&["extra"], &progress);

	assert!(matches!(added, Err(Error::Cancelled)));
	assert_eq!(fs::read(fixture.archive()).unwrap(), archived);
}

#[test]
fn adding_to_a_file_that_is_not_an_archive_leaves_it_as_it_was() {
	let fixture = Fixture::new();
	fixture.write("archive.paka", b"not an archive");
	fixture.write("extra\\added.txt", b"added");

	let added = fixture.add_sources(&["extra"], &Progress::new());

	assert!(matches!(added, Err(Error::Corrupt(_))));
	assert_eq!(fs::read(fixture.archive()).unwrap(), b"not an archive");
}

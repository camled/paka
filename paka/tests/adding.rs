//! Adding files to an existing archive.

mod common;

use std::fs::{self, File};
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use common::{DEFAULT_CODEC, Fixture, MEBIBYTE, data, fixed, fixed_codec};
use paka::{Archive, Codec, CodecSetting, Error, IoAction, Lzma2Level, PackOptions, Progress};
use windows_sys::Win32::Storage::FileSystem::LockFile;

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
fn a_file_added_where_the_archive_has_a_link_takes_its_place() {
	let fixture = Fixture::new();
	fixture.write("source\\target\\file.txt", b"contents");
	fixture.create_junction("source\\entry", "source\\target");
	fixture.pack();
	fs::remove_dir(fixture.path("source\\entry")).unwrap();
	fixture.write("source\\entry", b"a file");

	add(&fixture, &["source"]);
	let failures = fixture.extract_all();

	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\entry")).unwrap(),
		b"a file"
	);
}

#[test]
fn a_link_added_where_the_archive_has_a_file_takes_its_place() {
	let fixture = Fixture::new();
	fixture.write("source\\target\\file.txt", b"contents");
	fixture.write("source\\entry", b"a file");
	fixture.pack();
	fs::remove_file(fixture.path("source\\entry")).unwrap();
	fixture.create_junction("source\\entry", "source\\target");

	add(&fixture, &["source"]);
	let failures = fixture.extract_all();

	assert!(failures.is_empty(), "{failures:?}");
	assert!(is_link(&fixture.path("extracted\\source\\entry")));
}

#[test]
fn a_link_added_where_the_archive_has_a_link_named_in_another_case_takes_its_place() {
	let fixture = Fixture::new();
	fixture.write("source\\first\\first.txt", b"first");
	fixture.write("source\\second\\second.txt", b"second");
	fixture.create_junction("source\\Entry", "source\\first");
	fixture.pack();
	fs::remove_dir(fixture.path("source\\Entry")).unwrap();
	fixture.create_junction("source\\entry", "source\\second");

	add(&fixture, &["source"]);
	let failures = fixture.extract_all();

	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\entry\\second.txt")).unwrap(),
		b"second"
	);
}

fn is_link(path: &Path) -> bool {
	let entry = fs::symlink_metadata(path).expect("the entry was extracted");
	entry.file_type().is_symlink()
}

#[test]
fn files_added_with_zstd_to_lzma2_blocks_are_extracted_with_the_archived_ones() {
	assert_mixed_codecs_extract(lzma2(), PackOptions::default());
}

#[test]
fn files_added_with_lzma2_to_zstd_blocks_are_extracted_with_the_archived_ones() {
	assert_mixed_codecs_extract(PackOptions::default(), lzma2());
}

#[test]
fn statistics_tell_the_bytes_every_codec_compressed() {
	let codecs = packed_with_zstd_and_added_with_lzma2().statistics().codecs;

	let bytes: Vec<_> = codecs.iter().map(|used| (used.codec, used.bytes)).collect();
	assert_eq!(
		bytes,
		[
			(Codec::Zstd, MEBIBYTE as u64),
			(Codec::Lzma2, 2 * MEBIBYTE as u64)
		]
	);
}

#[test]
fn statistics_tell_what_every_codec_packed_its_bytes_to() {
	let statistics = packed_with_zstd_and_added_with_lzma2().statistics();

	let packed: u64 = statistics.codecs.iter().map(|used| used.packed_bytes).sum();
	assert_eq!(packed, statistics.packed);
}

/// An archive of 1 MiB packed with zstd, and 2 MiB added with LZMA2.
fn packed_with_zstd_and_added_with_lzma2() -> Archive {
	let fixture = Fixture::new();
	fixture.write("source\\kept.bin", &data(MEBIBYTE, 1));
	fixture.pack_with(&fixed_codec(DEFAULT_CODEC));
	fixture.write("extra\\added.bin", &data(2 * MEBIBYTE, 2));
	fixture
		.add_sources_with(&["extra"], &lzma2(), &Progress::new())
		.expect("adding succeeds");
	fixture.open()
}

fn lzma2() -> PackOptions {
	fixed_codec(CodecSetting::Lzma2(Lzma2Level::Fast))
}

/// Packs a file with one setting, adds another with the other, and extracts both.
fn assert_mixed_codecs_extract(packed_with: PackOptions, added_with: PackOptions) {
	let fixture = Fixture::new();
	fixture.write("source\\kept.bin", &data(MEBIBYTE, 1));
	fixture.pack_with(&packed_with);
	fixture.write("extra\\added.bin", &data(MEBIBYTE, 2));

	fixture
		.add_sources_with(&["extra"], &added_with, &Progress::new())
		.expect("adding succeeds");
	fixture.extract_all();

	assert_eq!(
		fs::read(fixture.path("extracted\\source\\kept.bin")).unwrap(),
		data(MEBIBYTE, 1)
	);
	assert_eq!(
		fs::read(fixture.path("extracted\\extra\\added.bin")).unwrap(),
		data(MEBIBYTE, 2)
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
fn an_added_file_takes_the_place_of_the_archived_one_with_its_path_in_another_case() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"old");
	fixture.pack();
	fixture.write("other\\SOURCE\\FILE.TXT", b"new contents");

	add(&fixture, &["other\\SOURCE"]);

	let archive = fixture.open();
	assert_eq!(archive.file_count(), 1);
	assert_eq!(archive.entry(0).path, "SOURCE\\FILE.TXT");
}

#[test]
fn an_added_file_where_the_archive_has_a_folder_is_rejected_and_leaves_it_as_it_was() {
	let fixture = Fixture::new();
	fixture.write("source\\x\\inner.txt", b"archived");
	fixture.pack();
	let archived = fs::read(fixture.archive()).unwrap();
	fixture.write("other\\source\\x", b"added");

	let added = fixture.add_sources(&["other\\source"], &Progress::new());

	assert!(matches!(added, Err(Error::Invalid(_))));
	assert_eq!(fs::read(fixture.archive()).unwrap(), archived);
}

#[test]
fn adding_while_another_program_writes_the_archive_is_refused_and_leaves_it_as_it_was() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	let archived = fs::read(fixture.archive()).unwrap();
	fixture.write("extra\\added.txt", b"added");
	let other_writer = fs::OpenOptions::new()
		.write(true)
		.open(fixture.archive())
		.unwrap();

	let added = fixture.add_sources(&["extra"], &Progress::new());
	drop(other_writer);

	assert!(matches!(added, Err(Error::Io { .. })));
	assert_eq!(fs::read(fixture.archive()).unwrap(), archived);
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
fn a_failed_write_stops_the_blocks_still_compressed_and_leaves_the_archive_as_it_was() {
	let fixture = Fixture::new();
	let slow = CodecSetting::Lzma2(Lzma2Level::Maximum);
	let options = fixed(slow, 8 * MEBIBYTE as u32);
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack_with(&options);
	let archived = fs::read(fixture.archive()).unwrap();
	fixture.write("extra\\large.bin", &data(16 * MEBIBYTE, 1));
	fixture.write("extra\\small.txt", b"small");
	let progress = Progress::new();

	let locked = lock_end(&fixture.archive());
	let added = fixture.add_sources_with(&["extra"], &options, &progress);
	drop(locked);

	let is_failed_write = |error: &Error| {
		matches!(
			error,
			Error::Io {
				action: IoAction::Write(_),
				..
			}
		)
	};
	assert!(added.is_err_and(|error| is_failed_write(&error)));
	let compressed: u32 = progress.settings().iter().map(|used| used.blocks).sum();
	assert_eq!(compressed, 1, "only the block that was not written");
	assert_eq!(fs::read(fixture.archive()).unwrap(), archived);
}

/// Keeps everyone else from writing after the end of the file until it is dropped.
fn lock_end(path: &Path) -> File {
	let file = File::open(path).unwrap();
	let end = file.metadata().unwrap().len() as u32;
	// SAFETY: the handle is open.
	let is_locked = unsafe { LockFile(file.as_raw_handle(), end, 0, u32::MAX, 0) };
	assert_ne!(is_locked, 0);
	file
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

#[test]
fn an_archive_after_an_interrupted_addition_holds_what_it_held_before() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	append_unfinished_data(&fixture);

	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn an_unfinished_addition_shows_until_files_are_added_again() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	let is_unfinished = || Archive::has_unfinished_addition(&fixture.archive()).unwrap();
	assert!(!is_unfinished());

	append_unfinished_data(&fixture);
	assert!(is_unfinished());

	fixture.write("extra\\added.txt", b"added");
	add(&fixture, &["extra"]);
	assert!(!is_unfinished());
}

#[test]
fn adding_after_an_interrupted_addition_drops_what_it_left() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.txt", b"kept");
	fixture.pack();
	append_unfinished_data(&fixture);
	fixture.write("extra\\added.txt", b"added");

	add(&fixture, &["extra"]);

	let archive_size = fixture.open().statistics().archive_size;
	assert_eq!(fs::metadata(fixture.archive()).unwrap().len(), archive_size);
	fixture.extract_all();
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

/// Leaves the archive as adding files does when it is interrupted: with data after
/// the end its header gives.
fn append_unfinished_data(fixture: &Fixture) {
	let mut archive = fs::OpenOptions::new()
		.append(true)
		.open(fixture.archive())
		.unwrap();
	archive.write_all(&data(MEBIBYTE, 3)).unwrap();
}

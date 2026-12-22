//! Listing, searching and extracting a part of an archive.

mod common;

use std::fs::{self, File};
use std::os::windows::fs::MetadataExt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use common::{DEFAULT_CODEC, Fixture, KIBIBYTE, MEBIBYTE, data, fixed};
use paka::{Archive, ContentReader, Progress, Statistics};

/// Seconds between 1601-01-01, where FILETIME starts, and the Unix epoch.
const FILETIME_EPOCH_OFFSET: u64 = 11_644_473_600;
const FILETIME_UNITS_PER_SECOND: u64 = 10_000_000;

fn paths(archive: &Archive, files: impl Iterator<Item = u32>) -> Vec<String> {
	let paths = files.map(|file| archive.entry(file).path);
	paths.map(|path| path.to_string()).collect()
}

fn all_paths(archive: &Archive) -> Vec<String> {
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
fn an_entry_tells_the_creation_time() {
	let fixture = Fixture::new();
	let seconds = 1_400_000_000;
	let created = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
	fixture.write("source\\file.bin", b"contents");
	fixture.set_created("source\\file.bin", created);
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		archive.entry(0).created,
		(seconds + FILETIME_EPOCH_OFFSET) * FILETIME_UNITS_PER_SECOND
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
fn find_ending_matches_only_the_end_of_the_path() {
	let fixture = Fixture::new();
	for name in ["lib.SO", "alarm.sound", "lib.so.1", "parts.so\\readme"] {
		fixture.write(&format!("source\\{name}"), b"x");
	}
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.find_ending(".so")),
		["source\\lib.SO"]
	);
}

#[test]
fn find_matches_a_fragment_that_runs_from_a_folder_into_a_name() {
	let fixture = Fixture::new();
	for name in [
		"app\\main.rs",
		"app\\other.rs",
		"apple\\main.rs",
		"happ\\main.txt",
	] {
		fixture.write(&format!("source\\{name}"), b"x");
	}
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.find("APP\\ma")),
		["source\\app\\main.rs", "source\\happ\\main.txt"]
	);
	assert_eq!(
		paths(&archive, archive.find("source\\app\\")),
		["source\\app\\main.rs", "source\\app\\other.rs"]
	);
	assert_eq!(
		paths(&archive, archive.find("\\other")),
		["source\\app\\other.rs"]
	);
}

#[test]
fn find_ending_matches_an_ending_that_names_a_folder_too() {
	let fixture = Fixture::new();
	for name in [
		"app\\main.rs",
		"app\\xmain.rs",
		"apps\\main.rs",
		"zapp\\main.rs",
	] {
		fixture.write(&format!("source\\{name}"), b"x");
	}
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(
		paths(&archive, archive.find_ending("APP\\main.rs")),
		["source\\app\\main.rs", "source\\zapp\\main.rs"]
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
fn the_empty_directory_path_stands_for_the_whole_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", b"x");
	fixture.write("source\\deep\\b.txt", b"x");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(archive.directory("\\"), 0..archive.file_count());
	let selection = archive.select_paths(&["\\"]).unwrap();
	assert_eq!(selection, archive.select_all());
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
fn a_directory_tells_its_time_and_attributes() {
	let fixture = Fixture::new();
	fixture.write("source\\hidden\\file.txt", b"contents");
	fixture.hide("source\\hidden");
	let source = fs::metadata(fixture.path("source\\hidden")).unwrap();
	fixture.pack();

	let stamp = fixture.open().directory_stamp("source/hidden").unwrap();

	assert_eq!(stamp.created, source.creation_time());
	assert_eq!(stamp.modified, source.last_write_time());
	assert_eq!(stamp.attributes, source.file_attributes());
}

#[test]
fn a_directory_that_is_not_archived_tells_nothing() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", b"x");
	fixture.pack();

	assert_eq!(fixture.open().directory_stamp("source\\a.txt"), None);
}

#[test]
fn the_directories_below_a_path_are_listed_with_the_empty_ones() {
	let fixture = Fixture::new();
	fixture.write("source\\full\\file.txt", b"contents");
	fixture.create_directory("source\\empty\\inner");
	fixture.pack();

	let archive = fixture.open();
	let listed: Vec<&str> = archive.listed_directories("source/empty/").collect();

	assert_eq!(listed, ["source\\empty", "source\\empty\\inner"]);
}

#[test]
fn a_directory_whose_name_continues_that_of_another_is_not_listed_below_it() {
	let fixture = Fixture::new();
	for directory in ["source\\a\\c", "source\\a b", "source\\ab"] {
		fixture.create_directory(directory);
	}
	fixture.pack();

	let archive = fixture.open();
	let listed: Vec<&str> = archive.listed_directories("source\\a").collect();

	assert_eq!(listed, ["source\\a", "source\\a\\c"]);
}

#[test]
fn selections_extract_together_what_each_of_them_selects() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", b"a");
	fixture.write("source\\b.txt", b"b");
	fixture.write("source\\docs\\c.txt", b"c");
	fixture.create_directory("source\\empty");
	fixture.pack();
	let archive = fixture.open();
	let paths = ["source\\empty", "source\\a.txt"];
	let named = archive
		.select_paths(&paths)
		.expect("the paths are archived");
	let numbered = archive.select_files(archive.directory("source\\docs"));

	let selection = numbered.with(named);

	let extracted = archive.extract(&selection, &fixture.extract_options(), &Progress::new());
	assert!(extracted.expect("extracting succeeds").is_empty());
	let extracted = fixture.path("extracted\\source");
	assert!(extracted.join("a.txt").is_file());
	assert!(extracted.join("docs\\c.txt").is_file());
	assert!(extracted.join("empty").is_dir());
	assert!(!extracted.join("b.txt").exists());
}

/// Packs two files of the same length that share a block; returns the packed bytes
/// that extracting the paths counts.
fn packed_bytes_of_extracting(paths: &[&str]) -> u64 {
	let fixture = Fixture::new();
	fixture.write("source\\wanted.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\neighbour.txt", &data(10 * KIBIBYTE, 2));
	fixture.pack();
	let archive = fixture.open();
	let selection = archive.select_paths(paths).expect("the paths are archived");
	let progress = Progress::new();
	let extracted = archive.extract(&selection, &fixture.extract_options(), &progress);
	extracted.expect("extracting succeeds");
	progress.counters().packed_bytes
}

#[test]
fn extracting_one_of_two_files_of_a_block_counts_half_of_its_packed_bytes() {
	let whole = packed_bytes_of_extracting(&["source"]);

	let part = packed_bytes_of_extracting(&["source\\wanted.txt"]);

	assert_eq!(part, whole / 2);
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
fn a_file_with_blocks_of_its_own_has_the_packed_size_of_its_blocks() {
	let fixture = Fixture::new();
	fixture.write("source\\large.bin", &data(5 * MEBIBYTE, 1));
	fixture.pack();

	let archive = fixture.open();

	let packed = archive.statistics().packed;
	assert_eq!(archive.packed_size(0), packed);
}

#[test]
fn files_sharing_a_block_have_packed_sizes_in_proportion_to_their_sizes() {
	let fixture = Fixture::new();
	fixture.write("source\\a.bin", &data(30 * KIBIBYTE, 1));
	fixture.write("source\\b.bin", &data(10 * KIBIBYTE, 2));
	fixture.pack();

	let archive = fixture.open();

	let packed = archive.statistics().packed;
	assert_eq!(archive.packed_size(0), packed * 3 / 4);
	assert_eq!(archive.packed_size(1), packed / 4);
}

#[test]
fn an_empty_file_alone_in_a_block_has_a_packed_size_of_zero() {
	let fixture = Fixture::new();
	fixture.write("source\\empty.txt", b"");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(archive.packed_size(0), 0);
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
		links: 0,
		size: 4 * KIBIBYTE as u64,
		packed: statistics.packed,
		blocks: 1,
		largest_block: 4 * KIBIBYTE as u32,
		unstored: 0,
		duplicates: 0,
		duplicate_size: 0,
		archive_size: fs::metadata(fixture.archive()).unwrap().len(),
		codecs: statistics.codecs.clone(),
		modified: statistics.modified.clone(),
		has_unknown_sections: false,
	};
	assert_eq!(statistics, expected);
}

#[test]
fn statistics_tell_when_the_files_were_modified_from_the_earliest_to_the_latest() {
	let fixture = Fixture::new();
	for (name, seconds) in [
		("a.bin", 1_600_000_000),
		("b.bin", 1_500_000_000),
		("c.bin", 1_700_000_000),
	] {
		let path = fixture.write(&format!("source\\{name}"), &data(KIBIBYTE, 1));
		let file = File::options().write(true).open(path).unwrap();
		file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
			.unwrap();
	}
	fixture.pack();

	let archive = fixture.open();

	let filetime = |seconds: u64| (seconds + FILETIME_EPOCH_OFFSET) * FILETIME_UNITS_PER_SECOND;
	assert_eq!(
		archive.statistics().modified,
		Some(filetime(1_500_000_000)..=filetime(1_700_000_000))
	);
}

/// The whole contents of a file, read the way a stream is read.
fn read_whole(reader: &mut ContentReader, file: u32) -> Vec<u8> {
	let mut contents = Vec::new();
	let mut buffer = vec![0; MEBIBYTE];
	loop {
		let position = contents.len() as u64;
		let len = reader
			.read(file, position, &mut buffer)
			.expect("the file can be read");
		if len == 0 {
			return contents;
		}
		contents.extend_from_slice(&buffer[..len]);
	}
}

fn content_reader(fixture: &Fixture) -> ContentReader {
	ContentReader::new(Arc::new(fixture.open())).expect("a reader can be made")
}

#[test]
fn a_content_reader_gives_the_files_that_share_a_block() {
	let fixture = Fixture::new();
	fixture.write(r"source\a.txt", b"first");
	fixture.write(r"source\b.txt", b"second");
	fixture.pack();
	let mut reader = content_reader(&fixture);

	let contents = [read_whole(&mut reader, 0), read_whole(&mut reader, 1)];

	assert_eq!(contents, [b"first".to_vec(), b"second".to_vec()]);
}

#[test]
fn a_content_reader_gives_a_large_file_across_its_blocks() {
	let fixture = Fixture::new();
	let large = data(9 * MEBIBYTE + 5, 3);
	fixture.write(r"source\large.bin", &large);
	fixture.pack();

	let contents = read_whole(&mut content_reader(&fixture), 0);

	assert_eq!(contents, large);
}

#[test]
fn a_content_reader_gives_nothing_past_the_end_of_a_file() {
	let fixture = Fixture::new();
	fixture.write(r"source\a.txt", b"first");
	fixture.pack();
	let mut buffer = [0; 8];

	let len = content_reader(&fixture).read(0, 5, &mut buffer).unwrap();

	assert_eq!(len, 0);
}

#[test]
fn a_copy_of_a_file_names_the_file_as_its_original() {
	let fixture = Fixture::new();
	let contents = data(100 * KIBIBYTE, 1);
	fixture.write(r"source\a.bin", &contents);
	fixture.write(r"source\b.bin", &contents);
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(archive.original(1), Some(0));
}

#[test]
fn a_file_with_contents_of_its_own_has_no_original() {
	let fixture = Fixture::new();
	fixture.write(r"source\a.bin", &data(100 * KIBIBYTE, 1));
	fixture.write(r"source\b.bin", &data(100 * KIBIBYTE, 2));
	fixture.pack();

	let archive = fixture.open();

	assert_eq!([archive.original(0), archive.original(1)], [None, None]);
}

#[test]
fn empty_files_have_no_original() {
	let fixture = Fixture::new();
	fixture.write(r"source\a.txt", b"");
	fixture.write(r"source\b.txt", b"");
	fixture.pack();

	let archive = fixture.open();

	assert_eq!(archive.original(1), None);
}

#[test]
fn statistics_count_the_duplicates_and_their_size() {
	let fixture = Fixture::new();
	let contents = data(100 * KIBIBYTE, 1);
	for name in ["a.bin", "b.bin", "c.bin"] {
		fixture.write(&format!(r"source\{name}"), &contents);
	}
	fixture.pack();

	let statistics = fixture.open().statistics();

	let duplicates = (statistics.duplicates, statistics.duplicate_size);
	assert_eq!(duplicates, (2, 200 * KIBIBYTE as u64));
}

#[test]
fn threads_beyond_the_blocks_take_no_more_memory_to_extract() {
	let fixture = Fixture::new();
	fixture.write("source\\file.bin", &data(3 * MEBIBYTE, 1));
	fixture.pack_with(&fixed(DEFAULT_CODEC, MEBIBYTE as u32));
	let archive = fixture.open();

	let memory = archive.extract_memory(&archive.select_all());

	assert!(memory.bytes(2) < memory.bytes(3));
	assert_eq!(memory.bytes(3), memory.bytes(8));
}

#[test]
fn extracting_a_small_file_takes_less_memory_than_the_whole_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\large.bin", &data(4 * MEBIBYTE, 1));
	fixture.write("source\\small.txt", b"small");
	fixture.pack_with(&fixed(DEFAULT_CODEC, 4 * MEBIBYTE as u32));
	let archive = fixture.open();
	let small = archive.select_files([1]);

	let memory = archive.extract_memory(&small);

	assert!(memory.bytes(1) < archive.extract_memory(&archive.select_all()).bytes(1));
}

//! Packing and then extracting gives back what was packed.

mod common;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{DEFAULT_CODEC, Fixture, KIBIBYTE, MEBIBYTE, data, fixed, fixed_codec};
use paka::{CodecSetting, Lzma2Level, PackOptions};

/// Files up to this size share blocks; larger ones get blocks of their own.
const SHARED_LIMIT: usize = 4 * MEBIBYTE;
/// Size of the blocks of a large file.
const CHUNK: usize = 4 * MEBIBYTE;

/// Words drawn from a small vocabulary: unlike evenly random letters, this is
/// something a stronger level compresses better.
fn text(len: usize) -> Vec<u8> {
	const VOCABULARY: u64 = 200;
	const LONGEST_WORD: u64 = 9;
	let word = |number: u64| data(3 + (number % LONGEST_WORD) as usize, number + 1);
	let numbers = data(len, 1).into_iter().scan(0u64, |state, letter| {
		*state = state.wrapping_mul(31).wrapping_add(u64::from(letter));
		Some(*state % VOCABULARY)
	});
	let letters = numbers.flat_map(|number| word(number).into_iter().chain(*b" "));
	letters.take(len).collect()
}

/// The path in the form that Win32 takes literally: in any other form it opens a
/// device instead of a file named like one.
fn literal(path: &Path) -> PathBuf {
	PathBuf::from(format!(r"\\?\{}", path.display()))
}

#[test]
fn small_files_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	fixture.write("source\\empty.bin", b"");
	fixture.write("source\\one byte.bin", b"x");
	fixture.write("source\\nested\\deeper\\text.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\nested\\other.txt", &data(300 * KIBIBYTE, 2));

	fixture.pack();
	let failures = fixture.extract_all();

	assert!(failures.is_empty());
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_in_many_nested_directories_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	for number in 0..60u64 {
		let (outer, middle, inner) = (number % 3, number % 4, number % 5);
		let path = format!("source\\{outer}\\{middle}\\{inner}\\file {number}.txt");
		fixture.write(&path, &data(KIBIBYTE, number));
	}

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_filling_several_shared_blocks_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	for number in 0..24 {
		let contents = data(400 * KIBIBYTE, number);
		fixture.write(&format!("source\\file {number}.bin"), &contents);
	}

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_around_the_shared_block_limit_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	fixture.write("source\\below.bin", &data(SHARED_LIMIT - 1, 1));
	fixture.write("source\\exact.bin", &data(SHARED_LIMIT, 2));
	fixture.write("source\\above.bin", &data(SHARED_LIMIT + 1, 3));

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_of_one_and_of_several_chunks_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	fixture.write("source\\one chunk.bin", &data(CHUNK, 1));
	fixture.write("source\\chunk and a byte.bin", &data(CHUNK + 1, 2));
	fixture.write(
		"source\\three chunks.bin",
		&data(2 * CHUNK + 5 * KIBIBYTE, 3),
	);

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_around_a_block_size_other_than_the_default_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	for (number, len) in [
		1,
		32 * KIBIBYTE - 1,
		32 * KIBIBYTE,
		32 * KIBIBYTE + 1,
		100 * KIBIBYTE + 1,
	]
	.into_iter()
	.enumerate()
	{
		fixture.write(&format!("source\\{number}.bin"), &data(len, number as u64));
	}
	let options = fixed(DEFAULT_CODEC, 32 * KIBIBYTE as u32);

	let summary = fixture.pack_with(&options);
	fixture.extract_all();

	// One shared block of the two short files, then 1 + 2 + 4 blocks of the others.
	assert_eq!(summary.blocks, 8);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_of_several_types_in_one_directory_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	for number in 0..40u64 {
		let extension = ["txt", "bin", "rs"][number as usize % 3];
		let path = format!("source\\{}\\file {number}.{extension}", number % 4);
		fixture.write(&path, &data(300 * KIBIBYTE, number));
	}
	fixture.write("source\\no extension", &data(KIBIBYTE, 40));

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_with_the_same_contents_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	let small = data(100 * KIBIBYTE, 1);
	let large = data(2 * CHUNK + KIBIBYTE, 2);
	fixture.write("source\\small.txt", &small);
	fixture.write("source\\copies\\small copy.bin", &small);
	fixture.write(
		"source\\other of the same length.txt",
		&data(small.len(), 3),
	);
	fixture.write("source\\large.bin", &large);
	fixture.write("source\\copies\\large copy.dat", &large);
	fixture.write("source\\copies\\another large copy.bin", &large);

	let summary = fixture.pack();
	let failures = fixture.extract_all();

	assert!(failures.is_empty());
	assert_eq!(summary.files, 6);
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_with_the_same_contents_are_stored_once() {
	let once = Fixture::new();
	let twice = Fixture::new();
	let contents = data(CHUNK + KIBIBYTE, 1);
	once.write("source\\file.bin", &contents);
	twice.write("source\\file.bin", &contents);
	twice.write("source\\copy.bin", &contents);

	let single = once.pack().archive_bytes;
	let doubled = twice.pack().archive_bytes;

	assert!(
		doubled < single + single / 10,
		"{doubled} is not close to {single}"
	);
}

#[test]
fn empty_directories_are_restored() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"contents");
	fixture.create_directory("source\\empty");
	fixture.create_directory("source\\nested\\empty too");

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn non_ascii_names_are_restored() {
	let fixture = Fixture::new();
	fixture.write("source\\zażółć gęślą\\jaźń.txt", b"pchnij w te lodz jeza");
	fixture.write("source\\日本語.txt", b"nihongo");

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn paths_longer_than_the_classic_windows_limit_are_restored() {
	let fixture = Fixture::new();
	let long_name = "a".repeat(120);
	let relative = format!("source\\{long_name}\\{long_name}\\{long_name}\\file.txt");
	fixture.write(&relative, b"deep");

	fixture.pack();
	fixture.extract_all();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn files_named_like_devices_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	fixture.create_directory("source");
	let small = data(KIBIBYTE, 1);
	let large = data(CHUNK + 1, 2);
	fs::write(literal(&fixture.path("source\\nul")), &small).unwrap();
	fs::write(literal(&fixture.path("source\\con")), &large).unwrap();

	fixture.pack();
	fixture.extract_all();

	let restored = |relative| fs::read(literal(&fixture.path(relative))).unwrap();
	assert_eq!(restored("extracted\\source\\nul"), small);
	assert!(restored("extracted\\source\\con") == large);
}

#[test]
fn the_modification_time_is_restored() {
	let fixture = Fixture::new();
	let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
	let small = fixture.write("source\\small.txt", b"contents");
	let large = fixture.write("source\\large.bin", &data(CHUNK + 1, 1));
	for path in [small, large] {
		let file = File::options().write(true).open(path).unwrap();
		file.set_modified(modified).unwrap();
	}

	fixture.pack();
	fixture.extract_all();

	for name in ["small.txt", "large.bin"] {
		let extracted = fixture.path("extracted\\source").join(name);
		assert_eq!(
			fs::metadata(extracted).unwrap().modified().unwrap(),
			modified
		);
	}
}

#[test]
fn the_read_only_attribute_is_restored() {
	let fixture = Fixture::new();
	let read_only = fixture.write("source\\read only.txt", b"contents");
	fixture.write("source\\writable.txt", b"contents");
	let mut permissions = fs::metadata(&read_only).unwrap().permissions();
	permissions.set_readonly(true);
	fs::set_permissions(&read_only, permissions).unwrap();

	fixture.pack();
	fixture.extract_all();

	let is_read_only = |name: &str| {
		let extracted = fixture.path("extracted\\source").join(name);
		fs::metadata(extracted).unwrap().permissions().readonly()
	};
	assert!(is_read_only("read only.txt"));
	assert!(!is_read_only("writable.txt"));
}

#[test]
fn the_fastest_and_the_strongest_settings_restore_the_same_data() {
	let zstd = |level| CodecSetting::Zstd { level, long: false };
	let settings = [
		zstd(*paka::ZSTD_LEVELS.start()),
		zstd(*paka::ZSTD_LEVELS.end()),
		CodecSetting::Lzma2(Lzma2Level::Fast),
		CodecSetting::Lzma2(Lzma2Level::Maximum),
	];
	for codec in settings {
		let fixture = Fixture::new();
		fixture.write("source\\small.txt", &data(50 * KIBIBYTE, 1));
		fixture.write("source\\large.bin", &data(SHARED_LIMIT + KIBIBYTE, 2));
		fixture.pack_with(&fixed_codec(codec));
		fixture.extract_all();

		assert_eq!(fixture.extracted_tree(), fixture.source_tree(), "{codec}");
	}
}

#[test]
fn a_stronger_level_makes_a_smaller_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\text.txt", &text(2 * MEBIBYTE));
	let with_level = |level| fixed_codec(CodecSetting::Zstd { level, long: false });

	let fast = fixture.pack_with(&with_level(1)).archive_bytes;
	fs::remove_file(fixture.archive()).unwrap();
	let strong = fixture.pack_with(&with_level(19)).archive_bytes;

	assert!(strong < fast, "{strong} is not below {fast}");
}

#[test]
fn long_distance_matching_finds_repeats_beyond_the_window_of_the_level() {
	let fixture = Fixture::new();
	let half = data(2 * MEBIBYTE, 1);
	fixture.write("source\\twice.bin", &[&half[..], &half[..]].concat());
	let with_long_distance = |long| fixed_codec(CodecSetting::Zstd { level: 1, long });

	let near = fixture.pack_with(&with_long_distance(false)).archive_bytes;
	fs::remove_file(fixture.archive()).unwrap();
	let far = fixture.pack_with(&with_long_distance(true)).archive_bytes;

	assert!(far < near * 3 / 4, "{far} is not well below {near}");
}

#[test]
fn one_thread_restores_the_same_data_as_many() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", &data(50 * KIBIBYTE, 1));
	fixture.write("source\\large.bin", &data(2 * CHUNK + 1, 2));
	let options = PackOptions {
		threads: 1,
		..PackOptions::default()
	};

	fixture.pack_with(&options);
	let archive = fixture.open();
	let extract_options = paka::ExtractOptions {
		threads: 1,
		..fixture.extract_options()
	};
	let selection = archive.select_all();
	let failures = archive.extract(&selection, &extract_options, &paka::Progress::new());

	assert!(failures.unwrap().is_empty());
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn each_source_is_stored_under_its_own_name() {
	let fixture = Fixture::new();
	fixture.write("first\\a.txt", b"a");
	fixture.write("second\\b.txt", b"b");
	fixture.write("single.txt", b"single");

	fixture
		.pack_sources(&["first", "second", "single.txt"], &PackOptions::default())
		.unwrap();
	fixture.extract_all();

	let extracted = common::tree(&fixture.path("extracted"));
	let files = extracted.iter().filter(|(_, contents)| contents.is_some());
	let paths: Vec<_> = files.map(|(path, _)| path.to_str().unwrap()).collect();
	assert_eq!(paths, ["first\\a.txt", "second\\b.txt", "single.txt"]);
}

#[test]
fn the_summary_counts_the_files_and_their_bytes() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", &data(1000, 1));
	fixture.write("source\\b.txt", &data(2000, 2));

	let summary = fixture.pack();

	assert_eq!(summary.files, 2);
	assert_eq!(summary.source_bytes, 3000);
	assert_eq!(
		summary.archive_bytes,
		fs::metadata(fixture.archive()).unwrap().len()
	);
	assert!(summary.failures.is_empty());
}

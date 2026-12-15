//! Packing and then extracting gives back what was packed.

mod common;

use std::fs::{self, File};
use std::io;
use std::os::windows::fs::{MetadataExt, symlink_dir, symlink_file};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{DEFAULT_CODEC, Fixture, KIBIBYTE, MEBIBYTE, data, fixed, fixed_codec, noise};
use paka::{CodecSetting, Lzma2Level, PackOptions};

/// Files up to this size share blocks; larger ones get blocks of their own.
const SHARED_LIMIT: usize = 4 * MEBIBYTE;
/// Size of the blocks of a large file.
const CHUNK: usize = 4 * MEBIBYTE;
/// The attribute of a hidden file or directory.
const HIDDEN: u32 = 2;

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

	fixture.pack_with(&options);
	fixture.extract_all();

	// One shared block of the two short files, then 1 + 2 + 4 blocks of the others.
	assert_eq!(fixture.open().statistics().blocks, 8);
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

	fixture.pack();
	let failures = fixture.extract_all();

	assert!(failures.is_empty());
	assert_eq!(fixture.open().statistics().files, 6);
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
fn a_directory_keeps_its_attributes_and_time() {
	let fixture = Fixture::new();
	fixture.write("source\\hidden\\file.txt", b"contents");
	fixture.hide("source\\hidden");
	let source = fs::metadata(fixture.path("source\\hidden")).unwrap();

	fixture.pack();
	fixture.extract_all();

	let extracted = fs::metadata(fixture.path("extracted\\source\\hidden")).unwrap();
	assert_eq!(extracted.file_attributes() & HIDDEN, HIDDEN);
	assert_eq!(extracted.modified().unwrap(), source.modified().unwrap());
}

#[test]
fn a_directory_of_a_file_extracted_alone_keeps_its_attributes() {
	let fixture = Fixture::new();
	fixture.write("source\\hidden\\file.txt", b"contents");
	fixture.write("source\\hidden\\other.txt", b"other");
	fixture.hide("source\\hidden");

	fixture.pack();
	fixture.extract_paths(&["source\\hidden\\file.txt"]);

	let extracted = fs::metadata(fixture.path("extracted\\source\\hidden")).unwrap();
	assert_eq!(extracted.file_attributes() & HIDDEN, HIDDEN);
}

#[test]
fn a_directory_that_is_there_already_keeps_its_own_attributes() {
	let fixture = Fixture::new();
	fixture.write("source\\hidden\\file.txt", b"contents");
	fixture.hide("source\\hidden");
	fixture.write("extracted\\source\\hidden\\kept.txt", b"kept");

	fixture.pack();
	fixture.extract_all();

	let extracted = fs::metadata(fixture.path("extracted\\source\\hidden")).unwrap();
	assert_eq!(extracted.file_attributes() & HIDDEN, 0);
}

#[test]
fn a_junction_to_a_packed_directory_leads_to_the_extracted_one() {
	let fixture = Fixture::new();
	fixture.write("source\\target\\file.txt", b"contents");
	fixture.create_junction("source\\link", "source\\target");

	fixture.pack();
	let failures = fixture.extract_all();
	fixture.write("extracted\\source\\target\\added.txt", b"added");

	let link = fixture.path("extracted\\source\\link");
	assert!(failures.is_empty(), "{failures:?}");
	assert!(
		fs::symlink_metadata(&link)
			.unwrap()
			.file_type()
			.is_symlink()
	);
	assert_eq!(fs::read(link.join("added.txt")).unwrap(), b"added");
}

#[test]
fn a_junction_to_another_packed_source_leads_to_the_extracted_one() {
	let fixture = Fixture::new();
	fixture.write("second\\file.txt", b"contents");
	fixture.create_directory("first");
	fixture.create_junction("first\\link", "second");

	let packed = fixture.pack_sources(&["first", "second"], &PackOptions::default());
	let failures = fixture.extract_all();
	fixture.write("extracted\\second\\added.txt", b"added");

	let link = fixture.path("extracted\\first\\link");
	assert!(packed.is_ok() && failures.is_empty(), "{failures:?}");
	assert_eq!(fs::read(link.join("added.txt")).unwrap(), b"added");
}

#[test]
fn a_junction_to_a_directory_that_is_not_packed_keeps_its_target() {
	let fixture = Fixture::new();
	fixture.write("outside\\file.txt", b"contents");
	fixture.write("source\\file.txt", b"packed");
	fixture.create_junction("source\\link", "outside");

	fixture.pack();
	let failures = fixture.extract_all();

	let link = fixture.path("extracted\\source\\link");
	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fs::read(link.join("file.txt")).unwrap(), b"contents");
	assert_eq!(fixture.open().file_count(), 1);
}

#[test]
fn a_symbolic_link_to_a_file_is_restored() {
	let fixture = Fixture::new();
	fixture.write("source\\target.txt", b"contents");
	if !is_made(symlink_file("target.txt", fixture.path("source\\link.txt"))) {
		return;
	}

	fixture.pack();
	let failures = fixture.extract_all();

	let link = fixture.path("extracted\\source\\link.txt");
	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fs::read_link(&link).unwrap(), PathBuf::from("target.txt"));
	assert_eq!(fs::read(&link).unwrap(), b"contents");
}

#[test]
fn a_symbolic_link_to_a_directory_is_restored() {
	let fixture = Fixture::new();
	fixture.write("source\\target\\file.txt", b"contents");
	if !is_made(symlink_dir("target", fixture.path("source\\link"))) {
		return;
	}

	fixture.pack();
	let failures = fixture.extract_all();

	let link = fixture.path("extracted\\source\\link");
	assert!(failures.is_empty(), "{failures:?}");
	assert_eq!(fs::read_link(&link).unwrap(), PathBuf::from("target"));
	assert_eq!(fs::read(link.join("file.txt")).unwrap(), b"contents");
}

/// Whether the symbolic link was made. Windows lets only an administrator or a
/// machine in Developer Mode make one: elsewhere the test says that it checks
/// nothing.
fn is_made(link: io::Result<()>) -> bool {
	if let Err(error) = &link {
		eprintln!("No symbolic link can be made here, nothing is checked: {error}");
	}
	link.is_ok()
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
fn the_creation_time_of_a_file_is_restored() {
	let fixture = Fixture::new();
	let created = SystemTime::UNIX_EPOCH + Duration::from_secs(900_000_000);
	fixture.write("source\\small.txt", b"contents");
	fixture.write("source\\large.bin", &data(CHUNK + 1, 1));
	for path in ["source\\small.txt", "source\\large.bin"] {
		fixture.set_created(path, created);
	}

	fixture.pack();
	fixture.extract_all();

	for name in ["small.txt", "large.bin"] {
		let extracted = fixture.path("extracted\\source").join(name);
		assert_eq!(fs::metadata(extracted).unwrap().created().unwrap(), created);
	}
}

#[test]
fn the_creation_time_of_a_directory_is_restored() {
	let fixture = Fixture::new();
	let created = SystemTime::UNIX_EPOCH + Duration::from_secs(900_000_000);
	fixture.write("source\\directory\\file.txt", b"contents");
	fixture.set_created("source\\directory", created);

	fixture.pack();
	fixture.extract_all();

	let extracted = fixture.path("extracted\\source\\directory");
	assert_eq!(fs::metadata(extracted).unwrap().created().unwrap(), created);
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
	let zstd = |level| CodecSetting::Zstd { level };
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
	let with_level = |level| fixed_codec(CodecSetting::Zstd { level });

	let fast = fixture.pack_with(&with_level(1)).archive_bytes;
	fs::remove_file(fixture.archive()).unwrap();
	let strong = fixture.pack_with(&with_level(19)).archive_bytes;

	assert!(strong < fast, "{strong} is not below {fast}");
}

#[test]
fn a_repeat_beyond_the_window_of_the_level_is_found() {
	let fixture = Fixture::new();
	let half = noise(2 * MEBIBYTE, 1);
	fixture.write("source\\twice.bin", &[&half[..], &half[..]].concat());
	let fastest = fixed_codec(CodecSetting::Zstd { level: 1 });

	let packed = fixture.pack_with(&fastest).archive_bytes;

	assert!(packed < 3 * MEBIBYTE as u64, "{packed}");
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
fn the_summary_counts_the_bytes_of_the_files_and_of_the_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", &data(1000, 1));
	fixture.write("source\\b.txt", &data(2000, 2));

	let summary = fixture.pack();

	assert_eq!(summary.source_bytes, 3000);
	assert_eq!(
		summary.archive_bytes,
		fs::metadata(fixture.archive()).unwrap().len()
	);
	assert!(summary.failures.is_empty());
}

/// Two files that hold the same data after different beginnings, each too large to
/// share a block with the other: neither is a copy of the other.
fn files_with_a_shared_part(fixture: &Fixture) -> usize {
	let shared = noise(3 * MEBIBYTE, 1);
	fixture.write("source\\first.bin", &shared);
	fixture.write(
		"source\\second.bin",
		&[noise(10 * KIBIBYTE, 2), shared].concat(),
	);
	3 * MEBIBYTE
}

#[test]
fn files_whose_parts_another_block_stores_are_restored_byte_for_byte() {
	let fixture = Fixture::new();
	files_with_a_shared_part(&fixture);

	fixture.pack_with(&fixed(DEFAULT_CODEC, SHARED_LIMIT as u32));
	let failures = fixture.extract_all();

	assert!(failures.is_empty());
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn the_part_of_a_file_that_another_block_stores_is_stored_once() {
	let fixture = Fixture::new();
	let shared = files_with_a_shared_part(&fixture);

	let summary = fixture.pack_with(&fixed(DEFAULT_CODEC, SHARED_LIMIT as u32));

	assert!(summary.archive_bytes < (shared + shared / 2) as u64);
}

#[test]
fn a_file_alone_is_restored_from_its_block_and_the_one_that_stores_its_part() {
	let fixture = Fixture::new();
	files_with_a_shared_part(&fixture);
	fixture.pack_with(&fixed(DEFAULT_CODEC, SHARED_LIMIT as u32));

	let failures = fixture.extract_paths(&["source\\second.bin"]);

	assert!(failures.is_empty());
	assert_eq!(
		fs::read(fixture.path("extracted\\source\\second.bin")).unwrap(),
		fs::read(fixture.path("source\\second.bin")).unwrap()
	);
}

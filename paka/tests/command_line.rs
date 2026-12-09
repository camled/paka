//! The `paka` program: its output and exit codes.

mod common;

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{Fixture, KIBIBYTE, MEBIBYTE, data};

const PAKA: &str = env!("CARGO_BIN_EXE_paka");
const TIMESTAMP_LEN: usize = "2026-01-31 12:00:00".len();
const POLL_INTERVAL: Duration = Duration::from_millis(2);
const PATIENCE: Duration = Duration::from_secs(60);

fn paka<S: AsRef<OsStr>>(arguments: impl IntoIterator<Item = S>) -> Output {
	let run = Command::new(PAKA).args(arguments).output();
	run.expect("paka can be started")
}

fn stdout(output: &Output) -> &str {
	str::from_utf8(&output.stdout).expect("the output is UTF-8")
}

fn stderr(output: &Output) -> &str {
	str::from_utf8(&output.stderr).expect("the output is UTF-8")
}

/// Packs the `source` directory of the fixture with the program.
fn pack(fixture: &Fixture) -> Output {
	paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
	])
}

/// Whether the directory of the file lists it. A file being deleted cannot be
/// opened, so asking the file itself would not tell.
fn is_listed(path: &Path) -> bool {
	let mut entries = fs::read_dir(path.parent().unwrap()).unwrap();
	entries.any(|entry| entry.unwrap().path() == path)
}

fn wait_until(condition: impl Fn() -> bool) -> bool {
	let started = Instant::now();
	while !condition() {
		if started.elapsed() > PATIENCE {
			return false;
		}
		thread::sleep(POLL_INTERVAL);
	}
	true
}

#[test]
fn packing_and_extracting_exit_with_zero_and_restore_the_files() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\large.bin", &data(5 * MEBIBYTE, 2));

	let packed = pack(&fixture);
	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn packing_and_extracting_at_normal_priority_restore_the_files() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", &data(10 * KIBIBYTE, 1));

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"--priority".as_ref(),
		"normal".as_ref(),
	]);
	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
		"-p".as_ref(),
		"normal".as_ref(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn an_unknown_priority_gives_exit_code_two() {
	let run = paka(["pack", "archive.paka", "source", "--priority", "high"]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).contains("Unknown priority: high"));
}

#[test]
fn packing_prints_a_summary_to_the_error_stream_only() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", &data(10 * KIBIBYTE, 1));

	let packed = pack(&fixture);

	assert!(stdout(&packed).is_empty());
	let summary = stderr(&packed);
	for label in ["Settings", "Result", "Size", "Time", "Speed"] {
		assert!(
			summary.lines().any(|line| line.starts_with(label)),
			"{label} is missing in:\n{summary}"
		);
	}
}

#[test]
fn level_and_threads_given_on_the_command_line_are_used() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", &data(10 * KIBIBYTE, 1));

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"--level".as_ref(),
		"-5".as_ref(),
		"-t".as_ref(),
		"2".as_ref(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert!(stderr(&packed).contains("ZSTD -5, block size 4.0 MB, threads: 2"));
}

#[test]
fn a_preference_given_on_the_command_line_is_used() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\large.bin", &data(MEBIBYTE, 2));

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"--prefer".as_ref(),
		"strong".as_ref(),
	]);
	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert!(stderr(&packed).contains("automatic, strong"));
	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn packing_is_automatic_unless_fixed_options_are_given() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", &data(10 * KIBIBYTE, 1));

	let packed = pack(&fixture);

	assert!(stderr(&packed).contains("automatic, normal"));
}

#[test]
fn a_preference_with_a_fixed_option_is_rejected() {
	let run = paka([
		"pack",
		"archive.paka",
		"source",
		"--prefer",
		"fast",
		"-l",
		"3",
	]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).contains("--prefer and --min-speed do not go with"));
}

#[test]
fn an_unknown_preference_is_rejected() {
	let run = paka(["pack", "archive.paka", "source", "--prefer", "slow"]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).contains("Unknown preference: slow"));
}

#[test]
fn a_block_size_given_on_the_command_line_is_used_for_all_files() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\large.bin", &data(MEBIBYTE, 2));

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"--block".as_ref(),
		"256K".as_ref(),
	]);
	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert!(stderr(&packed).contains("block size 256.0 KB"));
	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn lzma2_at_a_level_given_on_the_command_line_is_used() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\large.bin", &data(MEBIBYTE, 2));

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"--codec".as_ref(),
		"lzma".as_ref(),
		"-l".as_ref(),
		"fast".as_ref(),
	]);
	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert!(stderr(&packed).contains("LZMA2 fast"));
	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_short_range_with_lzma2_is_rejected() {
	let run = paka([
		"pack",
		"archive.paka",
		"source",
		"--codec",
		"lzma",
		"--short",
	]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).contains("--short applies to zstd only"));
}

#[test]
fn an_unknown_lzma2_level_is_rejected() {
	let run = paka([
		"pack",
		"archive.paka",
		"source",
		"--codec",
		"lzma",
		"-l",
		"9",
	]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).contains("Unknown LZMA2 level: 9"));
}

#[test]
fn a_short_range_given_on_the_command_line_is_used() {
	let fixture = Fixture::new();
	fixture.write("source\\small.txt", &data(10 * KIBIBYTE, 1));
	fixture.write("source\\large.bin", &data(MEBIBYTE, 2));

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"--short".as_ref(),
	]);
	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
	]);

	assert_eq!(packed.status.code(), Some(0), "{}", stderr(&packed));
	assert!(stderr(&packed).contains("ZSTD 5 short"));
	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn a_block_size_that_is_not_a_size_gives_exit_code_two() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"x");

	let packed = paka([
		"pack".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("source").as_os_str(),
		"-b".as_ref(),
		"4X".as_ref(),
	]);

	assert_eq!(packed.status.code(), Some(2));
	assert!(stderr(&packed).contains("Invalid size: 4X"));
}

#[test]
fn list_prints_size_time_and_path_separated_by_tabs() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", &data(123, 1));
	fixture.write("source\\dir\\b.txt", &data(4567, 2));
	pack(&fixture);

	let listed = paka(["list".as_ref(), fixture.archive().as_os_str()]);

	assert_eq!(listed.status.code(), Some(0));
	let lines: Vec<Vec<&str>> = stdout(&listed)
		.lines()
		.map(|line| line.split('\t').collect())
		.collect();
	assert_eq!(lines.len(), 2);
	assert_eq!(
		(lines[0][0], lines[0][1].len(), lines[0][2]),
		("123", TIMESTAMP_LEN, "source\\a.txt")
	);
	assert_eq!(
		(lines[1][0], lines[1][1].len(), lines[1][2]),
		("4567", TIMESTAMP_LEN, "source\\dir\\b.txt")
	);
	assert!(stderr(&listed).starts_with("2 files in "));
}

#[test]
fn list_of_a_directory_prints_only_the_files_below_it() {
	let fixture = Fixture::new();
	fixture.write("source\\a.txt", b"x");
	fixture.write("source\\dir\\b.txt", b"x");
	pack(&fixture);

	let listed = paka([
		"list".as_ref(),
		fixture.archive().as_os_str(),
		"source/dir".as_ref(),
	]);

	let paths: Vec<_> = stdout(&listed)
		.lines()
		.map(|line| line.rsplit('\t').next().unwrap())
		.collect();
	assert_eq!(paths, ["source\\dir\\b.txt"]);
}

#[test]
fn find_prints_only_the_matching_files() {
	let fixture = Fixture::new();
	fixture.write("source\\Report.txt", b"x");
	fixture.write("source\\notes.txt", b"x");
	pack(&fixture);

	let found = paka([
		"find".as_ref(),
		fixture.archive().as_os_str(),
		"report".as_ref(),
	]);

	assert_eq!(found.status.code(), Some(0));
	let paths: Vec<_> = stdout(&found)
		.lines()
		.map(|line| line.rsplit('\t').next().unwrap())
		.collect();
	assert_eq!(paths, ["source\\Report.txt"]);
}

#[test]
fn extracting_named_paths_writes_only_those() {
	let fixture = Fixture::new();
	fixture.write("source\\wanted.txt", b"x");
	fixture.write("source\\other.txt", b"x");
	pack(&fixture);

	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
		"source/wanted.txt".as_ref(),
	]);

	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree().len(), 1);
}

#[test]
fn skipped_files_give_exit_code_one_and_are_named() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"archived");
	pack(&fixture);
	fixture.write("extracted\\source\\file.txt", b"already here");

	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
	]);

	assert_eq!(extracted.status.code(), Some(1));
	assert!(stderr(&extracted).contains("Skipped source\\file.txt: "));
}

#[test]
fn extracting_with_existing_replace_puts_the_files_in_place_of_those_there() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"archived");
	pack(&fixture);
	fixture.write("extracted\\source\\file.txt", b"already here");

	let extracted = paka([
		"extract".as_ref(),
		fixture.archive().as_os_str(),
		fixture.path("extracted").as_os_str(),
		"--existing".as_ref(),
		"replace".as_ref(),
	]);

	assert_eq!(extracted.status.code(), Some(0), "{}", stderr(&extracted));
	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
}

#[test]
fn an_unknown_choice_for_existing_files_gives_exit_code_two() {
	let output = paka(["extract", "archive.paka", "extracted", "--existing", "ask"]);

	assert_eq!(output.status.code(), Some(2));
}

#[test]
fn an_archive_that_cannot_be_opened_gives_exit_code_two() {
	let fixture = Fixture::new();

	let listed = paka(["list".as_ref(), fixture.archive().as_os_str()]);

	assert_eq!(listed.status.code(), Some(2));
	assert!(stderr(&listed).starts_with("Cannot read "));
}

#[test]
fn an_unknown_command_gives_exit_code_two_and_the_usage() {
	let run = paka(["frobnicate"]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).starts_with("Unknown command: frobnicate"));
	assert!(stderr(&run).contains("Usage:"));
}

#[test]
fn a_missing_argument_gives_exit_code_two() {
	let run = paka(["pack", "archive.paka"]);

	assert_eq!(run.status.code(), Some(2));
	assert!(stderr(&run).starts_with("Missing <source>"));
}

#[test]
fn an_option_of_another_command_gives_exit_code_two() {
	let run = paka(["list", "archive.paka", "--level", "3"]);

	assert_eq!(run.status.code(), Some(2));
}

#[test]
fn no_arguments_print_the_usage_and_exit_with_zero() {
	let run = paka::<&str>([]);

	assert_eq!(run.status.code(), Some(0));
	assert!(stdout(&run).contains("Usage:"));
}

#[test]
fn killing_the_program_while_it_packs_leaves_no_archive() {
	let fixture = Fixture::new();
	fixture.write("source\\slow.bin", &data(64 * MEBIBYTE, 1));
	let archive = fixture.archive();
	let mut packing = Command::new(PAKA)
		.args(["pack".as_ref(), archive.as_os_str()])
		.arg(fixture.path("source"))
		.args(["--level", "22", "--threads", "1"])
		.stderr(Stdio::null())
		.spawn()
		.unwrap();
	assert!(
		wait_until(|| is_listed(&archive)),
		"the archive was never started"
	);

	packing.kill().unwrap();
	packing.wait().unwrap();

	assert!(wait_until(|| !is_listed(&archive)));
}

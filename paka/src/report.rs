//! What the command line and the window both show about an operation: live
//! statistics while it runs and a summary when it ends.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::iter;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::SYSTEMTIME;

use crate::archive_path::ArchivePath;
use crate::codec::CodecSetting;
use crate::pack::{PackOptions, PackSummary};
use crate::progress::{Counters, SettingUse, Stage};
use crate::regulator::Tuning;
use crate::win32;

/// A labelled line of a report.
pub struct Row {
	pub label: &'static str,
	pub value: String,
	/// What the value is marked with, in the colours of the block map.
	pub mark: Option<Mark>,
}

/// What a line of figures is about, which its mark shows in the colours of the
/// block map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
	/// The data compressed with the setting.
	Setting(CodecSetting),
	/// The files stored with others of the same contents.
	Duplicates,
}

impl Row {
	fn new(label: &'static str, value: String) -> Self {
		Row {
			label,
			value,
			mark: None,
		}
	}
}

/// What the live statistics show besides the counters.
pub struct LiveFacts<'a> {
	/// The file being processed.
	pub current_path: ArchivePath<'a>,
	/// The settings the blocks were compressed with so far.
	pub settings: &'a [SettingUse],
	/// What the automatic choice prices the codec's time by, once packing measured
	/// the disks.
	pub tuning: Option<Tuning>,
	/// How many logical processors the process kept busy on average since the task
	/// started.
	pub busy_processors: f64,
}

const LABEL_WIDTH: usize = 17;
/// Stands for a figure that cannot be told.
pub const UNKNOWN: &str = "—";
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
const UNIT_STEP: f64 = 1024.0;
/// Sizes in units above bytes show tenths.
const TENTHS: f64 = 10.0;
const DIGITS_PER_GROUP: usize = 3;
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 3600;
/// Weight of the newest sample in the displayed speed; the rest smooths the jitter
/// of short sampling intervals.
const SPEED_SMOOTHING: f64 = 0.3;

/// Turns the counters of a running operation, read at intervals, into statistics
/// over time. Times and averages cover the current stage only, so that the time
/// spent scanning does not distort the estimate for packing.
pub struct Sampler {
	stage: Stage,
	stage_started: Instant,
	stage_start_bytes: u64,
	previous: Instant,
	previous_bytes: u64,
	speed: f64,
}

impl Default for Sampler {
	fn default() -> Self {
		Self::new()
	}
}

impl Sampler {
	/// Starts measuring now; meant for an operation that is about to start.
	pub fn new() -> Self {
		Self::starting(Stage::Scanning, 0, Instant::now())
	}

	/// Measures `stage` from `now`, when it has gone through `done` bytes.
	fn starting(stage: Stage, done: u64, now: Instant) -> Self {
		Sampler {
			stage,
			stage_started: now,
			stage_start_bytes: done,
			previous: now,
			previous_bytes: done,
			speed: 0.0,
		}
	}

	/// Takes the counters as just read and updates the statistics from what changed
	/// since the last call.
	pub fn sample(&mut self, counters: Counters) -> Snapshot {
		let now = Instant::now();
		let done = counters.stage_work().done;
		if counters.stage != self.stage {
			// Each stage counts the bytes it goes through anew.
			*self = Self::starting(counters.stage, done, now);
		}
		let interval = (now - self.previous).as_secs_f64();
		if interval > 0.0 {
			let latest = done.saturating_sub(self.previous_bytes) as f64 / interval;
			self.speed += (latest - self.speed) * SPEED_SMOOTHING;
			self.previous = now;
			self.previous_bytes = done;
		}
		let elapsed = now - self.stage_started;
		Snapshot {
			counters,
			elapsed,
			speed: self.speed,
			average_speed: average_speed(done.saturating_sub(self.stage_start_bytes), elapsed),
		}
	}
}

/// The state of a running operation at one moment.
pub struct Snapshot {
	/// The counters as read.
	pub counters: Counters,
	/// Time since the current stage began.
	pub elapsed: Duration,
	/// Current speed in bytes of file data per second.
	pub speed: f64,
	/// Average speed of the current stage in bytes of file data per second.
	pub average_speed: f64,
}

impl Snapshot {
	/// Completed part of the work of the current stage, from 0 to 1.
	pub fn fraction(&self) -> f64 {
		let work = self.counters.stage_work();
		match work.total {
			0 => 0.0,
			total => work.done as f64 / total as f64,
		}
	}

	/// The live statistics, with `facts` besides the counters; a row only for what
	/// the operation found or tried, as in the summary.
	pub fn rows(&self, facts: &LiveFacts) -> Vec<Row> {
		let counters = &self.counters;
		let work = counters.stage_work();
		let mut rows = vec![
			Row::new(
				"Stage",
				format!(
					"{}, threads: {}",
					stage_name(counters.stage),
					counters.threads
				),
			),
			Row::new(
				"Progress",
				format!(
					"{} of {} ({})",
					bytes(work.done),
					bytes(work.total),
					percent(work.done, work.total)
				),
			),
		];
		rows.extend(lines(
			"Time",
			[
				format!("{}, left: {}", clock(self.elapsed), self.time_left()),
				time_shares(counters),
			],
		));
		rows.extend([
			Row::new(
				"Speed",
				format!(
					"{}, average: {}",
					speed(self.speed),
					speed(self.average_speed)
				),
			),
			Row::new(
				"Files",
				format!(
					"{} of {}, skipped: {}",
					count(counters.files_done),
					count(counters.files_total),
					count(counters.skipped)
				),
			),
		]);
		rows.extend(duplicates(counters));
		rows.push(Row::new(
			"Compressed",
			format!(
				"{} ({} of the data)",
				bytes(counters.packed_bytes),
				percent(counters.packed_bytes, counters.bytes_done)
			),
		));
		rows.extend(setting_shares(facts.settings));
		rows.extend(choices(counters));
		rows.push(processors(facts.busy_processors));
		rows.extend(facts.tuning.map(tuning_lines).into_iter().flatten());
		rows.push(Row::new("Current file", facts.current_path.to_string()));
		rows
	}

	fn time_left(&self) -> String {
		if self.average_speed == 0.0 {
			return UNKNOWN.to_owned();
		}
		let left = self.counters.stage_work().left();
		clock(Duration::from_secs_f64(left as f64 / self.average_speed))
	}
}

/// The figures of a finished packing.
pub(crate) struct PackReport<'a> {
	/// What packing returned.
	pub summary: &'a PackSummary,
	/// The counters read after packing.
	pub counters: Counters,
	/// The options packing ran with.
	pub options: &'a PackOptions,
	/// How many files and folders packing skipped.
	pub skipped: usize,
	/// Duration of scanning and packing, index included.
	pub time: Duration,
	/// What the automatic choice priced the codec's time by in the end, if packing
	/// measured the disks.
	pub tuning: Option<Tuning>,
	/// The processor time the process took in scanning and packing.
	pub cpu_time: Duration,
}

impl PackReport<'_> {
	/// The summary of the packing, row for row as the task window shows it, after
	/// the settings, which the window shows in its fields.
	pub(crate) fn rows(&self) -> Vec<Row> {
		let summary = self.summary;
		let mut rows = vec![
			Row::new(
				"Settings",
				format!(
					"{}, threads: {}",
					self.options.compression, self.options.threads
				),
			),
			Row::new("Result", result(self.skipped)),
			Row::new(
				"Size",
				size_change(summary.source_bytes, summary.archive_bytes),
			),
		];
		rows.extend(lines(
			"Time",
			[clock(self.time), time_shares(&self.counters)],
		));
		rows.push(Row::new(
			"Speed",
			speed(average_speed(summary.source_bytes, self.time)),
		));
		rows.extend(duplicates(&self.counters));
		rows.extend(setting_shares(&summary.settings));
		rows.extend(choices(&self.counters));
		rows.push(processors(busy_processors(self.cpu_time, self.time)));
		rows.extend(self.tuning.map(tuning_lines).into_iter().flatten());
		rows
	}
}

/// How many logical processors a process kept busy on average while it took
/// `cpu_time` in `time`.
pub fn busy_processors(cpu_time: Duration, time: Duration) -> f64 {
	match time.as_secs_f64() {
		0.0 => 0.0,
		seconds => cpu_time.as_secs_f64() / seconds,
	}
}

/// That the task is done, and how many files and folders it skipped, if any.
fn result(skipped: usize) -> String {
	match skipped {
		0 => "Done".to_owned(),
		_ => format!("Done, {} skipped", count(skipped as u64)),
	}
}

fn processors(busy: f64) -> Row {
	Row::new(
		"Processors",
		format!("{busy:.1} of {} busy on average", crate::default_threads()),
	)
}

/// The duplicates, if packing found any.
fn duplicates(counters: &Counters) -> Option<Row> {
	(counters.duplicate_files > 0).then(|| Row {
		mark: Some(Mark::Duplicates),
		..Row::new(
			"Duplicate files",
			format!(
				"{} ({})",
				count(counters.duplicate_files),
				bytes(counters.duplicate_bytes)
			),
		)
	})
}

/// What packing found and tried besides the codecs, where it found or tried
/// anything.
fn choices(counters: &Counters) -> Vec<Row> {
	let mut rows = Vec::new();
	if counters.incompressible_bytes > 0 {
		rows.push(Row::new(
			"Incompressible",
			bytes(counters.incompressible_bytes),
		));
	}
	if counters.trials > 0 || counters.moves > 0 {
		rows.push(Row::new(
			"Trials",
			format!(
				"{}, better: {}, method changes: {}",
				count(counters.trials),
				count(counters.won_trials),
				count(counters.moves)
			),
		));
	}
	rows
}

/// How fast the disks gave the samples of every thread reading at once and one
/// sample read alone, how fast the archive took the blocks once it took one, and
/// how much of the threads' time the codec may take at no cost.
fn tuning_lines(tuning: Tuning) -> Vec<Row> {
	let disk = tuning.disk;
	let archive = tuning
		.archive_speed
		.map(|archive_speed| format!("archive: {}", speed(archive_speed)));
	let free_codec = format!("free codec time: {:.0}%", tuning.free_codec_share * 100.0);
	lines(
		"Disk",
		[
			format!("all threads: {}", speed(disk.concurrent_speed)),
			format!("one thread: {}", speed(1.0 / disk.solo_seconds)),
		]
		.into_iter()
		.chain(archive)
		.chain([free_codec]),
	)
}

/// A row for every setting the blocks were compressed with, from the one that
/// compressed the most blocks: the bytes it packed and what to.
fn setting_shares(settings: &[SettingUse]) -> Vec<Row> {
	let share = |used: &SettingUse| Row {
		mark: Some(Mark::Setting(used.setting)),
		..Row::new(
			"",
			format!(
				"{}: {}",
				used.setting,
				size_change(used.bytes, used.packed_bytes)
			),
		)
	};
	labelled(
		"Compression",
		most_used_first(settings).into_iter().map(share),
	)
}

/// The figures of a finished extraction.
pub(crate) struct ExtractReport {
	/// The counters read after extracting.
	pub counters: Counters,
	/// How many files and folders extracting skipped.
	pub skipped: usize,
	/// Duration of the extraction.
	pub time: Duration,
	/// The processor time the process took in extracting.
	pub cpu_time: Duration,
}

impl ExtractReport {
	/// The summary of the extraction, row for row as the task window shows it, after
	/// the settings.
	pub(crate) fn rows(&self) -> Vec<Row> {
		let counters = &self.counters;
		let mut rows = vec![
			Row::new("Settings", format!("threads: {}", counters.threads)),
			Row::new("Result", result(self.skipped)),
			Row::new(
				"Size",
				format!(
					"{} → {} ({})",
					bytes(counters.packed_bytes),
					bytes(counters.extracted_bytes),
					percent(counters.packed_bytes, counters.extracted_bytes)
				),
			),
		];
		rows.extend(lines("Time", [clock(self.time), time_shares(counters)]));
		rows.extend([
			Row::new(
				"Speed",
				speed(average_speed(counters.bytes_done, self.time)),
			),
			processors(busy_processors(self.cpu_time, self.time)),
		]);
		rows
	}
}

/// A row as one line of text; the values of consecutive rows line up.
pub fn line(row: &Row) -> String {
	format!("{:<LABEL_WIDTH$}{}", row.label, row.value)
}

/// The settings from the one that compressed the most blocks; those that compressed
/// as many keep their order.
pub fn most_used_first(settings: &[SettingUse]) -> Vec<&SettingUse> {
	let mut sorted: Vec<_> = settings.iter().collect();
	sorted.sort_by_key(|used| Reverse(used.blocks));
	sorted
}

/// The separators numbers are written with.
pub struct NumberFormat {
	decimal: Cow<'static, str>,
	thousands: Cow<'static, str>,
}

impl NumberFormat {
	/// The format of the command line, the same on every computer.
	const PLAIN: NumberFormat = NumberFormat {
		decimal: Cow::Borrowed("."),
		thousands: Cow::Borrowed(","),
	};

	pub fn new(decimal: String, thousands: String) -> Self {
		NumberFormat {
			decimal: Cow::Owned(decimal),
			thousands: Cow::Owned(thousands),
		}
	}

	/// A whole number with the digits grouped, such as `1 234 567`.
	pub fn count(&self, number: u64) -> String {
		let digits = number.to_string();
		let mut grouped = String::with_capacity(digits.len() * 2);
		for (position, digit) in digits.chars().enumerate() {
			if position != 0 && (digits.len() - position).is_multiple_of(DIGITS_PER_GROUP) {
				grouped.push_str(&self.thousands);
			}
			grouped.push(digit);
		}
		grouped
	}

	/// A size with a binary unit, such as `12,4 GB`.
	pub fn bytes(&self, size: u64) -> String {
		let mut value = size as f64;
		let mut unit = 0;
		while rounded_to_tenths(value) >= UNIT_STEP && unit < UNITS.len() - 1 {
			value /= UNIT_STEP;
			unit += 1;
		}
		match unit {
			0 => format!("{} B", self.count(size)),
			_ => format!("{} {}", self.tenths(value), UNITS[unit]),
		}
	}

	/// A speed with the unit [`NumberFormat::bytes`] picks, such as `5,2 GB/s`.
	pub fn speed(&self, bytes_per_second: f64) -> String {
		format!("{}/s", self.bytes(bytes_per_second.round() as u64))
	}

	/// A part of a whole in whole percents, such as `98%`.
	pub fn percent(&self, part: u64, whole: u64) -> String {
		match whole {
			0 => UNKNOWN.to_owned(),
			_ => self.share(part as f64 / whole as f64),
		}
	}

	/// A share, from 0 to 1, in whole percents, such as `98%`.
	pub fn share(&self, share: f64) -> String {
		format!("{:.0}%", share * 100.0)
	}

	/// A number with tenths, such as `12,4`.
	pub fn tenths(&self, value: f64) -> String {
		format!("{value:.1}").replace('.', &self.decimal)
	}
}

/// The value as [`NumberFormat::bytes`] shows it.
fn rounded_to_tenths(value: f64) -> f64 {
	(value * TENTHS).round() / TENTHS
}

/// A size as the command line writes it, such as `12.4 GB`.
pub fn bytes(size: u64) -> String {
	NumberFormat::PLAIN.bytes(size)
}

/// A whole number as the command line writes it, such as `1,234,567`.
pub fn count(number: u64) -> String {
	NumberFormat::PLAIN.count(number)
}

/// A duration in seconds, such as `14.25 s`.
pub fn seconds(duration: Duration) -> String {
	format!("{:.2} s", duration.as_secs_f64())
}

/// A FILETIME value as local time, `YYYY-MM-DD hh:mm:ss`.
pub fn timestamp(filetime: u64) -> String {
	let format = |time: SYSTEMTIME| {
		let (hour, minute, second) = (time.wHour, time.wMinute, time.wSecond);
		format!("{} {hour:02}:{minute:02}:{second:02}", calendar_date(&time))
	};
	win32::local_time(filetime).map_or_else(|| UNKNOWN.to_owned(), format)
}

/// A FILETIME value as the local date, `YYYY-MM-DD`.
pub fn date(filetime: u64) -> String {
	win32::local_time(filetime).map_or_else(|| UNKNOWN.to_owned(), |time| calendar_date(&time))
}

fn calendar_date(time: &SYSTEMTIME) -> String {
	format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay)
}

/// A duration as a clock shows it, such as `4:05` or `1:04:05`.
pub fn clock(duration: Duration) -> String {
	let total = duration.as_secs();
	let (hours, minutes, seconds) = (
		total / SECONDS_PER_HOUR,
		total % SECONDS_PER_HOUR / SECONDS_PER_MINUTE,
		total % SECONDS_PER_MINUTE,
	);
	match hours {
		0 => format!("{minutes}:{seconds:02}"),
		_ => format!("{hours}:{minutes:02}:{seconds:02}"),
	}
}

/// What `original` bytes were packed to, and how much of them that is, such as
/// `2.6 GB → 590.3 MB (22%)`.
fn size_change(original: u64, packed: u64) -> String {
	format!(
		"{} → {} ({})",
		bytes(original),
		bytes(packed),
		percent(packed, original)
	)
}

fn percent(part: u64, whole: u64) -> String {
	NumberFormat::PLAIN.percent(part, whole)
}

fn speed(bytes_per_second: f64) -> String {
	NumberFormat::PLAIN.speed(bytes_per_second)
}

/// How many bytes a second went through on average when `bytes` took `time`.
pub fn average_speed(bytes: u64, time: Duration) -> f64 {
	match time.as_secs_f64() {
		0.0 => 0.0,
		seconds => bytes as f64 / seconds,
	}
}

fn stage_name(stage: Stage) -> &'static str {
	match stage {
		Stage::Scanning => "Looking for files",
		Stage::Arranging => "Finding similar files",
		Stage::Packing => "Packing",
		Stage::Indexing => "Writing the index",
		Stage::Extracting => "Extracting",
	}
}

/// Where the worker threads spent their time.
fn time_shares(counters: &Counters) -> String {
	let codec = match counters.stage {
		Stage::Extracting => "decompressing",
		_ => "compressing",
	};
	let total = (counters.read_time + counters.codec_time + counters.write_time).as_nanos() as u64;
	let share = |time: Duration| percent(time.as_nanos() as u64, total);
	format!(
		"reading: {}, {codec}: {}, writing: {}",
		share(counters.read_time),
		share(counters.codec_time),
		share(counters.write_time)
	)
}

/// The values under one label, one a row.
fn lines(label: &'static str, values: impl IntoIterator<Item = String>) -> Vec<Row> {
	labelled(label, values.into_iter().map(|value| Row::new("", value)))
}

/// The rows with `label` on the first.
fn labelled(label: &'static str, rows: impl IntoIterator<Item = Row>) -> Vec<Row> {
	let labels = iter::once(label).chain(iter::repeat(""));
	labels
		.zip(rows)
		.map(|(label, row)| Row { label, ..row })
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn polish() -> NumberFormat {
		NumberFormat::new(",".to_owned(), "\u{A0}".to_owned())
	}

	#[test]
	fn a_count_groups_its_digits_with_the_thousands_separator() {
		assert_eq!(polish().count(1_234_567), "1\u{A0}234\u{A0}567");
	}

	#[test]
	fn a_size_takes_the_largest_unit_below_it_and_the_decimal_separator() {
		assert_eq!(polish().bytes(1536 * 1024), "1,5 MB");
	}

	#[test]
	fn a_size_that_rounds_up_to_the_next_unit_takes_that_unit() {
		assert_eq!(polish().bytes(1024 * 1024 - 1), "1,0 MB");
	}

	#[test]
	fn a_size_below_a_kilobyte_is_in_bytes() {
		assert_eq!(polish().bytes(512), "512 B");
	}

	#[test]
	fn a_speed_takes_the_unit_that_suits_it() {
		let bytes_per_second = 5_358.0 * 1024.0 * 1024.0;
		assert_eq!(polish().speed(bytes_per_second), "5,2 GB/s");
	}

	#[test]
	fn a_part_of_nothing_is_unknown() {
		assert_eq!(polish().percent(1, 0), UNKNOWN);
	}

	#[test]
	fn the_command_line_writes_numbers_the_same_everywhere() {
		assert_eq!(bytes(1536 * 1024), "1.5 MB");
		assert_eq!(count(1_234_567), "1,234,567");
	}

	#[test]
	fn a_clock_shows_hours_only_when_there_are_any() {
		assert_eq!(clock(Duration::from_secs(245)), "4:05");
		assert_eq!(clock(Duration::from_secs(3845)), "1:04:05");
	}

	#[test]
	fn settings_go_from_the_most_blocks_and_ties_keep_their_order() {
		let used = |level, blocks| SettingUse {
			setting: CodecSetting::Zstd { level },
			blocks,
			bytes: 0,
			packed_bytes: 0,
		};
		let settings = [used(3, 2), used(5, 7), used(9, 2)];
		let levels: Vec<_> = most_used_first(&settings)
			.into_iter()
			.map(|used| used.setting)
			.collect();
		assert_eq!(
			levels,
			[settings[1], settings[0], settings[2]].map(|used| used.setting)
		);
	}
}

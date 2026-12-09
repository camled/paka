//! What the command line and the window both show about an operation: live
//! statistics while it runs and a summary when it ends.

use std::iter;
use std::time::{Duration, Instant};

use crate::pack::{PackOptions, PackSummary};
use crate::progress::{Counters, SettingUse, Stage};
use crate::regulator::Tuning;
use crate::win32;

/// A labelled line of a report.
pub type Row = (&'static str, String);

const LABEL_WIDTH: usize = 17;
const UNKNOWN: &str = "—";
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

	/// The live statistics; always the same rows in the same order.
	pub fn rows(&self, current_path: &str) -> Vec<Row> {
		let counters = &self.counters;
		let work = counters.stage_work();
		let mut rows = vec![
			(
				"Stage",
				format!(
					"{}, threads: {}",
					stage_name(counters.stage),
					counters.threads
				),
			),
			(
				"Progress",
				format!(
					"{} of {} ({})",
					bytes(work.done),
					bytes(work.total),
					percent(work.done, work.total)
				),
			),
			(
				"Time",
				format!("{}, left: {}", clock(self.elapsed), self.time_left()),
			),
			(
				"Speed",
				format!(
					"{}, average: {}",
					speed(self.speed),
					speed(self.average_speed)
				),
			),
			(
				"Files",
				format!(
					"{} of {}, directories: {}, skipped: {}",
					count(counters.files_done),
					count(counters.files_total),
					count(counters.directories),
					count(counters.skipped)
				),
			),
			(
				"Compressed",
				format!(
					"{} ({} of the original)",
					bytes(counters.packed_bytes),
					percent(counters.packed_bytes, counters.bytes_done)
				),
			),
		];
		rows.push(time_spent(counters));
		rows.push(("Current", current_path.to_owned()));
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
	pub options: PackOptions,
	/// Duration of scanning.
	pub scan_time: Duration,
	/// Duration of packing, index included.
	pub pack_time: Duration,
	/// What the automatic choice priced the codec's time by in the end, if packing
	/// measured the disks.
	pub tuning: Option<Tuning>,
	/// The processor time the process took in scanning and packing.
	pub cpu_time: Duration,
}

impl PackReport<'_> {
	/// The summary of the packing.
	pub(crate) fn rows(&self) -> Vec<Row> {
		let summary = self.summary;
		let mut rows = vec![(
			"Files",
			format!(
				"{}, directories: {}",
				count(summary.files),
				count(self.counters.directories)
			),
		)];
		rows.extend(self.duplicates());
		rows.extend([
			("Skipped", count(self.counters.skipped)),
			(
				"Size",
				format!(
					"{} packed to {} ({})",
					bytes(summary.source_bytes),
					bytes(summary.archive_bytes),
					percent(summary.archive_bytes, summary.source_bytes)
				),
			),
			("Blocks", count(u64::from(summary.blocks))),
		]);
		rows.extend(lines(
			"Time",
			[
				seconds(self.scan_time + self.pack_time),
				format!("scanning: {}", seconds(self.scan_time)),
				format!("packing: {}", seconds(self.pack_time)),
				format!("index: {}", seconds(summary.index_time)),
			],
		));
		rows.push((
			"Speed",
			speed(average_speed(summary.source_bytes, self.pack_time)),
		));
		rows.push((
			"Settings",
			format!(
				"{}, threads: {}",
				self.options.compression, self.options.threads
			),
		));
		rows.extend(setting_shares(&summary.settings));
		rows.extend(self.choices());
		rows.push(("Processors", self.busy_processors()));
		rows.push(time_spent(&self.counters));
		rows.extend(self.tuning.map(tuning_lines).into_iter().flatten());
		rows
	}

	/// How many logical processors the process kept busy on average.
	fn busy_processors(&self) -> String {
		let seconds = (self.scan_time + self.pack_time).as_secs_f64();
		let busy = match seconds {
			0.0 => 0.0,
			seconds => self.cpu_time.as_secs_f64() / seconds,
		};
		format!("{busy:.1} of {} busy on average", crate::default_threads())
	}

	/// The duplicates, if packing found any.
	fn duplicates(&self) -> Option<Row> {
		let counters = &self.counters;
		(counters.duplicate_files > 0).then(|| {
			(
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
	fn choices(&self) -> Vec<Row> {
		let counters = &self.counters;
		let mut rows = Vec::new();
		if counters.incompressible_bytes > 0 {
			rows.push(("Incompressible", bytes(counters.incompressible_bytes)));
		}
		if counters.trials > 0 || counters.moves > 0 {
			rows.push((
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
}

/// How fast the disks gave the blocks of every thread reading at once and one
/// block read alone, and how much of the threads' time is spent waiting for them.
fn tuning_lines(tuning: Tuning) -> Vec<Row> {
	let disk = tuning.disk;
	lines(
		"Disk",
		[
			format!("all threads: {}", speed(disk.concurrent_speed)),
			format!("one thread: {}", speed(1.0 / disk.solo_seconds)),
			format!(
				"waiting for the disk: {:.0}%",
				tuning.free_codec_share * 100.0
			),
		],
	)
}

/// A row for every setting the blocks were compressed with: the bytes it packed
/// and what to.
fn setting_shares(settings: &[SettingUse]) -> Vec<Row> {
	let share = |used: &SettingUse| {
		format!(
			"{}: {} packed to {} ({})",
			used.setting,
			bytes(used.bytes),
			bytes(used.packed_bytes),
			percent(used.packed_bytes, used.bytes)
		)
	};
	lines("Compression", settings.iter().map(share))
}

/// The figures of a finished extraction.
pub(crate) struct ExtractReport {
	/// The counters read after extracting.
	pub counters: Counters,
	/// Duration of the extraction.
	pub time: Duration,
}

impl ExtractReport {
	/// The summary of the extraction.
	pub(crate) fn rows(&self) -> Vec<Row> {
		let counters = &self.counters;
		vec![
			("Files", count(counters.files_done)),
			("Skipped", count(counters.skipped)),
			(
				"Size",
				format!(
					"{} unpacked from {}",
					bytes(counters.extracted_bytes),
					bytes(counters.packed_bytes)
				),
			),
			("Time", seconds(self.time)),
			(
				"Speed",
				speed(average_speed(counters.bytes_done, self.time)),
			),
			("Settings", format!("threads: {}", counters.threads)),
			time_spent(counters),
		]
	}
}

/// A row as one line of text; the values of consecutive rows line up.
pub fn line(row: &Row) -> String {
	format!("{:<LABEL_WIDTH$}{}", row.0, row.1)
}

/// A size with a binary unit, such as `12.4 GB`.
pub fn bytes(size: u64) -> String {
	const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
	let mut value = size as f64;
	let mut unit = 0;
	while value >= 1024.0 && unit < UNITS.len() - 1 {
		value /= 1024.0;
		unit += 1;
	}
	match unit {
		0 => format!("{size} B"),
		_ => format!("{value:.1} {}", UNITS[unit]),
	}
}

/// A number with thousands separators, such as `1,234,567`.
pub fn count(number: u64) -> String {
	let digits = number.to_string();
	let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
	for (position, digit) in digits.chars().enumerate() {
		if position != 0 && (digits.len() - position).is_multiple_of(3) {
			grouped.push(',');
		}
		grouped.push(digit);
	}
	grouped
}

/// A duration in seconds, such as `14.25 s`.
pub fn seconds(duration: Duration) -> String {
	format!("{:.2} s", duration.as_secs_f64())
}

/// A FILETIME value as local time, `YYYY-MM-DD hh:mm:ss`.
pub fn timestamp(filetime: u64) -> String {
	win32::local_timestamp(filetime).unwrap_or_else(|| UNKNOWN.to_owned())
}

fn clock(duration: Duration) -> String {
	let total = duration.as_secs();
	format!("{}:{:02}", total / 60, total % 60)
}

fn percent(part: u64, whole: u64) -> String {
	match whole {
		0 => UNKNOWN.to_owned(),
		_ => format!("{:.1}%", part as f64 * 100.0 / whole as f64),
	}
}

/// A speed with the unit [`bytes`] picks, such as `5.2 GB/s`.
fn speed(bytes_per_second: f64) -> String {
	format!("{}/s", bytes(bytes_per_second.round() as u64))
}

fn average_speed(bytes: u64, time: Duration) -> f64 {
	match time.as_secs_f64() {
		0.0 => 0.0,
		seconds => bytes as f64 / seconds,
	}
}

fn stage_name(stage: Stage) -> &'static str {
	match stage {
		Stage::Scanning => "Scanning",
		Stage::Comparing => "Looking for duplicates",
		Stage::Packing => "Packing",
		Stage::Indexing => "Writing the index",
		Stage::Extracting => "Extracting",
	}
}

/// Where the worker threads spent their time.
fn time_spent(counters: &Counters) -> Row {
	let codec = match counters.stage {
		Stage::Extracting => "decompressing",
		_ => "compressing",
	};
	let total = (counters.read_time + counters.codec_time + counters.write_time).as_nanos() as u64;
	let share = |time: Duration| percent(time.as_nanos() as u64, total);
	(
		"Time spent",
		format!(
			"reading: {}, {codec}: {}, writing: {}",
			share(counters.read_time),
			share(counters.codec_time),
			share(counters.write_time)
		),
	)
}

/// The values under one label, one a row.
fn lines(label: &'static str, values: impl IntoIterator<Item = String>) -> Vec<Row> {
	iter::once(label)
		.chain(iter::repeat(""))
		.zip(values)
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_speed_takes_the_unit_that_suits_it() {
		let bytes_per_second = 5_358.0 * 1024.0 * 1024.0;
		assert_eq!(speed(bytes_per_second), "5.2 GB/s");
	}
}

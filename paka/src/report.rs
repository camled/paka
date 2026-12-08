//! What the command line and the window both show about an operation: live
//! statistics while it runs and a summary when it ends.

use std::time::{Duration, Instant};

use crate::pack::{PackOptions, PackSummary};
use crate::progress::{Counters, SettingUse, Stage};
use crate::win32;

/// A labelled line of a report.
pub type Row = (&'static str, String);

const LABEL_WIDTH: usize = 12;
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
		let now = Instant::now();
		Sampler {
			stage: Stage::Scanning,
			stage_started: now,
			stage_start_bytes: 0,
			previous: now,
			previous_bytes: 0,
			speed: 0.0,
		}
	}

	/// Takes the counters as just read and updates the statistics from what changed
	/// since the last call.
	pub fn sample(&mut self, counters: Counters) -> Snapshot {
		let now = Instant::now();
		if counters.stage != self.stage {
			self.stage = counters.stage;
			self.stage_started = now;
			self.stage_start_bytes = counters.bytes_done;
		}
		let interval = (now - self.previous).as_secs_f64();
		if interval > 0.0 {
			let latest = (counters.bytes_done - self.previous_bytes) as f64 / interval;
			self.speed += (latest - self.speed) * SPEED_SMOOTHING;
			self.previous = now;
			self.previous_bytes = counters.bytes_done;
		}
		let elapsed = now - self.stage_started;
		Snapshot {
			counters,
			elapsed,
			speed: self.speed,
			average_speed: average_speed(counters.bytes_done - self.stage_start_bytes, elapsed),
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
	/// Completed part of the work, from 0 to 1.
	pub fn fraction(&self) -> f64 {
		match self.counters.bytes_total {
			0 => 0.0,
			total => self.counters.bytes_done as f64 / total as f64,
		}
	}

	/// The live statistics; always the same rows in the same order.
	pub fn rows(&self, current_path: &str) -> Vec<Row> {
		let counters = &self.counters;
		vec![
			(
				"Stage",
				format!(
					"{}, {} threads",
					stage_name(counters.stage),
					counters.threads
				),
			),
			(
				"Progress",
				format!(
					"{}  {} of {}",
					percent(counters.bytes_done, counters.bytes_total),
					bytes(counters.bytes_done),
					bytes(counters.bytes_total)
				),
			),
			(
				"Files",
				format!(
					"{} of {}, {} directories, {} skipped",
					count(counters.files_done),
					count(counters.files_total),
					count(counters.directories),
					count(counters.skipped)
				),
			),
			(
				"Speed",
				format!(
					"{} now, {} average",
					speed(self.speed),
					speed(self.average_speed)
				),
			),
			(
				"Time",
				format!("{} elapsed, {} left", clock(self.elapsed), self.time_left()),
			),
			(
				"Compressed",
				format!(
					"{}, {} of the original",
					bytes(counters.packed_bytes),
					percent(counters.packed_bytes, counters.bytes_done)
				),
			),
			("Time spent", time_shares(counters)),
			("Current", current_path.to_owned()),
		]
	}

	fn time_left(&self) -> String {
		if self.average_speed == 0.0 {
			return UNKNOWN.to_owned();
		}
		let left = self.counters.bytes_total - self.counters.bytes_done;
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
}

impl PackReport<'_> {
	/// The summary of the packing.
	pub(crate) fn rows(&self) -> Vec<Row> {
		let summary = self.summary;
		vec![
			(
				"Files",
				format!(
					"{} in {} directories",
					count(summary.files),
					count(self.counters.directories)
				),
			),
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
			(
				"Time",
				format!(
					"{}: scanning {}, packing {} (index {})",
					seconds(self.scan_time + self.pack_time),
					seconds(self.scan_time),
					seconds(self.pack_time),
					seconds(summary.index_time)
				),
			),
			(
				"Speed",
				speed(average_speed(summary.source_bytes, self.pack_time)),
			),
			("Time spent", time_shares(&self.counters)),
			(
				"Settings",
				format!(
					"{}, {} threads",
					self.options.compression, self.options.threads
				),
			),
			("Codecs", setting_shares(&summary.settings)),
			("Skipped", count(self.counters.skipped)),
		]
	}
}

/// The settings the blocks were compressed with: the share of the data each took,
/// and what it compressed that to.
fn setting_shares(settings: &[SettingUse]) -> String {
	let total: u64 = settings.iter().map(|used| used.bytes).sum();
	let share = |used: &SettingUse| {
		format!(
			"{} {} to {}",
			used.setting,
			percent(used.bytes, total),
			percent(used.packed_bytes, used.bytes)
		)
	};
	settings.iter().map(share).collect::<Vec<_>>().join("; ")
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
			("Time spent", time_shares(counters)),
			("Settings", format!("{} threads", counters.threads)),
			("Skipped", count(counters.skipped)),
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
fn time_shares(counters: &Counters) -> String {
	let codec = match counters.stage {
		Stage::Extracting => "decompressing",
		_ => "compressing",
	};
	let total = (counters.read_time + counters.codec_time + counters.write_time).as_nanos() as u64;
	let share = |time: Duration| percent(time.as_nanos() as u64, total);
	format!(
		"reading {}, {codec} {}, writing {}",
		share(counters.read_time),
		share(counters.codec_time),
		share(counters.write_time)
	)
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

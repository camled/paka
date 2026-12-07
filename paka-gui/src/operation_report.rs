//! What the task windows say about an operation: live statistics while it runs
//! and a summary once it ends, in the language of the user interface.

use std::time::Duration;

use paka::report::Snapshot;
use paka::{Counters, Failure, Stage};

use crate::figures::{NumberFormat, UNKNOWN, clock};
use crate::strings::Text;
use crate::table::Row;

/// How an operation ended.
pub enum Ending {
	/// Every file was processed.
	Whole,
	/// Some files were skipped.
	Partial,
	Cancelled,
	/// It stopped with this error.
	Failed(String),
}

/// The figures of the finished operations of a window, added up.
#[derive(Clone, Copy, Default)]
pub struct Totals {
	files_done: u64,
	files_total: u64,
	/// Bytes of file data processed.
	bytes: u64,
	/// Compressed bytes: written to the archives or read from them.
	packed: u64,
	/// Bytes of the files extracted, without those that could not be written.
	extracted: u64,
	time: Duration,
	is_extraction: bool,
}

impl Totals {
	/// Adds the counters of an operation that took `time`.
	pub fn add(&mut self, counters: &Counters, time: Duration) {
		self.files_done += counters.files_done;
		self.files_total += counters.files_total;
		self.bytes += counters.bytes_done;
		self.packed += counters.packed_bytes;
		self.extracted += counters.extracted_bytes;
		self.time += time;
		self.is_extraction = counters.stage == Stage::Extracting;
	}

	/// Bytes of the file data that came out whole: extracted, or read to be packed.
	fn unpacked(&self) -> u64 {
		match self.is_extraction {
			true => self.extracted,
			false => self.bytes,
		}
	}
}

/// The live statistics of a running operation.
pub fn live(snapshot: &Snapshot, current_path: &str) -> Vec<Row> {
	let format = NumberFormat::user();
	let counters = &snapshot.counters;
	let threads = format.count(u64::from(counters.threads));
	vec![
		(
			Text::StageLabel.load(),
			Text::StageValue.format(&[&stage_name(counters.stage), &threads]),
		),
		(
			Text::ProgressLabel.load(),
			Text::ProgressValue.format(&[
				&format.percent(counters.bytes_done, counters.bytes_total),
				&format.bytes(counters.bytes_done),
				&format.bytes(counters.bytes_total),
			]),
		),
		(
			Text::FilesLabel.load(),
			Text::FilesValue.format(&[
				&format.count(counters.files_done),
				&format.count(counters.files_total),
				&format.count(counters.skipped),
			]),
		),
		(
			Text::SpeedLabel.load(),
			Text::SpeedValue.format(&[
				&format.speed(snapshot.speed),
				&format.speed(snapshot.average_speed),
			]),
		),
		(
			Text::TimeLabel.load(),
			Text::TimeValue.format(&[&clock(snapshot.elapsed), &time_left(snapshot)]),
		),
		(
			Text::CompressedLabel.load(),
			Text::CompressedValue.format(&[
				&format.bytes(counters.packed_bytes),
				&format.percent(counters.packed_bytes, counters.bytes_done),
			]),
		),
		(Text::TimeSharesLabel.load(), time_shares(counters)),
		(Text::CurrentLabel.load(), current_path.to_owned()),
	]
}

/// The summary of the finished operations, then the files they skipped.
pub fn summary(totals: &Totals, ending: &Ending, failures: &[Failure]) -> Vec<Row> {
	let format = NumberFormat::user();
	let (source, target) = match totals.is_extraction {
		true => (totals.packed, totals.unpacked()),
		false => (totals.unpacked(), totals.packed),
	};
	let average_speed = match totals.time.as_secs_f64() {
		0.0 => 0.0,
		seconds => totals.bytes as f64 / seconds,
	};
	let rows = [
		(Text::ResultLabel.load(), result(totals, ending)),
		(
			Text::SizeColumn.load(),
			Text::SizeChange.format(&[
				&format.bytes(source),
				&format.bytes(target),
				&format.percent(totals.packed, totals.unpacked()),
			]),
		),
		(Text::TimeLabel.load(), clock(totals.time)),
		(Text::SpeedLabel.load(), format.speed(average_speed)),
	];
	let skipped = failures
		.iter()
		.map(|failure| (failure.path.clone(), failure.reason.clone()));
	rows.into_iter().chain(skipped).collect()
}

fn result(totals: &Totals, ending: &Ending) -> String {
	let format = NumberFormat::user();
	let partially = match totals.is_extraction {
		true => Text::ExtractedPartially,
		false => Text::PackedPartially,
	};
	match ending {
		Ending::Whole => Text::Done.load(),
		Ending::Partial => partially.format(&[
			&format.count(totals.files_done),
			&format.count(totals.files_total),
		]),
		Ending::Cancelled => Text::Cancelled.load(),
		Ending::Failed(error) => error.clone(),
	}
}

fn stage_name(stage: Stage) -> String {
	let name = match stage {
		Stage::Scanning => Text::StageScanning,
		Stage::Comparing => Text::StageComparing,
		Stage::Packing => Text::StagePacking,
		Stage::Indexing => Text::StageIndexing,
		Stage::Extracting => Text::StageExtracting,
	};
	name.load()
}

fn time_left(snapshot: &Snapshot) -> String {
	if snapshot.average_speed == 0.0 {
		return UNKNOWN.to_owned();
	}
	let counters = &snapshot.counters;
	let left = counters.bytes_total.saturating_sub(counters.bytes_done);
	clock(Duration::from_secs_f64(
		left as f64 / snapshot.average_speed,
	))
}

/// Where the worker threads spent their time.
fn time_shares(counters: &Counters) -> String {
	let format = NumberFormat::user();
	let total = (counters.read_time + counters.codec_time + counters.write_time).as_nanos() as u64;
	let share = |time: Duration| format.percent(time.as_nanos() as u64, total);
	let shares = match counters.stage {
		Stage::Extracting => Text::ExtractionTimeShares,
		_ => Text::PackingTimeShares,
	};
	shares.format(&[
		&share(counters.read_time),
		&share(counters.codec_time),
		&share(counters.write_time),
	])
}

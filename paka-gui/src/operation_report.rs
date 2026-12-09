//! What the task windows say about an operation: live statistics while it runs,
//! a summary once it ends and what it skipped, in the language of the user
//! interface.

use std::iter;
use std::time::Duration;

use paka::report::Snapshot;
use paka::{Counters, Failure, SettingUse, Stage};

use crate::figures::{NumberFormat, UNKNOWN, clock};
use crate::preset;
use crate::strings::Text;
use crate::table::Row;

/// How an operation ended.
pub enum Ending {
	/// Every file was processed.
	Whole,
	/// Some files or folders were skipped.
	Partial,
	Cancelled,
	/// It stopped with this error.
	Failed(String),
}

/// The figures of the finished operations of a window, added up.
#[derive(Default)]
pub struct Totals {
	/// Bytes of file data processed.
	bytes: u64,
	/// Compressed bytes: written to the archives or read from them.
	packed: u64,
	/// Bytes of the files extracted, without those that could not be written.
	extracted: u64,
	time: Duration,
	is_extraction: bool,
	/// The settings the blocks packed were compressed with, in the order of their
	/// first use.
	settings: Vec<SettingUse>,
}

impl Totals {
	/// Adds the counters of an operation that took `time` and compressed blocks
	/// with `settings`.
	pub fn add(&mut self, counters: &Counters, time: Duration, settings: &[SettingUse]) {
		self.bytes += counters.bytes_done;
		self.packed += counters.packed_bytes;
		self.extracted += counters.extracted_bytes;
		self.time += time;
		self.is_extraction = counters.stage == Stage::Extracting;
		for used in settings {
			self.add_setting(used);
		}
	}

	fn add_setting(&mut self, added: &SettingUse) {
		match self
			.settings
			.iter_mut()
			.find(|used| used.setting == added.setting)
		{
			Some(used) => {
				used.blocks += added.blocks;
				used.bytes += added.bytes;
				used.packed_bytes += added.packed_bytes;
			}
			None => self.settings.push(*added),
		}
	}

	/// Bytes of the file data that came out whole: extracted, or read to be packed.
	fn unpacked(&self) -> u64 {
		match self.is_extraction {
			true => self.extracted,
			false => self.bytes,
		}
	}
}

/// The live statistics of a running operation, which compressed blocks with
/// `settings` so far.
pub fn live(snapshot: &Snapshot, settings: &[SettingUse], current_path: &str) -> Vec<Row> {
	let format = NumberFormat::user();
	let counters = &snapshot.counters;
	let threads = format.count(u64::from(counters.threads));
	let mut rows = vec![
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
	];
	rows.extend(setting_shares(settings));
	rows.extend([
		(Text::TimeSharesLabel.load(), time_shares(counters)),
		(Text::CurrentLabel.load(), current_path.to_owned()),
	]);
	rows
}

/// The summary of the finished operations, which skipped `skipped` files and
/// folders; the codecs, one a row, when they packed anything.
pub fn summary(totals: &Totals, ending: &Ending, skipped: usize) -> Vec<Row> {
	let format = NumberFormat::user();
	let (source, target) = match totals.is_extraction {
		true => (totals.packed, totals.unpacked()),
		false => (totals.unpacked(), totals.packed),
	};
	let average_speed = match totals.time.as_secs_f64() {
		0.0 => 0.0,
		seconds => totals.bytes as f64 / seconds,
	};
	let mut rows = vec![
		(Text::ResultLabel.load(), result(ending, skipped)),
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
	rows.splice(2..2, setting_shares(&totals.settings));
	rows
}

/// A row for every setting the blocks were compressed with, with its share of
/// the data; the label of the codecs on the first.
fn setting_shares(settings: &[SettingUse]) -> Vec<Row> {
	let uses: Vec<(String, u64)> = settings
		.iter()
		.map(|used| (preset::setting_name(used.setting), used.bytes))
		.collect();
	codec_shares(&uses)
}

/// A row for every codec named in `uses`, with its share of their bytes; the label
/// of the codecs on the first.
pub fn codec_shares(uses: &[(String, u64)]) -> Vec<Row> {
	let format = NumberFormat::user();
	let total = uses.iter().map(|(_, bytes)| bytes).sum();
	let labels = iter::once(Text::CodecsLabel.load()).chain(iter::repeat(String::new()));
	uses.iter()
		.zip(labels)
		.map(|((name, bytes), label)| (label, format!("{name} {}", format.percent(*bytes, total))))
		.collect()
}

/// The files and folders skipped, each with the reason.
pub fn skipped(failures: &[Failure]) -> Vec<Row> {
	let row = |failure: &Failure| (failure.path.clone(), failure.reason.to_string());
	failures.iter().map(row).collect()
}

fn result(ending: &Ending, skipped: usize) -> String {
	match ending {
		Ending::Whole => Text::Done.load(),
		Ending::Partial => {
			let skipped = NumberFormat::user().count(skipped as u64);
			Text::DoneWithSkipped.format(&[&skipped])
		}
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

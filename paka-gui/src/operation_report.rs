//! What the task windows say about an operation: live statistics while it runs,
//! a summary once it ends and what it skipped, in the language of the user
//! interface.

use std::iter;
use std::time::Duration;

use paka::report::{Mark, Snapshot, average_speed, busy_processors, is_noticeable};
use paka::{Counters, Failure, SettingUse, Stage, Tuning};

use crate::figures::{NumberFormat, UNKNOWN, clock};
use crate::job::Job;
use crate::messages;
use crate::preset;
use crate::strings::Text;
use crate::table::{Figure, Row};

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
	/// The processor time the process took in them.
	cpu_time: Duration,
	is_extraction: bool,
	/// The settings the blocks packed were compressed with, in the order of their
	/// first use.
	settings: Vec<SettingUse>,
	/// What the automatic choice priced the codec's time by in the end of the last
	/// packing that measured the disks.
	tuning: Option<Tuning>,
	findings: Findings,
	times: WorkerTimes,
}

impl Totals {
	/// Adds the figures of the job that ended.
	pub fn add(&mut self, job: &Job) {
		let progress = job.progress();
		let counters = progress.counters();
		self.bytes += counters.bytes_done + counters.duplicate_bytes;
		self.packed += counters.packed_bytes;
		self.extracted += counters.extracted_bytes;
		self.time += job.elapsed();
		self.cpu_time += job.cpu_time();
		self.is_extraction = counters.stage == Stage::Extracting;
		for used in &progress.settings() {
			self.add_setting(used);
		}
		self.tuning = progress.tuning().or(self.tuning);
		self.findings.add(&Findings::of(&counters));
		self.times.add(&WorkerTimes::of(&counters));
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

/// What packing found and tried besides the codecs.
#[derive(Clone, Copy, Default)]
struct Findings {
	duplicate_files: u64,
	duplicate_bytes: u64,
	incompressible_bytes: u64,
	trials: u64,
	won_trials: u64,
	moves: u64,
}

impl Findings {
	fn of(counters: &Counters) -> Self {
		Findings {
			duplicate_files: counters.duplicate_files,
			duplicate_bytes: counters.duplicate_bytes,
			incompressible_bytes: counters.incompressible_bytes,
			trials: counters.trials,
			won_trials: counters.won_trials,
			moves: counters.moves,
		}
	}

	fn add(&mut self, other: &Findings) {
		self.duplicate_files += other.duplicate_files;
		self.duplicate_bytes += other.duplicate_bytes;
		self.incompressible_bytes += other.incompressible_bytes;
		self.trials += other.trials;
		self.won_trials += other.won_trials;
		self.moves += other.moves;
	}

	/// The figure of the duplicates, if packing found any.
	fn duplicates_figure(&self) -> Option<Figure> {
		(self.duplicate_files > 0).then(|| Figure {
			label: Text::DuplicatesLabel.load(),
			value: duplicates(self.duplicate_files, self.duplicate_bytes),
			mark: Some(Mark::Duplicates),
		})
	}

	/// The rows of the data that hardly compresses and of the trials, where packing
	/// found or tried any.
	fn compression_rows(&self) -> Vec<Row> {
		let format = NumberFormat::user();
		let mut rows = Vec::new();
		if self.incompressible_bytes > 0 {
			rows.push((
				Text::IncompressibleLabel.load(),
				format.bytes(self.incompressible_bytes),
			));
		}
		if self.trials > 0 || self.moves > 0 {
			rows.push((
				Text::TrialsLabel.load(),
				format!(
					"{}, {}, {}",
					format.count(self.trials),
					Text::BetterValue.format(&[&format.count(self.won_trials)]),
					Text::MethodChangesValue.format(&[&format.count(self.moves)])
				),
			));
		}
		rows
	}
}

/// The time the worker threads spent reading, in the codec and writing.
#[derive(Clone, Copy, Default)]
struct WorkerTimes {
	read: Duration,
	codec: Duration,
	write: Duration,
}

impl WorkerTimes {
	fn of(counters: &Counters) -> Self {
		WorkerTimes {
			read: counters.read_time,
			codec: counters.codec_time,
			write: counters.write_time,
		}
	}

	fn add(&mut self, other: &WorkerTimes) {
		self.read += other.read;
		self.codec += other.codec;
		self.write += other.write;
	}

	/// The share of each, the codec's named by `codec_share`.
	fn shares(&self, codec_share: Text) -> String {
		let format = NumberFormat::user();
		let total = (self.read + self.codec + self.write).as_nanos() as u64;
		let share = |text: Text, time: Duration| {
			text.format(&[&format.percent(time.as_nanos() as u64, total)])
		};
		format!(
			"{}, {}, {}",
			share(Text::ReadingShare, self.read),
			share(codec_share, self.codec),
			share(Text::WritingShare, self.write)
		)
	}
}

/// Every label of the live statistics and of the summary.
pub const LABELS: &[Text] = &[
	Text::StageLabel,
	Text::ProgressLabel,
	Text::FilesLabel,
	Text::SpeedLabel,
	Text::TimeLabel,
	Text::CompressedLabel,
	Text::CodecsLabel,
	Text::DuplicatesLabel,
	Text::IncompressibleLabel,
	Text::TrialsLabel,
	Text::DiskLabel,
	Text::ProcessorsLabel,
	Text::CurrentLabel,
	Text::ResultLabel,
	Text::SizeColumn,
];

/// The live statistics of a running job, which compressed with `settings` so far.
pub fn live(snapshot: &Snapshot, job: &Job, settings: &[SettingUse]) -> Vec<Figure> {
	let format = NumberFormat::user();
	let counters = &snapshot.counters;
	let progress = job.progress();
	let stage = match progress.is_cancelled() {
		true => Text::StageCancelling.load(),
		false => stage_name(counters.stage),
	};
	let findings = Findings::of(counters);
	let work = counters.stage_work();
	let rows = [
		(
			Text::StageLabel.load(),
			format!(
				"{stage}, {}",
				Text::ThreadsValue.format(&[&format.count(u64::from(counters.threads))])
			),
		),
		(
			Text::ProgressLabel.load(),
			format!(
				"{} ({})",
				Text::PartOfWhole.format(&[&format.bytes(work.done), &format.bytes(work.total),]),
				format.percent(work.done, work.total)
			),
		),
		(
			Text::TimeLabel.load(),
			format!(
				"{}, {}",
				clock(snapshot.elapsed),
				Text::TimeLeftValue.format(&[&time_left(snapshot)])
			),
		),
		(
			String::new(),
			WorkerTimes::of(counters).shares(codec_share(counters.stage == Stage::Extracting)),
		),
		(
			Text::SpeedLabel.load(),
			format!(
				"{}, {}",
				format.speed(snapshot.speed),
				Text::AverageValue.format(&[&format.speed(snapshot.average_speed)])
			),
		),
		(
			Text::FilesLabel.load(),
			format!(
				"{}, {}",
				Text::PartOfWhole.format(&[
					&format.count(counters.files_done),
					&format.count(counters.files_total),
				]),
				Text::SkippedValue.format(&[&format.count(counters.skipped)])
			),
		),
	];
	let mut figures: Vec<Figure> = rows.into_iter().map(Figure::from).collect();
	figures.extend(findings.duplicates_figure());
	figures.push(Figure::from((
		Text::CompressedLabel.load(),
		Text::CompressedValue.format(&[
			&format.bytes(counters.packed_bytes),
			&format.percent(counters.packed_bytes, counters.bytes_done),
		]),
	)));
	figures.extend(setting_shares(settings));
	let rest = findings
		.compression_rows()
		.into_iter()
		.chain([processors_row(job.cpu_time(), job.elapsed())]);
	figures.extend(rest.map(Figure::from));
	let tuning = progress.tuning().map(tuning_rows).into_iter().flatten();
	figures.extend(tuning.map(Figure::from));
	figures.push(Figure::from((
		Text::CurrentLabel.load(),
		job.current_path(snapshot).to_owned(),
	)));
	figures
}

/// The summary of the finished operations, which skipped `skipped` files and
/// folders; the codecs, one a row, when they packed anything.
pub fn summary(totals: &Totals, ending: &Ending, skipped: usize) -> Vec<Figure> {
	let format = NumberFormat::user();
	let (source, target) = match totals.is_extraction {
		true => (totals.packed, totals.unpacked()),
		false => (totals.unpacked(), totals.packed),
	};
	let rows = [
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
		(
			String::new(),
			totals.times.shares(codec_share(totals.is_extraction)),
		),
		(
			Text::SpeedLabel.load(),
			format.speed(average_speed(totals.bytes, totals.time)),
		),
	];
	let mut figures: Vec<Figure> = rows.into_iter().map(Figure::from).collect();
	figures.extend(totals.findings.duplicates_figure());
	figures.extend(setting_shares(&totals.settings));
	let rest = totals
		.findings
		.compression_rows()
		.into_iter()
		.chain([processors_row(totals.cpu_time, totals.time)]);
	figures.extend(rest.map(Figure::from));
	let tuning = totals.tuning.map(tuning_rows).into_iter().flatten();
	figures.extend(tuning.map(Figure::from));
	figures
}

/// How fast the disks gave the blocks of every thread reading at once and one
/// block read alone, and how much of the threads' time is spent waiting for them.
fn tuning_rows(tuning: Tuning) -> Vec<Row> {
	let format = NumberFormat::user();
	let disk = tuning.disk;
	lines(
		Text::DiskLabel,
		[
			Text::AllThreadsValue.format(&[&format.speed(disk.concurrent_speed)]),
			Text::OneThreadValue.format(&[&format.speed(1.0 / disk.solo_seconds)]),
			Text::WaitingValue.format(&[&format.share(tuning.free_codec_share)]),
		],
	)
}

/// How many logical processors the process kept busy on average while it took
/// `cpu_time` in `time`.
fn processors_row(cpu_time: Duration, time: Duration) -> Row {
	let format = NumberFormat::user();
	(
		Text::ProcessorsLabel.load(),
		Text::ProcessorsValue.format(&[
			&format.tenths(busy_processors(cpu_time, time)),
			&format.count(paka::default_threads() as u64),
		]),
	)
}

/// A figure for every setting the blocks were compressed with, marked with its
/// colour, with the bytes it packed and what to, but for those that packed only a
/// trace of the bytes; the label of the codecs on the first.
fn setting_shares(settings: &[SettingUse]) -> Vec<Figure> {
	let total = settings.iter().map(|used| used.bytes).sum();
	let shown = settings
		.iter()
		.filter(|used| is_noticeable(used.bytes, total));
	let labels = iter::once(Text::CodecsLabel.load()).chain(iter::repeat(String::new()));
	let figure = |(label, used): (String, &SettingUse)| Figure {
		label,
		value: share_value(&CodecShare {
			name: preset::setting_name(used.setting),
			bytes: used.bytes,
			packed_bytes: used.packed_bytes,
		}),
		mark: Some(Mark::Setting(used.setting)),
	};
	labels.zip(shown).map(figure).collect()
}

/// The data a codec, or a setting of one, packed.
pub struct CodecShare {
	pub name: String,
	/// The bytes it packed.
	pub bytes: u64,
	/// What it packed them to.
	pub packed_bytes: u64,
}

/// A row for every codec of `shares`, under its name, with the bytes it packed and
/// what to, but for those that packed only a trace of the bytes.
pub fn codec_shares(shares: &[CodecShare]) -> Vec<Row> {
	let total: u64 = shares.iter().map(|share| share.bytes).sum();
	let row = |share: &CodecShare| {
		let change = size_change(share.bytes, share.packed_bytes);
		(share.name.clone(), change)
	};
	shares
		.iter()
		.filter(|share| is_noticeable(share.bytes, total))
		.map(row)
		.collect()
}

/// The name of the codec of the share, the bytes it packed and what to.
fn share_value(share: &CodecShare) -> String {
	let change = size_change(share.bytes, share.packed_bytes);
	format!("{}: {change}", share.name)
}

/// The bytes packed, what to, and what part of them that is.
pub fn size_change(bytes: u64, packed_bytes: u64) -> String {
	let format = NumberFormat::user();
	Text::SizeChange.format(&[
		&format.bytes(bytes),
		&format.bytes(packed_bytes),
		&format.percent(packed_bytes, bytes),
	])
}

/// How many duplicates there are and how many bytes they take.
pub fn duplicates(count: u64, bytes: u64) -> String {
	let format = NumberFormat::user();
	format!("{} ({})", format.count(count), format.bytes(bytes))
}

/// The values under one label, one a row.
pub fn lines(label: Text, values: impl IntoIterator<Item = String>) -> Vec<Row> {
	let labels = iter::once(label.load()).chain(iter::repeat(String::new()));
	labels.zip(values).collect()
}

/// The files and folders skipped, each with the reason.
pub fn skipped(failures: &[Failure]) -> Vec<Row> {
	let row = |failure: &Failure| (failure.path.clone(), messages::skip_reason(&failure.reason));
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
	let left = snapshot.counters.stage_work().left();
	clock(Duration::from_secs_f64(
		left as f64 / snapshot.average_speed,
	))
}

/// The name of the share of the time the codec took.
fn codec_share(is_extraction: bool) -> Text {
	match is_extraction {
		true => Text::DecompressingShare,
		false => Text::CompressingShare,
	}
}

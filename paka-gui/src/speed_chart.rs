//! What the speed chart of a task window shows: how fast the current stage went
//! through its work since it began, the whole stage in the width of the chart,
//! and how much of what it read it wrote once compressed.

use paka::report::Snapshot;
use paka::{CodecSetting, Stage};

/// Above this many samples, neighbours merge in pairs, and each sample after that
/// stands for twice as many readings.
const MOST_SAMPLES: usize = 512;
/// Weight of the newest reading in the compression ratio shown; the rest smooths
/// the jumps between blocks that compress differently.
const RATIO_SMOOTHING: f64 = 0.3;

/// How fast the work went while one or more readings were taken.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
	/// Bytes of the work a second.
	pub speed: f64,
	/// The size of the bytes compressed relative to their size before; none while
	/// nothing compressed them.
	pub ratio: Option<f64>,
	/// The setting that compressed most of them; none while nothing did.
	pub setting: Option<CodecSetting>,
}

impl Sample {
	/// Bytes a second of what the work wrote once compressed, if it compressed.
	pub fn compressed_speed(&self) -> Option<f64> {
		self.ratio.map(|ratio| self.speed * ratio)
	}

	/// The sample of `self` and the later `next` together.
	fn merged(self, next: Sample) -> Sample {
		Sample {
			speed: (self.speed + next.speed) / 2.0,
			ratio: next.ratio.or(self.ratio),
			setting: next.setting.or(self.setting),
		}
	}
}

/// The readings gathered for the next sample.
#[derive(Clone, Copy)]
struct Gathered {
	speed_sum: f64,
	count: usize,
	latest: Sample,
}

/// The bytes of the work and what they were compressed to, as last read.
#[derive(Clone, Copy)]
struct Bytes {
	done: u64,
	packed: u64,
}

/// The samples of the current stage, with the average speed and the speed of the
/// disks to draw them against.
pub struct SpeedChart {
	stage: Stage,
	samples: Vec<Sample>,
	/// Readings each sample stands for.
	span: usize,
	gathered: Option<Gathered>,
	bytes: Option<Bytes>,
	ratio: Option<f64>,
	average_speed: f64,
	disk_speed: Option<f64>,
}

impl Default for SpeedChart {
	fn default() -> Self {
		SpeedChart {
			stage: Stage::Scanning,
			samples: Vec::new(),
			span: 1,
			gathered: None,
			bytes: None,
			ratio: None,
			average_speed: 0.0,
			disk_speed: None,
		}
	}
}

impl SpeedChart {
	/// Adds a reading of the work, which `setting` compressed the most of since the
	/// last one, while the disks give `disk_speed` bytes a second to every thread
	/// reading at once, if packing measured them.
	pub fn record(
		&mut self,
		snapshot: &Snapshot,
		setting: Option<CodecSetting>,
		disk_speed: Option<f64>,
	) {
		let stage = snapshot.counters.stage;
		// Writing the index goes on with the work of packing.
		if stage != self.stage && stage != Stage::Indexing {
			*self = SpeedChart {
				stage,
				..SpeedChart::default()
			};
		}
		self.follow_ratio(snapshot);
		// The average of writing the index, which reads nothing, is not that of packing.
		if stage == self.stage {
			self.average_speed = snapshot.average_speed;
		}
		self.disk_speed = disk_speed.or(self.disk_speed);
		self.gather(Sample {
			speed: snapshot.speed,
			ratio: self.ratio,
			setting,
		});
	}

	/// The samples from the beginning of the stage.
	pub fn samples(&self) -> &[Sample] {
		&self.samples
	}

	/// Average speed of the stage in bytes a second.
	pub fn average_speed(&self) -> f64 {
		self.average_speed
	}

	/// The bytes a second the disks give to every thread reading at once, if
	/// packing measured them.
	pub fn disk_speed(&self) -> Option<f64> {
		self.disk_speed
	}

	/// The highest of the speeds of the samples and the average; the disks are
	/// often so much faster that the samples would flatten under them.
	pub fn top_speed(&self) -> f64 {
		let samples = self.samples.iter().map(|sample| sample.speed);
		samples.chain([self.average_speed]).fold(0.0, f64::max)
	}

	/// Follows what the bytes done since the last reading were compressed to.
	fn follow_ratio(&mut self, snapshot: &Snapshot) {
		let counters = &snapshot.counters;
		let now = Bytes {
			done: counters.bytes_done,
			packed: counters.packed_bytes,
		};
		if let Some(before) = self.bytes
			&& now.done > before.done
		{
			let latest =
				now.packed.saturating_sub(before.packed) as f64 / (now.done - before.done) as f64;
			let ratio = self.ratio.unwrap_or(latest);
			self.ratio = Some(ratio + (latest - ratio) * RATIO_SMOOTHING);
		}
		self.bytes = Some(now);
	}

	/// Adds the reading to those of the next sample, and the sample to the chart
	/// once it has the readings it stands for.
	fn gather(&mut self, reading: Sample) {
		let gathered = match self.gathered.take() {
			Some(gathered) => Gathered {
				speed_sum: gathered.speed_sum + reading.speed,
				count: gathered.count + 1,
				latest: reading,
			},
			None => Gathered {
				speed_sum: reading.speed,
				count: 1,
				latest: reading,
			},
		};
		if gathered.count < self.span {
			self.gathered = Some(gathered);
			return;
		}
		self.samples.push(Sample {
			speed: gathered.speed_sum / gathered.count as f64,
			..gathered.latest
		});
		if self.samples.len() > MOST_SAMPLES {
			self.samples = self
				.samples
				.chunks(2)
				.map(|pair| {
					pair.iter()
						.copied()
						.reduce(Sample::merged)
						.expect("a chunk is not empty")
				})
				.collect();
			self.span *= 2;
		}
	}
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use paka::{Counters, Lzma2Level};

	use super::*;

	const LZMA2: Option<CodecSetting> = Some(CodecSetting::Lzma2(Lzma2Level::Normal));

	fn snapshot(stage: Stage, speed: f64, done: u64, packed: u64) -> Snapshot {
		Snapshot {
			counters: Counters {
				stage,
				bytes_done: done,
				packed_bytes: packed,
				..counters()
			},
			elapsed: Duration::ZERO,
			speed,
			average_speed: speed,
		}
	}

	fn counters() -> Counters {
		paka::Progress::new().counters()
	}

	#[test]
	fn each_reading_adds_a_sample_with_its_speed_and_setting() {
		let mut chart = SpeedChart::default();
		chart.record(&snapshot(Stage::Packing, 100.0, 0, 0), None, None);
		chart.record(&snapshot(Stage::Packing, 200.0, 10, 4), LZMA2, None);

		let speeds: Vec<f64> = chart.samples().iter().map(|sample| sample.speed).collect();

		assert_eq!(speeds, [100.0, 200.0]);
		assert_eq!(chart.samples()[1].setting, LZMA2);
	}

	#[test]
	fn the_compressed_speed_follows_what_the_bytes_done_were_compressed_to() {
		let mut chart = SpeedChart::default();
		chart.record(&snapshot(Stage::Packing, 100.0, 0, 0), None, None);
		chart.record(&snapshot(Stage::Packing, 100.0, 10, 4), LZMA2, None);

		assert_eq!(chart.samples()[1].compressed_speed(), Some(40.0));
	}

	#[test]
	fn work_that_nothing_compressed_has_no_compressed_speed() {
		let mut chart = SpeedChart::default();
		chart.record(&snapshot(Stage::Comparing, 100.0, 0, 0), None, None);

		assert_eq!(chart.samples()[0].compressed_speed(), None);
	}

	#[test]
	fn a_new_stage_starts_the_chart_anew_but_writing_the_index_goes_on_with_packing() {
		let mut chart = SpeedChart::default();
		chart.record(&snapshot(Stage::Comparing, 100.0, 0, 0), None, None);
		chart.record(&snapshot(Stage::Packing, 200.0, 0, 0), None, None);
		chart.record(&snapshot(Stage::Indexing, 0.0, 0, 0), None, None);

		let speeds: Vec<f64> = chart.samples().iter().map(|sample| sample.speed).collect();

		assert_eq!(speeds, [200.0, 0.0]);
	}

	#[test]
	fn writing_the_index_keeps_the_average_speed_of_packing() {
		let mut chart = SpeedChart::default();
		chart.record(&snapshot(Stage::Packing, 200.0, 0, 0), None, None);
		chart.record(&snapshot(Stage::Indexing, 0.0, 0, 0), None, None);

		assert_eq!(chart.average_speed(), 200.0);
	}

	#[test]
	fn too_many_samples_merge_in_pairs_and_later_readings_gather_by_twos() {
		let mut chart = SpeedChart::default();
		for reading in 0..=MOST_SAMPLES + 2 {
			let speed = if reading % 2 == 0 { 100.0 } else { 300.0 };
			chart.record(&snapshot(Stage::Packing, speed, 0, 0), None, None);
		}

		// The pairs, the sample left without one, and the last two readings.
		assert_eq!(chart.samples().len(), MOST_SAMPLES / 2 + 2);
		assert_eq!(chart.samples()[0].speed, 200.0);
		assert_eq!(chart.samples()[MOST_SAMPLES / 2 + 1].speed, 200.0);
	}

	#[test]
	fn the_top_speed_leaves_out_the_disks() {
		let mut chart = SpeedChart::default();
		chart.record(&snapshot(Stage::Packing, 100.0, 0, 0), None, Some(500.0));

		assert_eq!(chart.top_speed(), 100.0);
	}
}

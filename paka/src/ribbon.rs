//! What a map of the blocks shows, in the window and on the command line: the
//! work of the current stage, each stretch of it marked with the setting
//! that compressed it, and the duplicates after it. The counters tell only how much
//! each setting packed in all, so the ribbon follows what they add from one reading
//! to the next.

use crate::codec::CodecSetting;
use crate::progress::{Counters, SettingUse, Stage, Work};

/// Above this many stretches, neighbours merge in pairs; a block map never has
/// more than a few hundred cells.
const MOST_STRETCHES: usize = 1024;

/// A stretch of the work of a stage and the setting that compressed it; none when
/// nothing compressed it, as while extracting.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stretch {
	/// Where it ends, in bytes of the work of the stage.
	end: u64,
	setting: Option<CodecSetting>,
	/// What the settings packed its bytes to.
	packed: u64,
}

/// An equal part of the work of the stage, as a cell of the block map shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapCell {
	/// The setting that compressed most of what is done of it.
	pub setting: Option<CodecSetting>,
	/// How much of it is done, from 0 to 1.
	pub filled: f64,
	/// The size of its bytes compressed relative to their size before; none when
	/// nothing compressed them.
	pub ratio: Option<f64>,
}

/// The stretches of the work of the current stage, the settings as last read, and
/// the duplicates the block map shows after the work.
pub struct CodecRibbon {
	stage: Stage,
	stretches: Vec<Stretch>,
	work: Work,
	settings: Vec<SettingUse>,
	/// The bytes of the duplicates, which the stage does not read.
	duplicate_bytes: u64,
}

impl Default for CodecRibbon {
	fn default() -> Self {
		CodecRibbon {
			stage: Stage::Scanning,
			stretches: Vec::new(),
			work: Work { done: 0, total: 0 },
			settings: Vec::new(),
			duplicate_bytes: 0,
		}
	}
}

impl CodecRibbon {
	/// Follows the counters and the settings as just read: the work of the stage
	/// and, while packing, the duplicates, which packing leaves out of its work.
	pub fn follow(&mut self, counters: &Counters, settings: Vec<SettingUse>) {
		// Writing the index goes on with the work of packing; every other stage
		// counts its work anew.
		let goes_on = self.stage == Stage::Packing && counters.stage == Stage::Indexing;
		if counters.stage != self.stage && !goes_on {
			self.stage = counters.stage;
			self.stretches.clear();
		}
		self.record(counters.stage_work(), settings);
		self.duplicate_bytes = match counters.stage {
			Stage::Packing | Stage::Indexing => counters.duplicate_bytes,
			_ => 0,
		};
	}

	/// Follows the work of the stage and the settings as just read. The bytes done
	/// since the last reading go to the setting that packed the most since, or to
	/// that of the stretch before when none packed anything.
	fn record(&mut self, work: Work, settings: Vec<SettingUse>) {
		let setting = most_grown(&self.settings, &settings).or_else(|| self.latest_setting());
		let packed = packed_bytes(&settings).saturating_sub(packed_bytes(&self.settings));
		self.extend(work.done, setting, packed);
		self.work = work;
		self.settings = settings;
	}

	/// How many of `count` cells the work of the stage takes; the duplicates take
	/// the rest.
	pub fn work_cells(&self, count: usize) -> usize {
		let whole = self.work.total + self.duplicate_bytes;
		match whole {
			0 => count,
			_ => (count as f64 * self.work.total as f64 / whole as f64).round() as usize,
		}
	}

	/// The setting of the latest stretch; none before the first, or when nothing
	/// compressed it.
	pub fn latest_setting(&self) -> Option<CodecSetting> {
		self.stretches.last().and_then(|stretch| stretch.setting)
	}

	/// The work of the stage in `count` equal cells, from the first: each with the
	/// setting of the stretch that takes the most of it.
	pub fn cells(&self, count: usize) -> impl Iterator<Item = MapCell> + '_ {
		let done = self.stretches.last().map_or(0, |last| last.end) as f64;
		// A cell holds a byte at least, so that work of nothing leaves them empty.
		let per_cell = (self.work.total as f64 / count as f64).max(1.0);
		let mut first = 0;
		(0..count).map(move |index| {
			let from = index as f64 * per_cell;
			let to = from + per_cell;
			while self
				.stretches
				.get(first)
				.is_some_and(|stretch| stretch.end as f64 <= from)
			{
				first += 1;
			}
			let overlap = |index: usize| {
				let start = self.start_of(index) as f64;
				(self.stretches[index].end as f64).min(to) - start.max(from)
			};
			let widest = (first..self.stretches.len())
				.take_while(|&index| (self.start_of(index) as f64) < to)
				.max_by(|&one, &other| overlap(one).total_cmp(&overlap(other)));
			MapCell {
				setting: widest.and_then(|index| self.stretches[index].setting),
				filled: ((done - from) / per_cell).clamp(0.0, 1.0),
				ratio: widest.and_then(|index| self.ratio_of(index)),
			}
		})
	}

	/// Where the stretch at `index` begins.
	fn start_of(&self, index: usize) -> u64 {
		match index {
			0 => 0,
			_ => self.stretches[index - 1].end,
		}
	}

	/// What the stretch at `index` was compressed to relative to its size before.
	fn ratio_of(&self, index: usize) -> Option<f64> {
		let stretch = &self.stretches[index];
		let len = stretch.end - self.start_of(index);
		(stretch.setting.is_some() && len > 0).then(|| stretch.packed as f64 / len as f64)
	}

	fn extend(&mut self, end: u64, setting: Option<CodecSetting>, packed: u64) {
		match self.stretches.last_mut() {
			Some(last) if last.setting == setting || end <= last.end => {
				last.end = last.end.max(end);
				last.packed += packed;
			}
			_ if end > 0 => self.stretches.push(Stretch {
				end,
				setting,
				packed,
			}),
			_ => {}
		}
		if self.stretches.len() > MOST_STRETCHES {
			self.merge_pairs();
		}
	}

	/// Halves the stretches: each pair becomes one with the setting of the longer
	/// of the two.
	fn merge_pairs(&mut self) {
		let mut start = 0;
		let mut merged: Vec<Stretch> = self
			.stretches
			.chunks(2)
			.map(|pair| {
				let (first, last) = (pair[0], pair[pair.len() - 1]);
				let longer = match first.end - start >= last.end - first.end {
					true => first,
					false => last,
				};
				start = last.end;
				Stretch {
					end: last.end,
					setting: longer.setting,
					packed: pair.iter().map(|stretch| stretch.packed).sum(),
				}
			})
			.collect();
		merged.dedup_by(|later, earlier| {
			let is_same = later.setting == earlier.setting;
			if is_same {
				earlier.end = later.end;
				earlier.packed += later.packed;
			}
			is_same
		});
		self.stretches = merged;
	}
}

fn packed_bytes(settings: &[SettingUse]) -> u64 {
	settings.iter().map(|used| used.packed_bytes).sum()
}

/// The setting whose bytes grew the most from `before` to `now`; none when none
/// grew.
fn most_grown(before: &[SettingUse], now: &[SettingUse]) -> Option<CodecSetting> {
	let bytes_before = |setting| {
		before
			.iter()
			.find(|used| used.setting == setting)
			.map_or(0, |used| used.bytes)
	};
	now.iter()
		.map(|used| {
			(
				used.bytes.saturating_sub(bytes_before(used.setting)),
				used.setting,
			)
		})
		.filter(|&(grown, _)| grown > 0)
		.max_by_key(|&(grown, _)| grown)
		.map(|(_, setting)| setting)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::codec::Lzma2Level;
	use crate::progress::Progress;

	const ZSTD: CodecSetting = CodecSetting::Zstd { level: 3 };
	const LZMA2: CodecSetting = CodecSetting::Lzma2(Lzma2Level::Normal);

	fn work(done: u64) -> Work {
		Work { done, total: 100 }
	}

	fn used(setting: CodecSetting, bytes: u64) -> SettingUse {
		SettingUse {
			setting,
			blocks: 1,
			bytes,
			packed_bytes: bytes / 2,
		}
	}

	/// The settings of the work in cells of a tenth of it each.
	fn settings_by_tenths(ribbon: &CodecRibbon) -> Vec<Option<CodecSetting>> {
		ribbon.cells(10).map(|cell| cell.setting).collect()
	}

	#[test]
	fn the_bytes_done_go_to_the_setting_that_packed_the_most_since_the_last_reading() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(20), vec![used(ZSTD, 20)]);
		ribbon.record(work(50), vec![used(ZSTD, 25), used(LZMA2, 25)]);

		let settings = settings_by_tenths(&ribbon);

		assert_eq!(
			settings[..6],
			[
				Some(ZSTD),
				Some(ZSTD),
				Some(LZMA2),
				Some(LZMA2),
				Some(LZMA2),
				None
			]
		);
	}

	#[test]
	fn the_bytes_done_while_no_setting_packed_go_to_the_stretch_before() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(20), vec![used(LZMA2, 20)]);
		ribbon.record(work(30), vec![used(LZMA2, 20)]);

		let settings = settings_by_tenths(&ribbon);

		assert_eq!(settings[..4], [Some(LZMA2), Some(LZMA2), Some(LZMA2), None]);
	}

	#[test]
	fn work_that_nothing_compressed_has_no_setting() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(40), Vec::new());

		let cells: Vec<MapCell> = ribbon.cells(1).collect();

		assert_eq!((cells[0].setting, cells[0].ratio), (None, None));
	}

	#[test]
	fn the_stage_after_finding_similar_files_starts_the_ribbon_anew() {
		let mut ribbon = CodecRibbon::default();
		let arranging = Counters {
			stage: Stage::Arranging,
			arranging: work(10),
			..Progress::new().counters()
		};
		let packing = Counters {
			stage: Stage::Packing,
			bytes_done: 20,
			bytes_total: 100,
			..arranging
		};

		ribbon.follow(&arranging, Vec::new());
		ribbon.follow(&packing, vec![used(ZSTD, 20)]);

		let settings = settings_by_tenths(&ribbon);
		assert_eq!(settings[..3], [Some(ZSTD), Some(ZSTD), None]);
	}

	#[test]
	fn writing_the_index_goes_on_with_the_ribbon_of_packing() {
		let mut ribbon = CodecRibbon::default();
		let packing = Counters {
			stage: Stage::Packing,
			bytes_done: 100,
			bytes_total: 100,
			..Progress::new().counters()
		};
		let indexing = Counters {
			stage: Stage::Indexing,
			..packing
		};

		ribbon.follow(&packing, vec![used(ZSTD, 100)]);
		ribbon.follow(&indexing, vec![used(ZSTD, 100)]);

		assert_eq!(settings_by_tenths(&ribbon), [Some(ZSTD); 10]);
	}

	#[test]
	fn packing_that_no_reading_saw_does_not_go_on_from_the_stage_before() {
		let mut ribbon = CodecRibbon::default();
		let arranging = Counters {
			stage: Stage::Arranging,
			arranging: work(100),
			..Progress::new().counters()
		};
		let indexing = Counters {
			stage: Stage::Indexing,
			bytes_done: 100,
			bytes_total: 100,
			..arranging
		};

		ribbon.follow(&arranging, Vec::new());
		ribbon.follow(&indexing, vec![used(ZSTD, 100)]);

		assert_eq!(settings_by_tenths(&ribbon), [Some(ZSTD); 10]);
	}

	#[test]
	fn too_many_stretches_merge_in_pairs_into_the_setting_of_the_longer() {
		let mut ribbon = CodecRibbon::default();
		let mut packed = [0; 2];
		// Zstandard and LZMA2 take turns, LZMA2 with stretches twice as long; the
		// last stretch, of Zstandard, is left without a pair.
		for reading in 1..=MOST_STRETCHES as u64 + 1 {
			let (index, bytes) = match reading % 2 {
				0 => (1, 2),
				_ => (0, 1),
			};
			packed[index] += bytes;
			let settings = vec![used(ZSTD, packed[0]), used(LZMA2, packed[1])];
			let done = packed.iter().sum();
			ribbon.record(Work { done, total: done }, settings);
		}

		let byte_count = packed.iter().sum::<u64>() as usize;
		let mut settings: Vec<Option<CodecSetting>> =
			ribbon.cells(byte_count).map(|cell| cell.setting).collect();
		settings.dedup();

		assert_eq!(settings, [Some(LZMA2), Some(ZSTD)]);
	}

	#[test]
	fn each_cell_takes_the_setting_of_the_stretch_that_takes_the_most_of_it() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(20), vec![used(ZSTD, 20)]);
		ribbon.record(work(100), vec![used(ZSTD, 20), used(LZMA2, 80)]);

		let settings: Vec<Option<CodecSetting>> =
			ribbon.cells(2).map(|cell| cell.setting).collect();

		assert_eq!(settings, [Some(LZMA2), Some(LZMA2)]);
	}

	#[test]
	fn a_cell_is_filled_as_far_as_the_work_is_done() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(75), vec![used(ZSTD, 75)]);

		let filled: Vec<f64> = ribbon.cells(2).map(|cell| cell.filled).collect();

		assert_eq!(filled, [1.0, 0.5]);
	}

	#[test]
	fn a_cell_shows_what_its_stretch_was_compressed_to() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(40), vec![used(ZSTD, 40)]);

		let ratios: Vec<Option<f64>> = ribbon.cells(1).map(|cell| cell.ratio).collect();

		assert_eq!(ratios, [Some(0.5)]);
	}

	#[test]
	fn the_cells_of_work_of_nothing_are_empty() {
		let ribbon = CodecRibbon::default();

		let filled: Vec<f64> = ribbon.cells(2).map(|cell| cell.filled).collect();

		assert_eq!(filled, [0.0, 0.0]);
	}

	#[test]
	fn the_duplicates_take_the_cells_of_their_share_of_the_bytes() {
		let mut ribbon = CodecRibbon::default();
		ribbon.record(work(30), vec![used(ZSTD, 30)]);
		ribbon.duplicate_bytes = 300;

		let work_cells = ribbon.work_cells(4);

		assert_eq!(work_cells, 1);
	}
}

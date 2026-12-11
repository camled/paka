//! Learns, block by block, what the rungs give on each class of data the probe
//! tells apart, and picks the rung of each block from what it learned.

use std::time::Duration;

use crate::choice::{Estimate, Preference, choose};
use crate::codec::CodecSetting;
use crate::disk_gauge::DiskSpeed;
use crate::ladder::Rung;
use crate::progress::BlockReport;
use crate::regulator::{Compression, PriceRegulator, Tuning};

/// A block whose slices the probe cannot shrink below this share of their size
/// is packed with [`INCOMPRESSIBLE_RUNG`], and teaches nothing: the codecs pass
/// over such data far faster than over data that compresses.
const INCOMPRESSIBLE: f64 = 0.95;
/// Zstandard level 5: no stronger rung shrinks the slices of an incompressible
/// block, yet this one finds repeats far apart in it, such as the same files packed
/// twice, as fast as the fastest rung passes over it.
const INCOMPRESSIBLE_RUNG: usize = 1;
/// Data that the strongest rung packs within this many seconds is packed with it:
/// there is no time worth saving.
const SMALL_DATA_SECONDS: f64 = 0.5;
/// The bounds of the classes of blocks by what the probe found: the blocks of a
/// class compress alike, whichever file they come from.
/// The bytes a second of packing has to save for the fast choice, and for the
/// strong one.
pub(crate) const FAST_RATE: f64 = 300e6;
pub(crate) const STRONG_RATE: f64 = 3e6;
const END_RATES: [f64; 2] = [FAST_RATE, STRONG_RATE];
/// The places of the fast choice and of the strong one where the two are kept.
const FAST: usize = 0;
const STRONG: usize = 1;
const CLASS_BOUNDS: [f64; 9] = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.7, INCOMPRESSIBLE];
/// A class moves to a stronger rung once that promises to cost less, in size and
/// time together, by this share of what its rung costs, and to a faster rung by
/// the other share: less is within what is learned, and stronger rungs take longer
/// in packing than on their own, while their sizes hold.
const RAISING_MARGIN: f64 = 0.03;
const LOWERING_MARGIN: f64 = 0.01;
/// How many blocks are tried with the rung above and with the rung below the
/// first time, and in the direction a class moved each time one does.
const TRIALS: u32 = 2;
/// A trial takes at most this share of the time packing the rest is expected to
/// take, at the rung of the block or at the speed packing kept so far, whichever
/// is shorter: a longer one would hold up the end of packing.
const TRIAL_SHARE: f64 = 0.25;
/// How many pairs of blocks weigh as much as the ladder in what is expected of
/// two neighbouring rungs: sizes differ from block to block less than times.
const SIZE_SHRINKAGE: f64 = 16.0;
const TIME_SHRINKAGE: f64 = 16.0;
/// Blocks shorter than this tell too little of the rungs to learn from: the
/// time of starting the codec weighs in them.
const SHORTEST_LEARNED: u64 = 1 << 20;
/// What a block shows is taken as at most this many times what was expected,
/// and at least its inverse.
const LARGEST_SURPRISE: f64 = 4.0;

/// Picks the rung of each block and learns from what came of it.
#[derive(Debug)]
pub(crate) struct Tuner {
	/// The rungs to pick from, from the fastest.
	rungs: &'static [Rung],
	/// The share of what the strong choice saves over the fast one to go for.
	gain_share: f64,
	threads: f64,
	/// Whether the strongest rung packs all the data in no time.
	is_small: bool,
	/// The bytes of the blocks not advised yet.
	remaining: f64,
	/// The blocks advised a rung by what was learned.
	blocks: u32,
	/// The trials wanted with the rung above a block's, and with the rung below.
	wanted: Wanted,
	has_learned: bool,
	classes: Vec<Class>,
	/// What the blocks of every class showed: what a class leans on until it shows
	/// enough itself.
	all: Class,
	/// Prices the codec's time by how much of it shows in the packing time.
	regulator: PriceRegulator,
}

/// The rung picked for a block, and what the tuner needs to learn from it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Advice {
	pub rung: usize,
	/// A neighbouring rung to compress the block with as well, to learn how the
	/// two compare; the smaller result is kept.
	pub trial: Option<usize>,
	pub compressibility: f64,
	/// Whether the class of the block moved to its rung with it.
	pub moved: bool,
}

impl Advice {
	/// Whether the block hardly compresses: it is packed with [`INCOMPRESSIBLE_RUNG`]
	/// and teaches nothing.
	pub fn is_incompressible(&self) -> bool {
		self.compressibility > INCOMPRESSIBLE
	}
}

/// What a rung made of a block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Measurement {
	pub packed_bytes: u64,
	pub codec_time: Duration,
}

#[derive(Clone, Copy, Debug, Default)]
struct Wanted {
	above: u32,
	below: u32,
}

/// What the tuner learned of one class of blocks.
#[derive(Debug)]
struct Class {
	/// The size every rung gave over the size the ladder expects.
	sizes: Learning,
	/// The time every rung took over the time the ladder expects.
	times: Learning,
	/// The rungs of the fast choice and of the strong one for the blocks of the
	/// class, once one came.
	ends: [Option<usize>; 2],
	/// The share of a block owed to the stronger of the two rungs the blocks of
	/// the class are shared between.
	owed: f64,
}

/// The rung one of the two choices had for a class, and has now.
#[derive(Clone, Copy)]
struct Settled {
	from: usize,
	to: usize,
}

/// What happened over what was expected, as logarithms of the ratios: rung by
/// rung, and between neighbouring rungs on the same blocks, which the probe
/// cannot blur.
#[derive(Clone, Debug)]
struct Learning {
	levels: Vec<Mean>,
	/// Between every rung and the one above it.
	steps: Vec<Mean>,
	/// How many pairs weigh as much as what a step is drawn toward.
	shrinkage: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Mean {
	sum: f64,
	count: u32,
}

impl Tuner {
	/// A tuner picking from `rungs`, at least one, for `total` bytes packed on
	/// `threads`, at least `min_speed` bytes a second if given.
	pub fn new(
		preference: Preference,
		rungs: &'static [Rung],
		threads: usize,
		total: u64,
		min_speed: Option<u64>,
	) -> Self {
		let strongest = rungs.last().expect("at least one rung");
		Tuner {
			rungs,
			gain_share: preference.gain_share(),
			threads: threads as f64,
			is_small: total as f64 / strongest.encode_speed / threads as f64 <= SMALL_DATA_SECONDS,
			remaining: total as f64,
			blocks: 0,
			wanted: Wanted::default(),
			has_learned: false,
			classes: (0..=CLASS_BOUNDS.len())
				.map(|_| Class::new(rungs.len()))
				.collect(),
			all: Class::new(rungs.len()),
			regulator: PriceRegulator::new(threads, min_speed),
		}
	}

	/// Takes the `bytes` of files found to be copies of others out of what is to
	/// be packed.
	pub fn leave_out(&mut self, bytes: u64) {
		self.remaining -= bytes as f64;
	}

	/// The setting of a rung.
	pub fn setting(&self, rung: usize) -> CodecSetting {
		self.rungs[rung].setting
	}

	/// Picks the rung of the next block, of `raw_len` bytes, which the probe found
	/// to compress to `compressibility`, and moves its class on.
	pub fn advise(&mut self, raw_len: u64, compressibility: f64) -> Advice {
		self.remaining -= raw_len as f64;
		let settled = |rung| Advice {
			rung,
			trial: None,
			compressibility,
			moved: false,
		};
		if compressibility > INCOMPRESSIBLE {
			// The memory may leave the tuner the fastest rung alone.
			settled(INCOMPRESSIBLE_RUNG.min(self.rungs.len() - 1))
		} else if self.is_small {
			settled(self.rungs.len() - 1)
		} else {
			self.next_rung(raw_len as f64, compressibility)
		}
	}

	/// Learns from what the rung advised, and the trial if any, made of a block, and
	/// from the time packing it took.
	pub fn record(
		&mut self,
		advice: Advice,
		own: Measurement,
		trial: Option<Measurement>,
		report: &BlockReport,
	) {
		self.regulator.observe(report);
		if report.bytes < SHORTEST_LEARNED || advice.is_incompressible() {
			return;
		}
		let raw_len = report.bytes as f64;
		let compressibility = advice.compressibility;
		let ratios = |rung: usize, measurement: Measurement| {
			let ladder = &self.rungs[rung];
			let size = measurement.packed_bytes as f64 / raw_len / ladder.size(compressibility);
			let time = measurement.codec_time.as_secs_f64()
				/ raw_len
				/ ladder.encode_seconds(compressibility);
			(size, time)
		};
		let mut seen = vec![(advice.rung, ratios(advice.rung, own))];
		if let (Some(other), Some(measurement)) = (advice.trial, trial) {
			seen.push((other, ratios(other, measurement)));
		}
		let index = class_of(compressibility);
		for class in [&mut self.classes[index], &mut self.all] {
			class.learn(&seen);
		}
		if !self.has_learned {
			self.has_learned = true;
			self.wanted = Wanted {
				above: TRIALS,
				below: TRIALS,
			};
		}
	}

	/// Learns what the disks gave on the first reads.
	pub fn learn_disk(&mut self, disk: DiskSpeed) {
		self.regulator.learn_disk(disk);
	}

	/// What the price of the codec's time comes from now; none until the disks are
	/// measured.
	pub fn tuning(&self) -> Option<Tuning> {
		self.regulator.tuning()
	}

	fn next_rung(&mut self, raw_len: f64, compressibility: f64) -> Advice {
		let index = class_of(compressibility);
		let estimates: Vec<Estimate> = (0..self.rungs.len())
			.map(|rung| self.estimate(rung, compressibility, raw_len))
			.collect();
		self.blocks += 1;
		let ends = [FAST, STRONG].map(|end| self.settle(index, end, &estimates));
		// A choice the preference gives no share moves nothing worth trying.
		let shares = [1.0 - self.gain_share, self.gain_share];
		let moves = || {
			let counted = ends.iter().zip(shares).filter(|&(_, share)| share > 0.0);
			counted.map(|(end, _)| end)
		};
		if moves().any(|end| end.to > end.from) {
			self.wanted.above = TRIALS;
		}
		if moves().any(|end| end.to < end.from) {
			self.wanted.below = TRIALS;
		}
		let moved = moves().any(|end| end.to != end.from);
		let rung = self.rung_between(index, ends.map(|end| end.to), &estimates);
		let trial = self.trial_rung(rung);
		// A trial the rest of packing cannot afford counts as made: the rest only
		// shrinks, so waiting for it would hold up the trials the other way for good.
		match trial {
			Some(trial) if trial > rung => self.wanted.above = self.wanted.above.saturating_sub(1),
			Some(_) => self.wanted.below = self.wanted.below.saturating_sub(1),
			None => {}
		}
		let trial =
			trial.filter(|&trial| self.is_affordable(index, rung, trial, raw_len, compressibility));
		Advice {
			rung,
			trial,
			compressibility,
			moved,
		}
	}

	/// Moves the fast choice or the strong one of a class, by `end`, to the rung
	/// the estimates promise to be worth more by a margin.
	fn settle(&mut self, class: usize, end: usize, estimates: &[Estimate]) -> Settled {
		let rate = END_RATES[end];
		let best = choose(estimates.iter().copied(), rate);
		let settled = &mut self.classes[class].ends[end];
		let from = *settled.get_or_insert(best);
		let gain = estimates[best].worth(rate) - estimates[from].worth(rate);
		let margin = if best > from {
			RAISING_MARGIN
		} else {
			LOWERING_MARGIN
		};
		if gain > margin * (1.0 - estimates[from].worth(rate)) {
			*settled = Some(best);
		}
		Settled {
			from,
			to: settled.unwrap_or(best),
		}
	}

	/// The rung of the next block of a class, given the rungs of its fast choice
	/// and its strong one: the blocks are shared between the two rungs that give
	/// the size the preference goes for in the least time, as that size lies
	/// between theirs.
	fn rung_between(&mut self, class: usize, ends: [usize; 2], estimates: &[Estimate]) -> usize {
		let [fast, strong] = ends;
		if self.gain_share >= 1.0 {
			return strong;
		}
		if self.gain_share <= 0.0 || strong <= fast {
			return fast;
		}
		let size = |rung: usize| estimates[rung].size;
		let target = size(fast) - self.gain_share * (size(fast) - size(strong));
		let efficient = efficient_rungs(fast, strong, estimates);
		let Some(pair) = efficient.windows(2).find(|pair| size(pair[1]) <= target) else {
			return fast;
		};
		let owed = &mut self.classes[class].owed;
		*owed += (size(pair[0]) - target) / (size(pair[0]) - size(pair[1]));
		if *owed >= 0.5 {
			*owed -= 1.0;
			pair[1]
		} else {
			pair[0]
		}
	}

	/// The neighbouring rung to try a block of `rung` with, if any: above or below
	/// while trials are wanted there, and now and then by turns once every thread
	/// had a block: the trials of the start are enough until then, and the blocks
	/// of large data take long to try.
	fn trial_rung(&mut self, rung: usize) -> Option<usize> {
		let above = Some(rung + 1).filter(|&other| other < self.rungs.len());
		let below = rung.checked_sub(1);
		if above.is_none() {
			self.wanted.above = 0;
		}
		if below.is_none() {
			self.wanted.below = 0;
		}
		if self.wanted.above > 0 {
			above
		} else if self.wanted.below > 0 {
			below
		} else if self.blocks.is_power_of_two() && f64::from(self.blocks) >= self.threads {
			if self.blocks.trailing_zeros().is_multiple_of(2) {
				above.or(below)
			} else {
				below.or(above)
			}
		} else {
			None
		}
	}

	/// Whether compressing a block of `raw_len` bytes of a class with `trial` as
	/// well as with `rung` takes a small share of what packing the rest is expected
	/// to take: the rest may be data that packs much faster than the block.
	fn is_affordable(
		&self,
		class: usize,
		rung: usize,
		trial: usize,
		raw_len: f64,
		compressibility: f64,
	) -> bool {
		let trial_seconds = raw_len * self.encode_seconds(class, trial, compressibility);
		let at_rung =
			self.remaining * self.encode_seconds(class, rung, compressibility) / self.threads;
		let rest_seconds = self
			.regulator
			.seconds_left(self.remaining)
			.map_or(at_rung, |at_speed| at_speed.min(at_rung));
		trial_seconds <= TRIAL_SHARE * rest_seconds
	}

	/// What a rung is expected to give on a block of `raw_len` bytes, from what its
	/// class showed so far, and all the classes. The price prices packing only:
	/// extracting is another matter.
	fn estimate(&self, rung: usize, compressibility: f64, raw_len: f64) -> Estimate {
		let class = class_of(compressibility);
		let ladder = &self.rungs[rung];
		let size = self.classes[class].sizes.ratio(rung, &self.all.sizes);
		let compression = Compression {
			seconds: self.encode_seconds(class, rung, compressibility),
			size: (ladder.size(compressibility) * size).min(1.0),
		};
		let encode = self
			.regulator
			.priced(compression, raw_len, self.unread(raw_len));
		Estimate {
			size: compression.size,
			seconds: (encode + 1.0 / ladder.decode_speed) / self.threads,
		}
	}

	/// The bytes left to read once a block of `raw_len` bytes is read: the other
	/// threads are halfway through reading blocks of about its size, on the whole.
	fn unread(&self, raw_len: f64) -> f64 {
		(self.remaining - (self.threads - 1.0) * raw_len / 2.0).max(0.0)
	}

	/// The seconds one thread is expected to take to compress a byte of a block of
	/// a class with a rung.
	fn encode_seconds(&self, class: usize, rung: usize, compressibility: f64) -> f64 {
		let time = self.classes[class].times.ratio(rung, &self.all.times);
		time * self.rungs[rung].encode_seconds(compressibility)
	}
}

#[cfg(test)]
impl Tuner {
	/// What the tuner learned of the class of `compressibility`.
	pub fn learned(&self, compressibility: f64) -> Learned {
		let class = &self.classes[class_of(compressibility)];
		let ratios = (0..self.rungs.len())
			.map(|rung| {
				(
					class.sizes.ratio(rung, &self.all.sizes),
					class.times.ratio(rung, &self.all.times),
				)
			})
			.collect();
		Learned {
			ends: class.ends,
			budget: self.regulator.budget(),
			ratios,
		}
	}
}

/// What the tuner learned of a class of blocks.
#[cfg(test)]
pub(crate) struct Learned {
	/// The rungs of the fast choice and of the strong one.
	pub ends: [Option<usize>; 2],
	/// The codec's seconds a byte that cost nothing.
	pub budget: f64,
	/// The size and time ratios expected of every rung.
	pub ratios: Vec<(f64, f64)>,
}

impl Class {
	fn new(rung_count: usize) -> Self {
		Class {
			sizes: Learning::new(rung_count, SIZE_SHRINKAGE),
			times: Learning::new(rung_count, TIME_SHRINKAGE),
			ends: [None; 2],
			owed: 0.0,
		}
	}

	/// Learns the size and time ratios that rungs showed on one block.
	fn learn(&mut self, seen: &[(usize, (f64, f64))]) {
		for &(rung, (size, time)) in seen {
			self.sizes.learn(rung, size);
			self.times.learn(rung, time);
		}
		if let [
			(first, (first_size, first_time)),
			(second, (second_size, second_time)),
		] = *seen
		{
			self.sizes
				.learn_step(first, second, second_size / first_size);
			self.times
				.learn_step(first, second, second_time / first_time);
		}
	}
}

impl Learning {
	fn new(rung_count: usize, shrinkage: f64) -> Self {
		Learning {
			levels: vec![Mean::default(); rung_count],
			steps: vec![Mean::default(); rung_count.saturating_sub(1)],
			shrinkage,
		}
	}

	fn learn(&mut self, rung: usize, ratio: f64) {
		self.levels[rung].add(surprise(ratio));
	}

	/// Learns how `second` compared to `first`, its neighbour, on the same block.
	fn learn_step(&mut self, first: usize, second: usize, ratio: f64) {
		if second > first {
			self.steps[first].add(surprise(ratio));
		} else {
			self.steps[second].add(-surprise(ratio));
		}
	}

	/// The ratio expected of a rung: what was learned here, steps drawn toward what
	/// `wider` learned; with nothing learned here, what `wider` learned.
	fn ratio(&self, rung: usize, wider: &Learning) -> f64 {
		if self.levels.iter().any(|level| level.count > 0) {
			self.expected(rung, Some(wider))
		} else {
			wider.expected(rung, None)
		}
	}

	/// What the rungs that blocks showed something of showed, each carried over to
	/// the rung by what pairs of neighbouring rungs showed, drawn toward what `wider`
	/// learned of them or else toward the ladder, and weighed by its blocks; with
	/// nothing learned, 1. Rungs compare by the pairs alone, which the probe cannot
	/// blur, and what is expected moves smoothly as the blocks shift from rung to
	/// rung: taken from one rung, it would jump when another overtook it.
	fn expected(&self, rung: usize, wider: Option<&Learning>) -> f64 {
		let step = |edge: usize| {
			let prior = wider.map_or(0.0, |wider| wider.step(edge));
			self.steps[edge].drawn_toward(prior, self.shrinkage)
		};
		let carried = |anchor: usize, level: f64| {
			if rung > anchor {
				level + (anchor..rung).map(step).sum::<f64>()
			} else {
				level - (rung..anchor).map(step).sum::<f64>()
			}
		};
		let (sum, count) = (0..self.levels.len())
			.filter_map(|anchor| {
				let level = self.levels[anchor];
				let mean = level.mean()?;
				let weight = f64::from(level.count);
				Some((weight * carried(anchor, mean), weight))
			})
			.fold((0.0, 0.0), |(sum, count), (ln, weight)| {
				(sum + ln, count + weight)
			});
		match count {
			0.0 => 1.0,
			_ => (sum / count).exp(),
		}
	}

	/// The logarithm of the ratio expected between a rung and the one above it,
	/// drawn toward the ladder's.
	fn step(&self, edge: usize) -> f64 {
		self.steps[edge].drawn_toward(0.0, self.shrinkage)
	}
}

impl Mean {
	fn add(&mut self, value: f64) {
		self.sum += value;
		self.count += 1;
	}

	fn mean(&self) -> Option<f64> {
		(self.count > 0).then(|| self.sum / f64::from(self.count))
	}

	/// The mean, drawn toward `prior` as if `weight` values of it had been added.
	fn drawn_toward(&self, prior: f64, weight: f64) -> f64 {
		(self.sum + weight * prior) / (f64::from(self.count) + weight)
	}
}

/// The logarithm of a ratio of what happened to what was expected, within
/// [`LARGEST_SURPRISE`].
fn surprise(ratio: f64) -> f64 {
	ratio.clamp(1.0 / LARGEST_SURPRISE, LARGEST_SURPRISE).ln()
}

/// The class of a block the probe found to compress to `compressibility`.
/// The rungs from `fast` to `strong` that no mix of two others beats: each
/// smaller than the one before, and saving less a second than it did.
fn efficient_rungs(fast: usize, strong: usize, estimates: &[Estimate]) -> Vec<usize> {
	let saved_a_second = |from: usize, to: usize| {
		let seconds = estimates[to].seconds - estimates[from].seconds;
		if seconds > 0.0 {
			(estimates[from].size - estimates[to].size) / seconds
		} else {
			f64::INFINITY
		}
	};
	let mut efficient = vec![fast];
	for rung in fast + 1..=strong {
		if estimates[rung].size >= estimates[*efficient.last().expect("the fast rung")].size {
			continue;
		}
		while let [.., before, last] = efficient[..]
			&& saved_a_second(before, last) <= saved_a_second(last, rung)
		{
			efficient.pop();
		}
		efficient.push(rung);
	}
	efficient
}

fn class_of(compressibility: f64) -> usize {
	CLASS_BOUNDS.partition_point(|&bound| bound < compressibility)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ladder::LADDER;

	const BLOCK: usize = 16 << 20;
	/// Enough data for trials to cost nothing worth counting.
	const ENDLESS: u64 = 1 << 40;

	/// Where the tuner packs blocks: each rung gives the size the ladder expects
	/// times `size_truth` of it, `slowness` times slower than the ladder says, to an
	/// archive taking `archive_speed` bytes a second.
	struct World<F: Fn(usize) -> f64> {
		compressibility: f64,
		size_truth: F,
		slowness: f64,
		archive_speed: f64,
	}

	/// A world where the ladder is right about everything.
	fn as_measured(compressibility: f64) -> World<fn(usize) -> f64> {
		World {
			compressibility,
			size_truth: |_| 1.0,
			slowness: 1.0,
			archive_speed: f64::INFINITY,
		}
	}

	fn tuner(preference: Preference, total: u64) -> Tuner {
		Tuner::new(preference, &LADDER, 8, total, None)
	}

	#[test]
	fn an_incompressible_block_takes_the_fastest_rung_when_the_memory_leaves_no_other() {
		let fastest = &LADDER[..1];
		let mut tuner = Tuner::new(Preference::Normal, fastest, 8, 1 << 40, None);

		let advice = tuner.advise(BLOCK as u64, 1.0);

		assert_eq!(advice.rung, 0);
	}

	/// Packs blocks in the world; tells what was advised for each.
	fn pack<F: Fn(usize) -> f64>(
		tuner: &mut Tuner,
		blocks: usize,
		world: &World<F>,
	) -> Vec<Advice> {
		(0..blocks)
			.map(|_| {
				let advice = tuner.advise(BLOCK as u64, world.compressibility);
				let measure = |index: usize| {
					let rung = &tuner.rungs[index];
					let size = rung.size(world.compressibility) * (world.size_truth)(index);
					let seconds =
						world.slowness * BLOCK as f64 * rung.encode_seconds(world.compressibility);
					Measurement {
						packed_bytes: (size * BLOCK as f64) as u64,
						codec_time: Duration::from_secs_f64(seconds),
					}
				};
				let own = measure(advice.rung);
				let trial = advice.trial.map(measure);
				let report = BlockReport {
					bytes: BLOCK as u64,
					packed_bytes: own.packed_bytes,
					codec_time: own.codec_time,
					own_write_time: Duration::from_secs_f64(
						own.packed_bytes as f64 / world.archive_speed,
					),
					..BlockReport::default()
				};
				tuner.record(advice, own, trial, &report);
				advice
			})
			.collect()
	}

	fn rungs(advices: &[Advice]) -> Vec<usize> {
		advices.iter().map(|advice| advice.rung).collect()
	}

	fn first_rung(preference: Preference, compressibility: f64) -> usize {
		tuner(preference, ENDLESS)
			.advise(BLOCK as u64, compressibility)
			.rung
	}

	#[test]
	fn where_the_ladder_is_right_a_class_keeps_its_rung() {
		let mut tuner = tuner(Preference::Strong, ENDLESS);

		let rungs = rungs(&pack(&mut tuner, 64, &as_measured(0.2)));

		assert!(rungs.iter().all(|&rung| rung == rungs[0]), "{rungs:?}");
	}

	#[test]
	fn a_class_where_stronger_rungs_pay_off_more_moves_up_the_ladder() {
		let mut tuner = tuner(Preference::Normal, ENDLESS);
		let first = first_rung(Preference::Normal, 0.45);
		let world = World {
			compressibility: 0.45,
			// The stronger rungs make a quarter of the size the ladder expects.
			size_truth: |rung| if rung > first { 0.25 } else { 1.0 },
			slowness: 1.0,
			archive_speed: f64::INFINITY,
		};

		let rungs = rungs(&pack(&mut tuner, 64, &world));

		assert!(*rungs.last().unwrap() > first, "{first} then {rungs:?}");
	}

	#[test]
	fn a_slower_computer_takes_faster_rungs() {
		let mut tuner = tuner(Preference::Strong, ENDLESS);
		let first = first_rung(Preference::Strong, 0.2);
		let world = World {
			slowness: 20.0,
			..as_measured(0.2)
		};

		let rungs = rungs(&pack(&mut tuner, 64, &world));

		assert!(*rungs.last().unwrap() < first, "{first} then {rungs:?}");
	}

	#[test]
	fn a_slow_archive_takes_stronger_rungs() {
		let mut tuner = tuner(Preference::Fast, ENDLESS);
		let first = first_rung(Preference::Fast, 0.3);
		let world = World {
			archive_speed: 20e6,
			..as_measured(0.3)
		};

		let rungs = rungs(&pack(&mut tuner, 64, &world));

		assert!(*rungs.last().unwrap() > first, "{first} then {rungs:?}");
	}

	#[test]
	fn what_a_class_learned_leaves_other_classes_alone() {
		let mut tuner = tuner(Preference::Strong, ENDLESS);
		let other = *rungs(&pack(&mut tuner, 16, &as_measured(0.6)))
			.last()
			.unwrap();
		let world = World {
			compressibility: 0.2,
			size_truth: |_| 0.5,
			slowness: 1.0,
			archive_speed: f64::INFINITY,
		};
		pack(&mut tuner, 64, &world);

		assert_eq!(tuner.advise(BLOCK as u64, 0.6).rung, other);
	}

	fn packed_share(preference: Preference) -> f64 {
		let mut tuner = tuner(preference, ENDLESS);
		let advices = pack(&mut tuner, 96, &as_measured(0.2));
		advices
			.iter()
			.map(|advice| LADDER[advice.rung].size(0.2))
			.sum::<f64>()
			/ advices.len() as f64
	}

	#[test]
	fn the_preferences_in_between_save_even_shares_of_what_strong_saves_over_fast() {
		let [fast, normal, good, strong] = Preference::ALL.map(packed_share);

		let share = |packed: f64| (fast - packed) / (fast - strong);

		assert!(fast > strong, "{fast} {strong}");
		assert!(
			(share(normal) - 1.0 / 3.0).abs() < 0.05,
			"{}",
			share(normal)
		);
		assert!((share(good) - 2.0 / 3.0).abs() < 0.05, "{}", share(good));
	}

	#[test]
	fn long_data_tries_neighbouring_rungs() {
		let mut tuner = tuner(Preference::Normal, ENDLESS);

		let advices = pack(&mut tuner, 16, &as_measured(0.2));

		assert!(advices.iter().any(|advice| advice.trial.is_some()));
	}

	#[test]
	fn a_trial_that_would_hold_up_the_end_of_packing_is_not_made() {
		let mut tuner = tuner(Preference::Normal, 8 * BLOCK as u64);

		let advices = pack(&mut tuner, 8, &as_measured(0.2));

		assert!(advices.iter().all(|advice| advice.trial.is_none()));
	}

	#[test]
	fn a_trial_longer_than_packing_has_left_at_the_speed_it_kept_is_not_made() {
		let mut tuner = tuner(Preference::Normal, ENDLESS);
		let first = tuner.advise(BLOCK as u64, 0.2);
		let measurement = Measurement {
			packed_bytes: BLOCK as u64 / 5,
			codec_time: Duration::from_millis(10),
		};
		// The block was read in no time: at that speed the rest is packed at once.
		let read_at_once = BlockReport {
			bytes: BLOCK as u64,
			read_end: Duration::from_nanos(1),
			..BlockReport::default()
		};
		tuner.record(first, measurement, None, &read_at_once);

		let advice = tuner.advise(BLOCK as u64, 0.2);

		assert_eq!(advice.trial, None);
	}

	#[test]
	fn a_trial_above_too_slow_to_make_leaves_the_trials_below() {
		// Long enough data to try the faster rung below, too short for the slower
		// one above.
		let mut tuner = tuner(Preference::Strong, 48 * BLOCK as u64);

		let advices = pack(&mut tuner, 16, &as_measured(0.2));

		let trials: Vec<_> = advices
			.iter()
			.filter_map(|advice| advice.trial.map(|trial| (advice.rung, trial)))
			.collect();
		assert!(!trials.is_empty());
		assert!(
			trials.iter().all(|(rung, trial)| trial < rung),
			"{trials:?}"
		);
	}

	#[test]
	fn a_block_that_hardly_compresses_takes_zstandard_level_5() {
		for preference in Preference::ALL {
			let rung = first_rung(preference, 0.99);

			assert_eq!(
				LADDER[rung].setting,
				CodecSetting::Zstd { level: 5 },
				"{preference}"
			);
		}
	}

	#[test]
	fn blocks_that_hardly_compress_teach_nothing_of_data_that_compresses() {
		let mut tuner = tuner(Preference::Normal, ENDLESS);
		let world = World {
			slowness: 0.25,
			..as_measured(0.99)
		};
		pack(&mut tuner, 64, &world);

		let other = tuner.advise(BLOCK as u64, 0.45).rung;

		assert_eq!(other, first_rung(Preference::Normal, 0.45));
	}

	#[test]
	fn small_data_takes_the_strongest_rung() {
		let mut tuner = tuner(Preference::Fast, 1 << 20);

		let advice = tuner.advise(BLOCK as u64, 0.3);

		assert_eq!(advice.rung, LADDER.len() - 1);
	}

	#[test]
	fn a_stronger_preference_never_takes_a_faster_rung() {
		for compressibility in [0.05, 0.2, 0.5, 0.8] {
			let rungs: Vec<usize> = Preference::ALL
				.iter()
				.map(|&preference| first_rung(preference, compressibility))
				.collect();
			assert!(rungs.is_sorted(), "{compressibility}: {rungs:?}");
		}
	}

	/// Learning on three rungs, with as many pairs as make a step all but certain.
	fn learning() -> Learning {
		Learning::new(3, SIZE_SHRINKAGE)
	}

	fn learn_steps(learning: &mut Learning, first: usize, second: usize, ratio: f64) {
		for _ in 0..10_000 {
			learning.learn_step(first, second, ratio);
		}
	}

	#[test]
	fn a_pair_of_neighbours_carries_what_one_showed_over_to_the_other() {
		let mut learning = learning();
		learning.learn(0, 0.8);

		learn_steps(&mut learning, 0, 1, 0.5);

		assert!((learning.ratio(1, &self::learning()) - 0.4).abs() < 1e-3);
	}

	#[test]
	fn rungs_beyond_the_pairs_measured_keep_the_steps_of_the_ladder() {
		let mut learning = learning();
		learning.learn(0, 0.8);

		learn_steps(&mut learning, 1, 0, 2.0);

		assert!((learning.ratio(2, &self::learning()) - 0.4).abs() < 1e-3);
	}

	#[test]
	fn what_is_expected_moves_smoothly_as_the_blocks_shift_to_another_rung() {
		let mut learning = learning();
		for (rung, blocks) in [(0, 4), (1, 3)] {
			for _ in 0..blocks {
				learning.learn(rung, 0.5_f64.powi(rung as i32));
			}
		}
		let before = learning.ratio(0, &self::learning());

		for _ in 0..2 {
			learning.learn(1, 0.5);
		}

		assert!(learning.ratio(0, &self::learning()) / before > 0.9);
	}

	#[test]
	fn a_class_without_pairs_takes_the_steps_all_the_classes_showed() {
		let mut all = learning();
		learn_steps(&mut all, 0, 1, 0.5);
		let mut class = learning();
		class.learn(0, 0.8);

		assert!((class.ratio(1, &all) - 0.4).abs() < 1e-3);
	}

	#[test]
	fn a_class_that_showed_nothing_takes_what_the_others_showed() {
		let mut all = learning();
		all.learn(1, 2.0);

		assert!((learning().ratio(1, &all) - 2.0).abs() < 1e-9);
	}

	#[test]
	fn one_block_moves_what_is_expected_at_most_by_the_largest_surprise() {
		let mut learning = learning();

		learning.learn(0, 1000.0);

		assert!((learning.ratio(0, &self::learning()) - LARGEST_SURPRISE).abs() < 1e-9);
	}
}

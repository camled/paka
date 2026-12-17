//! Learns, block by block, what the rungs give on each class of data the probe
//! tells apart, and picks the rung of each block from what it learned.

use std::mem;
use std::time::Duration;

use crate::choice::{Estimate, Preference, choose};
use crate::codec::CodecSetting;
use crate::disk_gauge::DiskSpeed;
use crate::ladder::Rung;
use crate::progress::BlockReport;
use crate::regulator::{Compression, PriceRegulator, Tuning};
use crate::resources::SMALLEST_AUTO_BLOCK;

/// A block whose slices the probe cannot shrink below this share of their size
/// is packed with the fastest rung, which finds the repeats far apart in it, such
/// as the same files packed twice, as every rung does, and teaches nothing: the
/// codecs pass over such data far faster than over data that compresses.
const INCOMPRESSIBLE: f64 = 0.95;
/// Packing that takes this many seconds feels to a person no longer than packing
/// that takes none: the codec takes them for a smaller archive at no cost.
const UNNOTICED_SECONDS: f64 = 5.0;
/// The strongest rung that a block packing unnoticed is compressed with first: it
/// is as fast as reading the data off most disks, and on some data, such as source
/// code, the next rung makes larger blocks than it, against what the ladder expects.
const SOUNDING_RUNG: usize = 1;
/// A block that the first rung leaves more than this share of is tried with no
/// other: LZMA2 takes many times as long there as Zstandard, for 3% at most, where
/// on blocks that compress further it saves a tenth or more.
const HARDLY_COMPRESSED: f64 = 0.6;
/// Data that gives each thread at most this many of the smallest blocks is short:
/// next to nothing is learned before its blocks have their rungs.
const SHORT_DATA_BLOCKS: f64 = 1.5;
/// The bytes a second of a thread has to save for the fast choice.
pub(crate) const FAST_RATE: f64 = 12.5e6;
/// The places of the fast choice and of the strong one where the two are kept.
const FAST: usize = 0;
const STRONG: usize = 1;
/// The bounds of the classes of blocks by what the probe found: the blocks of a
/// class compress alike, whichever file they come from.
const CLASS_BOUNDS: [f64; 9] = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.7, INCOMPRESSIBLE];
pub(crate) const CLASS_COUNT: usize = CLASS_BOUNDS.len() + 1;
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
/// Every this many blocks of a class, one is tried with a neighbouring rung, by
/// turns above and below: the steps between the rungs shift as the data does,
/// and a class learns them only from its own trials.
const TRIAL_CADENCE: u32 = 8;
/// What was learned of a class weighs this much less with each block advised:
/// the blocks the probe puts in one class differ the more, the further apart
/// they lie in the data, so what the last blocks showed tells most of the next.
const FADING: f64 = 0.9;
/// How far the neighbouring rungs compare off the ladder as a rule, in size and
/// in time, as the logarithm of a ratio: the less the pairs of blocks scatter
/// beside it, the more they weigh against the ladder.
const SIZE_DEVIATION: f64 = 0.06;
const TIME_DEVIATION: f64 = 0.2;
/// What pairs that scatter little, and a lot, weigh against the ladder at most:
/// that many pairs weigh as much as it.
const PAIR_WEIGHTS: (f64, f64) = (0.25, 16.0);
/// Blocks shorter than this tell too little of the rungs to learn from: the
/// time of starting the codec weighs in them.
const SHORTEST_LEARNED: u64 = 1 << 20;
/// Of the two rungs a preference in between shares the blocks of a class between,
/// a block of data that is one round of blocks takes the slower one though the
/// rest of packing ends before it: within this share of the time the rung takes,
/// from the first block. Longer data has rounds for the slower rung to end in,
/// and there one block outlasting the rest leaves every other thread idle.
const FIRST_ROUND_SLACK: f64 = 0.25;
/// What the pairs of a class weigh in what another class expects of a step, for
/// every class between the two in compressibility: the ladder is off by ranges
/// of compressibility, not all along.
const NEIGHBOUR_WEIGHT: f64 = 0.5;
/// The ladder weighs as this many blocks in what all the blocks are taken to
/// show of this computer and this data: the first blocks to end are the fast
/// ones, and one of them tells little.
const LADDER_BLOCKS: f64 = 4.0;
/// What a block shows is taken as at most this many times what was expected,
/// and at least its inverse.
const LARGEST_SURPRISE: f64 = 4.0;
/// The share of a block to compress before its time tells of the whole block.
const EARLIEST_HEADWAY: f64 = 1.0 / 16.0;
/// The share of a block to compress before it may be found late: the blocks
/// started along with it have told when they end by then.
const JUDGED_HEADWAY: f64 = 1.0 / 8.0;
/// How many times longer a block has to hold packing up alone than the time its
/// rung costs over a faster one, shared by the threads, for the faster one to
/// take it over: what it compressed so far is lost, and its end is known roughly.
const WORTH_REDOING: f64 = 2.0;

/// Picks the rung of each block and learns from what came of it.
#[derive(Debug)]
pub(crate) struct Tuner {
	/// The rungs to pick from, from the fastest.
	rungs: &'static [Rung],
	/// The bytes a second of packing has to save for the fast choice, and for the
	/// strong one.
	end_rates: [f64; 2],
	/// The share of what the strong choice saves over the fast one to go for.
	gain_share: f64,
	threads: f64,
	/// The bytes each thread packs, of the data given at the start.
	thread_share: f64,
	/// The seconds of each thread that no one notices: [`UNNOTICED_SECONDS`] of the
	/// threads the preference counts, shared by those packing.
	unnoticed_seconds: f64,
	/// The seconds each thread may take where the data is short, unless a speed is
	/// to be kept.
	short_data_seconds: Option<f64>,
	/// The bytes of the blocks not advised yet, with the copies of other files
	/// not found yet.
	remaining: f64,
	/// What comparing found of the files that share a length with another.
	copies: Copies,
	/// The bytes of the blocks advised a rung by what was learned.
	advised: f64,
	/// When the first block was read, in seconds from the start of packing.
	started: Option<f64>,
	/// When the blocks advised and not recorded yet are expected to be done.
	in_flight: Vec<f64>,
	/// The trials wanted with the rung above a block's, and with the rung below.
	wanted: Wanted,
	has_learned: bool,
	classes: Vec<Class>,
	/// Prices the codec's time by how much of it shows in the packing time.
	regulator: PriceRegulator,
	/// How long compressing takes on this computer now over what the ladder
	/// expects, as a logarithm: measured before packing, and nothing until then.
	pace: f64,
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
	/// Whether the rung is only to tell what the block compresses to, for
	/// [`Tuner::unnoticed_trial`] to pick one from that.
	is_sounding: bool,
	/// The rung of the fast choice, for a block shared out to a slower rung: one
	/// that turns out late may be compressed again with a rung down to it.
	fast: Option<usize>,
	/// When the block is expected to be compressed, in seconds from the start of
	/// packing.
	done: f64,
}

/// How far compressing a block got.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Headway {
	/// The share of the block compressed so far.
	pub share: f64,
	/// The seconds compressing it took so far.
	pub seconds: f64,
	/// The seconds since packing started.
	pub now: f64,
}

/// A block the tuner picks the rung of.
#[derive(Clone, Copy, Debug)]
struct Block {
	raw_len: f64,
	compressibility: f64,
	class: usize,
	/// The seconds from the start of packing to the end of its read.
	read_end: f64,
}

impl Advice {
	/// A rung picked for a block with nothing to learn from it.
	pub fn settled(rung: usize, compressibility: f64) -> Self {
		Advice {
			rung,
			trial: None,
			compressibility,
			moved: false,
			is_sounding: false,
			fast: None,
			done: 0.0,
		}
	}

	/// Whether the block hardly compresses: it is packed with the fastest rung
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

/// The bytes that are copies of other files if the files of every length hold
/// the same, and are left out of packing then.
#[derive(Clone, Copy, Debug, Default)]
struct Copies {
	/// Of the files not compared yet.
	doubtful: f64,
	/// Of the files compared, and those of them that are copies.
	compared: f64,
	found: f64,
}

impl Copies {
	/// The copies expected among the files not compared yet: as large a share of
	/// them as of the files compared, and all of them before any is, so that the
	/// rest of packing is rather taken for short than for long.
	fn expected(&self) -> f64 {
		if self.compared > 0.0 {
			self.doubtful * self.found / self.compared
		} else {
			self.doubtful
		}
	}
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
	/// The bytes of the blocks advised each rung, by the rung the fast choice had
	/// for them: what the preference saves is counted from what the fast one
	/// would have made of each block.
	packed: Vec<Vec<f64>>,
	/// The seconds of a thread a byte of the blocks of the class left takes, as
	/// they were shared between the rungs when the last one was advised.
	planned: f64,
	/// The blocks of the class advised.
	blocks: u32,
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
	/// What the other classes showed of every step.
	priors: Vec<f64>,
	/// How far the steps are off what is expected as a rule.
	deviation: f64,
	/// The steps the ladder tells nothing of: across one, a rung tells of the next
	/// only as far as pairs measured it.
	blind: Vec<bool>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Mean {
	sum: f64,
	squares: f64,
	count: f64,
}

impl Tuner {
	/// A tuner for `total` bytes packed on `threads`, at least `min_speed` bytes a
	/// second if given.
	pub fn new(preference: Preference, threads: usize, total: u64, min_speed: Option<u64>) -> Self {
		let thread_share = total as f64 / threads as f64;
		let is_short = thread_share <= SHORT_DATA_BLOCKS * SMALLEST_AUTO_BLOCK as f64;
		let rungs = preference.rungs();
		Tuner {
			rungs,
			end_rates: [FAST_RATE, preference.strong_rate()],
			gain_share: preference.gain_share(),
			threads: threads as f64,
			thread_share,
			unnoticed_seconds: UNNOTICED_SECONDS * preference.unnoticed_threads(threads) as f64
				/ threads as f64,
			short_data_seconds: (is_short && min_speed.is_none())
				.then(|| preference.short_data_seconds()),
			remaining: total as f64,
			copies: Copies::default(),
			advised: 0.0,
			started: None,
			in_flight: Vec::new(),
			wanted: Wanted::default(),
			has_learned: false,
			classes: (0..CLASS_COUNT).map(|_| Class::new(rungs)).collect(),
			regulator: PriceRegulator::new(threads, min_speed),
			pace: 0.0,
		}
	}

	/// Expects up to `bytes` of the files to be found copies of others, and left
	/// out of what is to be packed.
	pub fn expect_copies(&mut self, bytes: u64) {
		self.copies.doubtful = bytes as f64;
	}

	/// Takes the `copies` found among `compared` bytes of the copies expected out
	/// of what is to be packed.
	pub fn settle_copies(&mut self, compared: u64, copies: u64) {
		self.remaining -= copies as f64;
		self.copies.doubtful -= compared as f64;
		self.copies.compared += compared as f64;
		self.copies.found += copies as f64;
	}

	/// The bytes of the blocks not advised yet.
	fn left(&self) -> f64 {
		(self.remaining - self.copies.expected()).max(0.0)
	}

	/// The setting of a rung.
	pub fn setting(&self, rung: usize) -> CodecSetting {
		self.rungs[rung].setting
	}

	/// Picks the rung of the next block, of `raw_len` bytes, read `read_end` after
	/// packing started, which the probe found to compress to `compressibility`, and
	/// moves its class on.
	pub fn advise(&mut self, raw_len: u64, compressibility: f64, read_end: Duration) -> Advice {
		let block = Block {
			raw_len: raw_len as f64,
			compressibility,
			class: class_of(compressibility),
			read_end: read_end.as_secs_f64(),
		};
		self.remaining -= block.raw_len;
		self.started.get_or_insert(block.read_end);
		let mut advice = if compressibility > INCOMPRESSIBLE {
			self.classes[block.class].planned =
				self.encode_seconds(block.class, 0, compressibility);
			self.count(block, 0, 0);
			Advice::settled(0, compressibility)
		} else if let Some(rung) = self.sounding_rung(block) {
			// A fast rung tells in no time what the block compresses to, which the
			// probe can miss far: the trial picks the rung from that.
			self.count(block, 0, rung);
			Advice {
				is_sounding: true,
				..Advice::settled(rung, compressibility)
			}
		} else {
			self.next_rung(block)
		};
		let codec_seconds: f64 = std::iter::once(advice.rung)
			.chain(advice.trial)
			.map(|rung| self.codec_seconds(block, rung))
			.sum();
		advice.done = block.read_end + codec_seconds;
		self.in_flight.push(advice.done);
		advice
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
		if let Some(place) = self.in_flight.iter().position(|&done| done == advice.done) {
			self.in_flight.swap_remove(place);
		}
		if report.coded_bytes < SHORTEST_LEARNED || advice.is_incompressible() {
			return;
		}
		let raw_len = report.coded_bytes as f64;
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
		self.classes[class_of(compressibility)].learn(&seen);
		if let [(first, _), (second, _)] = seen[..] {
			(first.min(second)..first.max(second)).for_each(|edge| self.share_step(edge));
		}
		if !self.has_learned {
			self.has_learned = true;
			self.wanted = Wanted {
				above: TRIALS,
				below: TRIALS,
			};
		}
	}

	/// The strongest of the first rungs that packs a block unnoticed, if any does.
	fn sounding_rung(&self, block: Block) -> Option<usize> {
		let unnoticed = block.raw_len * self.unnoticed(block.raw_len);
		(0..=SOUNDING_RUNG)
			.rev()
			.find(|&rung| self.codec_seconds(block, rung) < unnoticed)
	}

	/// The rung above the one advised to compress a block of `raw_len` bytes with
	/// as well, if any, once the rung advised compressed it as `own`. The probe can
	/// take data made of long repeats for data that hardly compresses; what the rung
	/// advised made of the block tells. Where that rung was slower than expected, the
	/// rungs above are expected to be as much slower. Only a block that compressed
	/// well is tried, and of long data only one just sounded or compressed within the
	/// seconds no one notices.
	pub fn unnoticed_trial(
		&self,
		advice: &Advice,
		raw_len: u64,
		own: Measurement,
	) -> Option<usize> {
		let raw_len = raw_len as f64;
		let packed = own.packed_bytes as f64 / raw_len;
		if packed > HARDLY_COMPRESSED {
			return None;
		}
		let block = Block {
			raw_len,
			compressibility: self.rungs[advice.rung].compressibility(packed),
			class: class_of(advice.compressibility),
			read_end: 0.0,
		};
		let own_seconds = own.codec_time.as_secs_f64();
		let slower = (own_seconds / self.codec_seconds(block, advice.rung)).max(1.0);
		let seconds = |rung: usize| slower * self.codec_seconds(block, rung);
		match self.short_data_seconds {
			Some(limit) => {
				let left = self.block_seconds(block, packed, limit) - own_seconds;
				(advice.rung + 1..self.rungs.len())
					.rev()
					.find(|&rung| seconds(rung) <= left)
			}
			None => {
				let free = raw_len * self.unnoticed(raw_len) - own_seconds;
				if free <= 0.0 && !advice.is_sounding {
					return None;
				}
				self.priced_rung_above(advice.rung, block, |rung| {
					(seconds(rung) - free.max(0.0)).max(0.0)
				})
			}
		}
	}

	/// The seconds a block that compresses to `packed` of its size may take where
	/// each thread may take `limit`: its part of them, or as long as the disks take
	/// anyway for the data left.
	fn block_seconds(&self, block: Block, packed: f64, limit: f64) -> f64 {
		let part = limit * block.raw_len / block.raw_len.max(self.thread_share);
		part.max(
			self.regulator
				.io_seconds(self.unread(block.raw_len), packed),
		)
	}

	/// The rung above `own` that the preference picks for a block that `own`
	/// compressed already, if any, where the rungs above cost `seconds`. Each of them
	/// is expected to make what the class showed of it next to `own`.
	fn priced_rung_above(
		&self,
		own: usize,
		block: Block,
		seconds: impl Fn(usize) -> f64,
	) -> Option<usize> {
		let learned = |rung: usize| self.ratio(block.class, rung, |class| &class.sizes, 0.0);
		let estimates: Vec<Estimate> = (own..self.rungs.len())
			.map(|rung| {
				let seconds = if rung == own { 0.0 } else { seconds(rung) };
				let ladder = self.rungs[rung].size(block.compressibility);
				let compression = Compression {
					seconds: seconds / block.raw_len,
					size: (ladder * learned(rung) / learned(own)).min(1.0),
				};
				self.priced(rung, block, compression)
			})
			.collect();
		let [fast, strong] = self
			.end_rates
			.map(|rate| choose(estimates.iter().copied(), rate));
		let size = |rung: usize| estimates[rung].size;
		let target = size(fast) - self.gain_share * (size(fast) - size(strong));
		let picked = (fast..=strong.max(fast))
			.find(|&rung| size(rung) <= target)
			.unwrap_or(fast);
		(picked > 0).then_some(own + picked)
	}

	/// Learns from the `headway` of compressing a block when it ends, and moves it
	/// to a faster rung, to be compressed again, once it would hold packing up
	/// alone.
	pub fn learn_headway(&mut self, advice: &mut Advice, raw_len: u64, headway: Headway) {
		if headway.share < EARLIEST_HEADWAY || advice.trial.is_some() {
			return;
		}
		let Some(place) = self.in_flight.iter().position(|&done| done == advice.done) else {
			return;
		};
		self.in_flight.swap_remove(place);
		let block = Block {
			raw_len: raw_len as f64,
			compressibility: advice.compressibility,
			class: class_of(advice.compressibility),
			read_end: headway.now,
		};
		let seconds = headway.seconds / headway.share;
		advice.done = headway.now + seconds - headway.seconds;
		let late = (headway.share >= JUDGED_HEADWAY)
			.then(|| self.faster_rung(advice, block, seconds))
			.flatten();
		if let Some((fast, faster)) = late {
			let ladder = self.rungs[advice.rung].encode_seconds(block.compressibility);
			let class = &mut self.classes[block.class];
			class
				.times
				.learn(advice.rung, seconds / block.raw_len / ladder);
			class.packed[fast][advice.rung] -= block.raw_len;
			class.packed[fast][faster] += block.raw_len;
			advice.rung = faster;
			advice.fast = None;
			advice.done = headway.now + self.codec_seconds(block, faster);
		}
		self.in_flight.push(advice.done);
	}

	/// The rung of the fast choice of a block and the faster rung to compress it
	/// again with, if the block, which takes `seconds` with its own rung and is not
	/// among those in flight, ends after the rest of packing: the strongest rung
	/// that ends with the rest, or the fast choice. A block that ends alone holds
	/// all the threads up for what it saves, so the time it holds them has to buy
	/// what the same time of every thread buys before.
	fn faster_rung(&self, advice: &Advice, block: Block, seconds: f64) -> Option<(usize, usize)> {
		let fast = advice.fast?;
		let expected = self.codec_seconds(block, advice.rung);
		let rest_end = self.rest_end(block, self.planned(block), expected);
		let again = |rung: usize| self.codec_seconds(block, rung);
		let faster = (fast..advice.rung)
			.rev()
			.find(|&rung| block.read_end + again(rung) <= rest_end)
			.unwrap_or(fast);
		let held_up = advice.done - rest_end.max(block.read_end + again(faster));
		let bought = (seconds - again(faster)) / self.threads;
		(held_up > WORTH_REDOING * bought).then_some((fast, faster))
	}

	/// Tells every class what the others showed of the step above the rung of
	/// `edge`.
	fn share_step(&mut self, edge: usize) {
		let kinds: [fn(&mut Class) -> &mut Learning; 2] =
			[|class| &mut class.sizes, |class| &mut class.times];
		for learning in kinds {
			let steps: Vec<Mean> = self
				.classes
				.iter_mut()
				.map(|class| learning(class).steps[edge])
				.collect();
			for (index, class) in self.classes.iter_mut().enumerate() {
				learning(class).priors[edge] = neighbours_level(index, &steps, 0.0);
			}
		}
	}

	/// Learns how long compressing takes on this computer now over what the
	/// ladder expects, as measured before packing.
	pub fn learn_pace(&mut self, pace: f64) {
		self.pace = surprise(pace);
	}

	/// Learns what the disks gave when measured before packing.
	pub fn learn_disk(&mut self, disk: DiskSpeed) {
		self.regulator.learn_disk(disk);
	}

	/// What the price of the codec's time comes from now; none until the disks are
	/// measured.
	pub fn tuning(&self) -> Option<Tuning> {
		self.regulator.tuning()
	}

	fn next_rung(&mut self, block: Block) -> Advice {
		self.classes[block.class].fade();
		let estimates: Vec<Estimate> = (0..self.rungs.len())
			.map(|rung| self.estimate(rung, block))
			.collect();
		let ends = [FAST, STRONG].map(|end| self.settle(block.class, end, &estimates));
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
		let ends = ends.map(|end| end.to);
		let rung = self.rung_between(block, ends, &estimates);
		let trial = self.neighbour_trial(block, rung);
		// The smaller result is kept: the stronger rung's, as a rule.
		let kept = trial.map_or(rung, |trial| trial.max(rung));
		self.count(block, ends[0], kept);
		Advice {
			rung,
			trial,
			compressibility: block.compressibility,
			moved,
			is_sounding: false,
			fast: (trial.is_none() && rung > ends[0] && self.gain_share < 1.0).then_some(ends[0]),
			done: 0.0,
		}
	}

	/// Counts a block as advised the rung of `kept` where the fast choice had the
	/// rung of `fast`.
	fn count(&mut self, block: Block, fast: usize, kept: usize) {
		self.classes[block.class].packed[fast][kept] += block.raw_len;
		self.advised += block.raw_len;
	}

	/// Moves the fast choice or the strong one of a class, by `end`, to the rung
	/// the estimates promise to be worth more by a margin.
	fn settle(&mut self, class: usize, end: usize, estimates: &[Estimate]) -> Settled {
		let rate = self.end_rates[end];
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
	fn rung_between(&mut self, block: Block, ends: [usize; 2], estimates: &[Estimate]) -> usize {
		let [fast, strong] = ends;
		if self.gain_share >= 1.0 {
			return strong;
		}
		// Until the blocks of the class are shared between two rungs.
		self.classes[block.class].planned =
			self.encode_seconds(block.class, fast, block.compressibility);
		if self.gain_share <= 0.0 || strong <= fast {
			return fast;
		}
		let size = |rung: usize| estimates[rung].size;
		let owed = |fast: usize| self.gain_share * (size(fast) - size(strong));
		let target = size(fast) - owed(fast);
		let efficient = efficient_rungs(fast, strong, estimates);
		let Some(pair) = efficient.windows(2).find(|pair| size(pair[1]) <= target) else {
			return fast;
		};
		let [faster, slower] = [pair[0], pair[1]];
		// What the blocks of the class have to save over the fast choice, less what
		// those advised save, and what the rest saves with the faster rung: the
		// slower one saves the difference.
		let saved = |rung: usize| size(fast) - size(rung);
		let class = &self.classes[block.class];
		let share = (class.advised() + block.raw_len) / (self.advised + block.raw_len);
		let left = share * (self.left() + block.raw_len);
		// What the blocks advised owe yet, each counted from its own fast rung.
		let short: f64 = (class.packed.iter().enumerate())
			.flat_map(|(fast, packed)| {
				let short = move |(rung, bytes): (usize, &f64)| {
					bytes * (owed(fast) + size(rung) - size(fast))
				};
				packed.iter().enumerate().map(short)
			})
			.sum();
		let wanted = short + left * (owed(fast) - saved(faster));
		let slower_bytes = wanted / (size(faster) - size(slower));
		let need = (slower_bytes / left).clamp(0.0, 1.0);
		let seconds = [faster, slower].map(|rung| self.codec_seconds(block, rung));
		// The rest of the class as planned: the slower rung for the share of it that
		// needs it.
		self.classes[block.class].planned =
			(seconds[0] + need * (seconds[1] - seconds[0])) / block.raw_len;
		let planned = self.planned(block);
		let rest_end = self.rest_end(block, planned, seconds[1]);
		if block.read_end + seconds[1] > rest_end {
			return faster;
		}
		let closing = self.closing_bytes(block, planned, seconds[1]);
		let open = share * ((self.left() - closing).max(0.0) + block.raw_len);
		let slower_share = (slower_bytes / open).clamp(0.0, 1.0);
		let owed = &mut self.classes[block.class].owed;
		*owed += slower_share;
		if *owed >= 0.5 {
			*owed -= 1.0;
			slower
		} else {
			faster
		}
	}

	/// The seconds of a thread a byte of the blocks left takes as planned: they are
	/// of the classes of the blocks advised and of `block`, as many of each.
	fn planned(&self, block: Block) -> f64 {
		let seconds: f64 = (self.classes.iter().enumerate())
			.map(|(index, class)| {
				let own = if index == block.class {
					block.raw_len
				} else {
					0.0
				};
				(class.advised() + own) * class.planned
			})
			.sum();
		seconds / (self.advised + block.raw_len)
	}

	/// When the rest of packing ends if a byte of the blocks left takes `planned`
	/// seconds of a thread, in seconds from the start of packing: once the other
	/// threads packed them after the blocks they are at, and no sooner than the
	/// disks give them, nor than the seconds no one notices; where the data is one
	/// round of blocks, no sooner than a block taking `slow_seconds` ends either.
	fn rest_end(&self, block: Block, planned: f64, slow_seconds: f64) -> f64 {
		let mut free: Vec<f64> = self
			.in_flight
			.iter()
			.map(|done| done.max(block.read_end))
			.collect();
		let others = self.threads as usize - 1;
		free.resize(free.len().max(others), block.read_end);
		free.sort_by(f64::total_cmp);
		let io_seconds = self.regulator.io_seconds(self.unread(block.raw_len), 1.0);
		let end = shared_end(&free, self.left() * planned)
			.max(block.read_end + io_seconds)
			.max(self.unnoticed_seconds);
		let data = self.advised + block.raw_len + self.left();
		if data > self.threads * block.raw_len {
			return end;
		}
		let started = self.started.unwrap_or(block.read_end);
		end.max(started + (1.0 + FIRST_ROUND_SLACK) * slow_seconds)
	}

	/// The bytes left to pack when a block of the size of `block` taking
	/// `slow_seconds` no longer ends before the rest does at `planned` seconds a
	/// byte: what the other threads, halfway through their blocks, pack in that
	/// time, or what the disks give in it if that is less.
	fn closing_bytes(&self, block: Block, planned: f64, slow_seconds: f64) -> f64 {
		let packed = (self.threads - 1.0) * (slow_seconds / planned - block.raw_len / 2.0).max(0.0);
		let io_seconds = self.regulator.io_seconds(1.0, 1.0);
		if io_seconds > 0.0 {
			packed.min(slow_seconds / io_seconds)
		} else {
			packed
		}
	}

	/// The neighbouring rung to try a block of `rung` with, if any: above or below
	/// while trials are wanted there, and by turns every few blocks of its class.
	fn neighbour_trial(&mut self, block: Block, rung: usize) -> Option<usize> {
		let trial = self.trial_rung(block.class, rung);
		// A trial the rest of packing cannot afford counts as made: the rest only
		// shrinks, so waiting for it would hold up the trials the other way for good.
		match trial {
			Some(trial) if trial > rung => self.wanted.above = self.wanted.above.saturating_sub(1),
			Some(_) => self.wanted.below = self.wanted.below.saturating_sub(1),
			None => {}
		}
		trial.filter(|&trial| self.is_affordable(block, rung, trial))
	}

	fn trial_rung(&mut self, class: usize, rung: usize) -> Option<usize> {
		self.classes[class].blocks += 1;
		let blocks = self.classes[class].blocks;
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
		} else if !blocks.is_multiple_of(TRIAL_CADENCE) {
			None
		} else if (blocks / TRIAL_CADENCE).is_multiple_of(2) {
			above.or(below)
		} else {
			below.or(above)
		}
	}

	/// Whether compressing a block of `raw_len` bytes of a class with `trial` as
	/// well as with `rung` takes a small share of what packing the rest is expected
	/// to take: the rest may be data that packs much faster than the block.
	fn is_affordable(&self, block: Block, rung: usize, trial: usize) -> bool {
		let trial_seconds = self.codec_seconds(block, trial);
		let at_rung = self.left() * self.encode_seconds(block.class, rung, block.compressibility)
			/ self.threads;
		let rest_seconds = self
			.regulator
			.seconds_left(self.left())
			.map_or(at_rung, |at_speed| at_speed.min(at_rung));
		trial_seconds <= TRIAL_SHARE * rest_seconds
	}

	/// What a rung is expected to give on a block of `raw_len` bytes, from what its
	/// class showed so far, and all the classes. The price prices packing only:
	/// extracting is another matter. The seconds no one notices go to the time of
	/// extracting only: that of packing is told by the probe alone so far, which
	/// can miss it far, and [`Tuner::unnoticed_trial`] spends them once the block
	/// shows it.
	fn estimate(&self, rung: usize, block: Block) -> Estimate {
		let ladder = &self.rungs[rung];
		let size = self.ratio(block.class, rung, |class| &class.sizes, 0.0);
		let compression = Compression {
			seconds: self.encode_seconds(block.class, rung, block.compressibility),
			size: (ladder.size(block.compressibility) * size).min(1.0),
		};
		self.priced(rung, block, compression)
	}

	/// What a rung giving `compression` on a block is worth: its size, and the
	/// seconds of packing it, priced, and of extracting it that anyone notices.
	fn priced(&self, rung: usize, block: Block, compression: Compression) -> Estimate {
		let encode = self
			.regulator
			.priced(compression, block.raw_len, self.unread(block.raw_len));
		let unnoticed = self.unnoticed(block.raw_len);
		let decode = (1.0 / self.rungs[rung].decode_speed - unnoticed).max(0.0);
		Estimate {
			size: compression.size,
			seconds: encode + decode,
		}
	}

	/// The seconds of a thread a byte of a block of `raw_len` bytes takes to pack,
	/// or to extract, that no one notices: the seconds of a thread no one notices
	/// for the block, or for the share of the data of its thread where that is
	/// larger.
	fn unnoticed(&self, raw_len: f64) -> f64 {
		self.unnoticed_seconds / raw_len.max(self.thread_share)
	}

	/// The bytes left to read once a block of `raw_len` bytes is read: the other
	/// threads are halfway through reading blocks of about its size, on the whole.
	fn unread(&self, raw_len: f64) -> f64 {
		(self.left() - (self.threads - 1.0) * raw_len / 2.0).max(0.0)
	}

	/// The seconds one thread is expected to take to compress a block with a rung.
	fn codec_seconds(&self, block: Block, rung: usize) -> f64 {
		block.raw_len * self.encode_seconds(block.class, rung, block.compressibility)
	}

	/// The seconds one thread is expected to take to compress a byte of a block of
	/// a class with a rung.
	fn encode_seconds(&self, class: usize, rung: usize, compressibility: f64) -> f64 {
		let time = self.ratio(class, rung, |class| &class.times, self.pace);
		time * self.rungs[rung].encode_seconds(compressibility)
	}

	/// The ratio a class expects of a rung over what the ladder expects, in what
	/// `learning` picks of a class: its sizes or its times, which are off the
	/// ladder by `offset`, a logarithm, before any block tells.
	fn ratio(
		&self,
		class: usize,
		rung: usize,
		learning: fn(&Class) -> &Learning,
		offset: f64,
	) -> f64 {
		learning(&self.classes[class]).ratio(rung, || self.beside(class, rung, learning, offset))
	}

	/// What the other classes showed of a rung, drawn toward what all the blocks
	/// showed of all the rungs, and the ladder moved by `offset`: the ladder is off
	/// by ranges of compressibility, and this computer, or this data, all along.
	fn beside(
		&self,
		class: usize,
		rung: usize,
		learning: fn(&Class) -> &Learning,
		offset: f64,
	) -> f64 {
		let levels =
			|rung: usize| (self.classes.iter()).map(move |class| learning(class).levels[rung]);
		let (sum, count) = (0..self.rungs.len())
			.flat_map(levels)
			.fold((0.0, 0.0), |(sum, count), level| {
				(sum + level.sum, count + level.count)
			});
		let overall = (sum + LADDER_BLOCKS * offset) / (count + LADDER_BLOCKS);
		neighbours_level(class, &levels(rung).collect::<Vec<Mean>>(), overall)
	}
}

#[cfg(test)]
impl Tuner {
	/// What the tuner learned of the class of `compressibility`.
	pub fn learned(&self, compressibility: f64) -> Learned {
		let index = class_of(compressibility);
		let ratios = (0..self.rungs.len())
			.map(|rung| {
				(
					self.ratio(index, rung, |class| &class.sizes, 0.0),
					self.ratio(index, rung, |class| &class.times, self.pace),
				)
			})
			.collect();
		Learned {
			ends: self.classes[index].ends,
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
	/// Nothing learned yet of `rungs`. The time a codec takes over what the ladder
	/// expects tells nothing of another codec: Zstandard gives up on data that
	/// hardly compresses, where LZMA2 takes its longest.
	fn new(rungs: &[Rung]) -> Self {
		let rung_count = rungs.len();
		let other_codec = |pair: &[Rung]| {
			mem::discriminant(&pair[0].setting) != mem::discriminant(&pair[1].setting)
		};
		Class {
			sizes: Learning::new(SIZE_DEVIATION, vec![false; rung_count.saturating_sub(1)]),
			times: Learning::new(TIME_DEVIATION, rungs.windows(2).map(other_codec).collect()),
			ends: [None; 2],
			owed: 0.0,
			packed: vec![vec![0.0; rung_count]; rung_count],
			planned: 0.0,
			blocks: 0,
		}
	}

	/// Lets what was learned weigh less, as a new block of the class comes.
	fn fade(&mut self) {
		self.sizes.fade();
		self.times.fade();
	}

	/// The bytes of the blocks of the class advised.
	fn advised(&self) -> f64 {
		self.packed.iter().flatten().sum()
	}

	/// Learns the size and time ratios that rungs showed on one block, and the
	/// steps between them.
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
				.learn_steps(first, second, second_size / first_size);
			self.times
				.learn_steps(first, second, second_time / first_time);
		}
	}
}

impl Learning {
	/// Nothing learned yet of the rungs that the steps of `blind` lie between.
	fn new(deviation: f64, blind: Vec<bool>) -> Self {
		let edge_count = blind.len();
		Learning {
			levels: vec![Mean::default(); edge_count + 1],
			steps: vec![Mean::default(); edge_count],
			priors: vec![0.0; edge_count],
			deviation,
			blind,
		}
	}

	fn fade(&mut self) {
		(self.levels.iter_mut().chain(&mut self.steps)).for_each(Mean::fade);
	}

	fn learn(&mut self, rung: usize, ratio: f64) {
		self.levels[rung].add(surprise(ratio));
	}

	/// Learns how `second` compared to `first` on the same block, as much on each
	/// step between them: a trial of a rung further off tells of them together.
	fn learn_steps(&mut self, first: usize, second: usize, ratio: f64) {
		let surprise = if second > first {
			surprise(ratio)
		} else {
			-surprise(ratio)
		};
		let steps = &mut self.steps[first.min(second)..first.max(second)];
		let share = surprise / steps.len() as f64;
		steps.iter_mut().for_each(|step| step.add(share));
	}

	/// The ratio expected of a rung: what every rung showed, carried over to it by
	/// what pairs of neighbouring rungs showed, drawn toward what the other classes
	/// showed of them, and weighed by its blocks and by how far it tells of the
	/// rung; where no block of the class tells of the rung, what the other classes
	/// have of it `beside`, as a logarithm. Rungs compare by the pairs alone, which
	/// the probe cannot blur, and what is expected moves smoothly as the blocks
	/// shift from rung to rung: taken from one rung, it would jump when another
	/// overtook it.
	fn ratio(&self, rung: usize, beside: impl FnOnce() -> f64) -> f64 {
		let step = |edge: usize| self.steps[edge].drawn_toward(self.priors[edge], self.deviation);
		let between = |anchor: usize| anchor.min(rung)..anchor.max(rung);
		let carried = |(anchor, level): (usize, &Mean)| {
			let steps: f64 = between(anchor).map(step).sum();
			let value = if rung > anchor {
				level.mean()? + steps
			} else {
				level.mean()? - steps
			};
			let reach: f64 = between(anchor).map(|edge| self.trust(edge)).product();
			Some((value, reach, level.count * reach))
		};
		let (sum, reached, weight) = (self.levels.iter().enumerate()).filter_map(carried).fold(
			(0.0, 0.0_f64, 0.0),
			|(sum, reached, all), (value, reach, weight)| {
				(sum + weight * value, reached.max(reach), all + weight)
			},
		);
		if reached >= 1.0 {
			return (sum / weight).exp();
		}
		let unreached = 1.0 - reached;
		((sum + unreached * beside()) / (weight + unreached)).exp()
	}

	/// How far what a rung showed tells of the rung across a step: all the way, or
	/// across a blind step as far as the pairs measured it.
	fn trust(&self, edge: usize) -> f64 {
		if !self.blind[edge] {
			return 1.0;
		}
		let pairs = self.steps[edge].count;
		pairs / (pairs + 1.0)
	}
}

impl Mean {
	fn add(&mut self, value: f64) {
		self.sum += value;
		self.squares += value * value;
		self.count += 1.0;
	}

	fn fade(&mut self) {
		self.sum *= FADING;
		self.squares *= FADING;
		self.count *= FADING;
	}

	/// How far the values scatter about their mean, squared; none of fewer than two.
	fn variance(&self) -> Option<f64> {
		let count = self.count;
		(count > 1.0).then(|| (self.squares - self.sum * self.sum / count).max(0.0) / (count - 1.0))
	}

	fn mean(&self) -> Option<f64> {
		(self.count > 0.0).then(|| self.sum / self.count)
	}

	/// The mean, drawn toward `prior`, itself off by about `deviation`: the more,
	/// the more the values scatter.
	fn drawn_toward(&self, prior: f64, deviation: f64) -> f64 {
		let (least, most) = PAIR_WEIGHTS;
		let weight = self
			.variance()
			.map_or(1.0, |variance| variance / (deviation * deviation))
			.clamp(least, most);
		(self.sum + weight * prior) / (self.count + weight)
	}
}

/// The logarithm of a ratio of what happened to what was expected, within
/// [`LARGEST_SURPRISE`].
fn surprise(ratio: f64) -> f64 {
	ratio.clamp(1.0 / LARGEST_SURPRISE, LARGEST_SURPRISE).ln()
}

/// What a class expects where its own blocks tell nothing, given what every
/// class showed in `means`: each other class by its values, the nearer in
/// compressibility the more, and the ladder as one class more. It weighs as the other classes do: a
/// block or two of another class, packed while the threads were still reading,
/// tell little of this one.
fn neighbours_level(class: usize, means: &[Mean], prior: f64) -> f64 {
	let (sum, weight) = means
		.iter()
		.enumerate()
		.filter(|&(other, _)| other != class)
		.filter_map(|(other, mean)| {
			let nearness = NEIGHBOUR_WEIGHT.powi(other.abs_diff(class) as i32);
			let weight = nearness * mean.count / (mean.count + 1.0);
			Some((weight * mean.mean()?, weight))
		})
		.fold((0.0, 0.0), |(sum, all), (value, weight)| {
			(sum + value, all + weight)
		});
	(sum + prior) / (1.0 + weight)
}

/// When threads free at the times of `free`, in order, are done with `work`
/// seconds of work shared between them: no sooner than the last of them is free,
/// and never with no thread.
fn shared_end(free: &[f64], work: f64) -> f64 {
	let Some(&last) = free.last() else {
		return f64::INFINITY;
	};
	let mut left = work;
	for (place, pair) in free.windows(2).enumerate() {
		let threads = (place + 1) as f64;
		let room = threads * (pair[1] - pair[0]);
		if room >= left {
			return last;
		}
		left -= room;
	}
	last + left / free.len() as f64
}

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

/// The class of the blocks the probe finds this compressible.
pub(crate) fn class_of(compressibility: f64) -> usize {
	CLASS_BOUNDS.partition_point(|&bound| bound < compressibility)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::codec::Lzma2Level;
	use crate::ladder::LADDER;

	/// A block too large to pack unnoticed.
	const BLOCK: usize = 1 << 30;
	/// A block that packs unnoticed.
	const SMALL_BLOCK: u64 = 16 << 20;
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

	/// A world where the sizes are what the ladder expects.
	type LadderWorld = World<fn(usize) -> f64>;

	/// A world where the ladder is right about everything.
	fn as_measured(compressibility: f64) -> LadderWorld {
		World {
			compressibility,
			size_truth: |_| 1.0,
			slowness: 1.0,
			archive_speed: f64::INFINITY,
		}
	}

	fn tuner(preference: Preference, total: u64) -> Tuner {
		Tuner::new(preference, 8, total, None)
	}

	#[test]
	fn an_incompressible_block_takes_the_fastest_rung() {
		let mut tuner = tuner(Preference::STRONG, 1 << 40);

		let advice = tuner.advise(BLOCK as u64, 1.0, Duration::ZERO);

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
				let advice = tuner.advise(BLOCK as u64, world.compressibility, Duration::ZERO);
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
					coded_bytes: BLOCK as u64,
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
			.advise(BLOCK as u64, compressibility, Duration::ZERO)
			.rung
	}

	#[test]
	fn where_the_ladder_is_right_a_class_keeps_its_rung() {
		let mut tuner = tuner(Preference::STRONG, ENDLESS);

		let rungs = rungs(&pack(&mut tuner, 64, &as_measured(0.2)));

		assert!(rungs.iter().all(|&rung| rung == rungs[0]), "{rungs:?}");
	}

	#[test]
	fn a_class_where_stronger_rungs_pay_off_more_moves_up_the_ladder() {
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);
		let first = first_rung(Preference::NORMAL, 0.45);
		let world = World {
			compressibility: 0.45,
			// The stronger rungs make a quarter of the size the ladder expects.
			size_truth: |rung| if rung > first { 0.25 } else { 1.0 },
			slowness: 1.0,
			archive_speed: f64::INFINITY,
		};

		let rungs = rungs(&pack(&mut tuner, 64, &world));

		// The preference shares the blocks between two rungs: not every block moves up.
		assert!(
			rungs.iter().any(|&rung| rung > first),
			"{first} then {rungs:?}"
		);
	}

	#[test]
	fn fewer_threads_take_the_rungs_of_more() {
		let first = |threads: usize| {
			Tuner::new(Preference::NORMAL, threads, ENDLESS, None)
				.advise(BLOCK as u64, 0.2, Duration::ZERO)
				.rung
		};

		assert_eq!(first(4), first(24));
	}

	#[test]
	fn a_slower_computer_takes_faster_rungs() {
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);
		let first = first_rung(Preference::NORMAL, 0.2);
		let world = World {
			slowness: 20.0,
			..as_measured(0.2)
		};

		let rungs = rungs(&pack(&mut tuner, 64, &world));

		assert!(*rungs.last().unwrap() < first, "{first} then {rungs:?}");
	}

	#[test]
	fn a_computer_measured_slower_takes_faster_rungs_from_the_first_block() {
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);
		tuner.learn_pace(20.0);

		let advice = tuner.advise(BLOCK as u64, 0.2, Duration::ZERO);

		assert!(advice.rung < first_rung(Preference::NORMAL, 0.2));
	}

	/// The first round of long data under the normal preference: the tuner, and
	/// the blocks it shared out to the slower of two rungs.
	fn first_round_shared_out() -> (Tuner, Vec<Advice>) {
		let mut tuner = tuner(Preference::NORMAL, 64 * BLOCK as u64);
		let advices: Vec<Advice> = (0..8)
			.map(|_| tuner.advise(BLOCK as u64, 0.3, Duration::ZERO))
			.filter(|advice| advice.fast.is_some())
			.collect();
		assert!(advices.len() > 1, "{advices:?}");
		(tuner, advices)
	}

	/// The headway of a block of the first round at a `share` of it, its rung
	/// `slowness` times slower than the ladder says.
	fn headway(advice: &Advice, share: f64, slowness: f64) -> Headway {
		let ladder = BLOCK as f64 * LADDER[advice.rung].encode_seconds(0.3);
		Headway {
			share,
			seconds: share * slowness * ladder,
			now: share * slowness * ladder,
		}
	}

	/// The rung of a block once it told its headway at a `share` of it, its rung
	/// `slowness` times slower than the ladder says.
	fn rung_at_headway(tuner: &mut Tuner, mut advice: Advice, share: f64, slowness: f64) -> usize {
		let headway = headway(&advice, share, slowness);
		tuner.learn_headway(&mut advice, BLOCK as u64, headway);
		advice.rung
	}

	#[test]
	fn a_block_that_would_end_alone_long_after_the_rest_moves_to_a_faster_rung() {
		let (mut tuner, advices) = first_round_shared_out();

		let rung = rung_at_headway(&mut tuner, advices[0], 0.25, 100.0);

		assert!(rung < advices[0].rung);
	}

	#[test]
	fn a_block_as_fast_as_expected_keeps_its_rung() {
		let (mut tuner, advices) = first_round_shared_out();

		let rung = rung_at_headway(&mut tuner, advices[0], 0.25, 1.0);

		assert_eq!(rung, advices[0].rung);
	}

	#[test]
	fn a_block_is_not_found_late_before_the_blocks_started_with_it_told_their_ends() {
		let (mut tuner, advices) = first_round_shared_out();

		let rung = rung_at_headway(&mut tuner, advices[0], 0.1, 100.0);

		assert_eq!(rung, advices[0].rung);
	}

	#[test]
	fn blocks_that_run_late_alike_keep_their_rungs() {
		let (mut tuner, mut advices) = first_round_shared_out();
		for advice in &mut advices {
			let early = headway(advice, 0.1, 100.0);
			tuner.learn_headway(advice, BLOCK as u64, early);
		}

		let rung = rung_at_headway(&mut tuner, advices[0], 0.25, 100.0);

		assert_eq!(rung, advices[0].rung);
	}

	#[test]
	fn a_slow_archive_takes_stronger_rungs() {
		let mut tuner = tuner(Preference::FAST, ENDLESS);
		let first = first_rung(Preference::FAST, 0.3);
		let world = World {
			archive_speed: 20e6,
			..as_measured(0.3)
		};

		let rungs = rungs(&pack(&mut tuner, 64, &world));

		assert!(*rungs.last().unwrap() > first, "{first} then {rungs:?}");
	}

	#[test]
	fn what_a_class_learned_leaves_other_classes_alone() {
		let mut tuner = tuner(Preference::STRONG, ENDLESS);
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

		assert_eq!(tuner.advise(BLOCK as u64, 0.6, Duration::ZERO).rung, other);
	}

	#[test]
	fn what_a_class_learned_of_its_new_blocks_outweighs_its_old_ones() {
		let mut tuner = tuner(Preference::STRONG, ENDLESS);
		let old = World {
			compressibility: 0.2,
			size_truth: |_| 0.5,
			slowness: 1.0,
			archive_speed: f64::INFINITY,
		};
		pack(&mut tuner, 64, &old);
		let rung = rungs(&pack(&mut tuner, 16, &as_measured(0.2)))[15];

		let (size, _) = tuner.learned(0.2).ratios[rung];

		assert!(size > 0.8, "{size}");
	}

	/// The time a tuner expects the rungs to take on blocks compressing to 0.6,
	/// over what the ladder expects, once it packed `blocks` blocks compressing to
	/// 0.45 on a computer four times as fast as the ladder's.
	fn time_expected_beside_a_fast_class(blocks: usize) -> f64 {
		let mut tuner = tuner(Preference::STRONG, ENDLESS);
		let world = World {
			slowness: 0.25,
			..as_measured(0.45)
		};
		pack(&mut tuner, blocks, &world);
		let (_, time) = tuner.learned(0.6).ratios[0];
		time
	}

	#[test]
	fn one_block_of_another_class_tells_a_class_little_of_the_time_its_rungs_take() {
		let time = time_expected_beside_a_fast_class(1);

		assert!(time > 0.7, "{time}");
		assert!(time < 1.0, "{time}");
	}

	#[test]
	fn the_blocks_of_another_class_tell_a_class_the_more_the_more_they_are() {
		let [one, many] = [1, 64].map(time_expected_beside_a_fast_class);

		assert!(many < one, "{one} {many}");
	}

	/// The rungs normal takes for eight blocks compressing to 0.45 that are read
	/// late, after 32 blocks that compress to 0.1 and pack much faster, with
	/// `left` blocks to pack after them.
	fn rungs_of_slow_blocks_after_fast_ones(left: usize) -> Vec<usize> {
		let total = (32 + 8 + left) * BLOCK;
		let mut tuner = tuner(Preference::NORMAL, total as u64);
		pack(&mut tuner, 32, &as_measured(0.1));
		(0..8)
			.map(|_| {
				let read_end = Duration::from_secs(60);
				let advice = tuner.advise(BLOCK as u64, 0.45, read_end);
				// Too short a block to learn from: it only ends.
				let ended = Measurement {
					packed_bytes: 0,
					codec_time: Duration::ZERO,
				};
				tuner.record(advice, ended, None, &BlockReport::default());
				advice.rung
			})
			.collect()
	}

	#[test]
	fn a_block_ending_after_the_rest_as_the_classes_before_it_pack_takes_the_faster_rung() {
		let [ample, late] = [4096, 12].map(rungs_of_slow_blocks_after_fast_ones);

		let slower = *ample.iter().max().unwrap();
		assert!(late.iter().all(|&rung| rung < slower), "{ample:?} {late:?}");
	}

	/// The size `blocks` blocks take, relative to the raw one, in each of the
	/// `worlds` in turn, of `total` bytes to pack.
	fn packed_size(
		preference: Preference,
		total: u64,
		blocks: usize,
		worlds: &[LadderWorld],
	) -> f64 {
		let mut tuner = tuner(preference, total);
		let advices = worlds
			.iter()
			.flat_map(|world| pack(&mut tuner, blocks, world));
		let sizes = advices.map(|advice| LADDER[advice.rung].size(0.2));
		sizes.sum::<f64>() / (blocks * worlds.len()) as f64
	}

	/// Checks that levels 1 to 4 save more by even steps, and level 5 the most, given
	/// the sizes the levels pack to.
	fn assert_even_steps(sizes: [f64; 5]) {
		let [first, second, third, fourth, fifth] = sizes;
		assert!(first > fourth && fourth > fifth, "{sizes:?}");
		let shares = [second, third].map(|size| (first - size) / (first - fourth));
		for (share, expected) in shares.into_iter().zip([1.0 / 3.0, 2.0 / 3.0]) {
			assert!((share - expected).abs() < 0.05, "{shares:?}");
		}
	}

	/// The rungs of the first block of every thread, all read at once, where the
	/// data is `rounds` such rounds of blocks.
	fn rungs_of_the_first_round(rounds: usize) -> Vec<usize> {
		let threads = 24;
		let mut tuner = Tuner::new(
			Preference::NORMAL,
			threads,
			(rounds * threads * BLOCK) as u64,
			None,
		);
		(0..threads)
			.map(|_| tuner.advise(BLOCK as u64, 0.3, Duration::ZERO).rung)
			.collect()
	}

	#[test]
	fn data_of_one_round_shares_its_blocks_between_two_rungs() {
		let rungs = rungs_of_the_first_round(1);

		assert!(rungs.iter().max() > rungs.iter().min(), "{rungs:?}");
	}

	#[test]
	fn the_first_round_of_longer_data_takes_no_rung_that_outlasts_the_rest() {
		let rungs = rungs_of_the_first_round(2);

		assert!(rungs.iter().max() == rungs.iter().min(), "{rungs:?}");
	}

	#[test]
	fn levels_1_to_4_save_more_by_even_steps_and_level_5_the_most() {
		let worlds = [as_measured(0.2)];

		let sizes = Preference::ALL.map(|preference| packed_size(preference, ENDLESS, 96, &worlds));

		assert_even_steps(sizes);
	}

	#[test]
	fn the_blocks_that_end_packing_take_the_faster_rung_of_a_preference_in_between() {
		let blocks = 96;
		let mut tuner = tuner(Preference::NORMAL, (blocks * BLOCK) as u64);

		let rungs = rungs(&pack(&mut tuner, blocks, &as_measured(0.2)));

		let faster = *rungs.iter().min().unwrap();
		let last = &rungs[blocks - 4..];
		assert!(last.iter().all(|&rung| rung == faster), "{rungs:?}");
	}

	/// The rungs of 96 blocks packed as normal out of files that hold as much
	/// again `spare` times over in files of the same lengths, once `settle` told
	/// the tuner what comparing found of them.
	fn rungs_beside_files_of_the_same_lengths(
		spare: u64,
		settle: fn(&mut Tuner, u64),
	) -> Vec<usize> {
		let blocks = 96;
		let packed = (blocks * BLOCK) as u64;
		let mut tuner = tuner(Preference::NORMAL, (1 + spare) * packed);
		tuner.expect_copies(spare * packed);
		settle(&mut tuner, packed);
		rungs(&pack(&mut tuner, blocks, &as_measured(0.2)))
	}

	#[test]
	fn files_not_compared_yet_that_may_be_copies_count_as_none_left_to_pack() {
		let rungs = rungs_beside_files_of_the_same_lengths(4, |_, _| {});

		let faster = *rungs.iter().min().unwrap();
		let last = &rungs[rungs.len() - 4..];
		assert!(last.iter().all(|&rung| rung == faster), "{rungs:?}");
	}

	#[test]
	fn files_not_compared_yet_count_as_left_to_pack_once_those_compared_were_no_copies() {
		let rungs = rungs_beside_files_of_the_same_lengths(2, |tuner, packed| {
			tuner.settle_copies(packed, 0);
		});

		let faster = *rungs.iter().min().unwrap();
		let last = &rungs[rungs.len() - 8..];
		assert!(last.iter().any(|&rung| rung != faster), "{rungs:?}");
	}

	#[test]
	fn a_preference_in_between_saves_its_share_ahead_of_the_blocks_that_end_packing() {
		let blocks = 96;
		let total = (blocks * BLOCK) as u64;
		let worlds = [as_measured(0.2)];

		let sizes =
			Preference::ALL.map(|preference| packed_size(preference, total, blocks, &worlds));

		assert_even_steps(sizes);
	}

	#[test]
	fn a_preference_in_between_counts_its_share_from_the_fast_rung_each_block_had() {
		let slow_archive = World {
			archive_speed: 20e6,
			..as_measured(0.2)
		};
		let worlds = [as_measured(0.2), slow_archive];

		let sizes = Preference::ALL.map(|preference| packed_size(preference, ENDLESS, 48, &worlds));

		assert_even_steps(sizes);
	}

	#[test]
	fn long_data_tries_neighbouring_rungs() {
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);

		let advices = pack(&mut tuner, 16, &as_measured(0.2));

		assert!(advices.iter().any(|advice| advice.trial.is_some()));
	}

	#[test]
	fn a_class_tries_a_neighbouring_rung_every_eight_of_its_blocks() {
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);
		pack(&mut tuner, 16, &as_measured(0.2));

		let advices = pack(&mut tuner, 64, &as_measured(0.2));

		let trials = advices
			.iter()
			.filter(|advice| advice.trial.is_some())
			.count();
		assert_eq!(trials, 8);
	}

	#[test]
	fn a_trial_that_would_hold_up_the_end_of_packing_is_not_made() {
		let mut tuner = tuner(Preference::NORMAL, 8 * BLOCK as u64);

		let advices = pack(&mut tuner, 8, &as_measured(0.2));

		assert!(advices.iter().all(|advice| advice.trial.is_none()));
	}

	#[test]
	fn a_trial_longer_than_packing_has_left_at_the_speed_it_kept_is_not_made() {
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);
		let first = tuner.advise(BLOCK as u64, 0.2, Duration::ZERO);
		let measurement = Measurement {
			packed_bytes: BLOCK as u64 / 5,
			codec_time: Duration::from_millis(10),
		};
		// The block was read in no time: at that speed the rest is packed at once.
		let read_at_once = BlockReport {
			bytes: BLOCK as u64,
			coded_bytes: BLOCK as u64,
			read_end: Duration::from_nanos(1),
			..BlockReport::default()
		};
		tuner.record(first, measurement, None, &read_at_once);

		let advice = tuner.advise(BLOCK as u64, 0.2, Duration::ZERO);

		assert_eq!(advice.trial, None);
	}

	#[test]
	fn a_trial_above_too_slow_to_make_leaves_the_trials_below() {
		// Long enough data to try the faster rung below, too short for the slower
		// one above.
		let mut tuner = tuner(Preference::STRONG, 48 * BLOCK as u64);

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
		let mut tuner = tuner(Preference::NORMAL, ENDLESS);
		let world = World {
			slowness: 0.25,
			..as_measured(0.99)
		};
		pack(&mut tuner, 64, &world);

		let other = tuner.advise(BLOCK as u64, 0.45, Duration::ZERO).rung;

		assert_eq!(other, first_rung(Preference::NORMAL, 0.45));
	}

	#[test]
	fn a_block_that_packs_unnoticed_takes_zstandard_9_first() {
		for preference in Preference::ALL {
			let mut tuner = tuner(preference, SMALL_BLOCK);

			let advice = tuner.advise(SMALL_BLOCK, 0.3, Duration::ZERO);

			assert_eq!(
				tuner.setting(advice.rung),
				CodecSetting::Zstd { level: 9 },
				"{preference:?}"
			);
		}
	}

	/// The rung every preference tries on a block of short data that ZSTD 9 packed
	/// as fast as expected, once `prepare` told the tuner more.
	fn rungs_tried_on_short_data(prepare: fn(&mut Tuner)) -> Vec<Option<usize>> {
		let raw_len = 64 << 20;
		let compressibility = 0.45;
		Preference::ALL
			.into_iter()
			.map(|preference| {
				let mut tuner = tuner(preference, raw_len);
				prepare(&mut tuner);
				let advice = tuner.advise(raw_len, compressibility, Duration::ZERO);
				let rung = &LADDER[advice.rung];
				let own = Measurement {
					packed_bytes: (raw_len as f64 * rung.size(compressibility)) as u64,
					codec_time: Duration::from_secs_f64(
						raw_len as f64 * rung.encode_seconds(compressibility),
					),
				};
				tuner.unnoticed_trial(&advice, raw_len, own)
			})
			.collect()
	}

	#[test]
	fn a_block_of_short_data_is_tried_with_the_stronger_a_rung_the_longer_the_level_gives_it() {
		let tried = rungs_tried_on_short_data(|_| {});

		assert!(tried.is_sorted(), "{tried:?}");
		assert!(tried[0] < tried[2] && tried[2] < tried[4], "{tried:?}");
	}

	#[test]
	fn a_computer_measured_slower_tries_weaker_rungs_on_short_data() {
		let tried = rungs_tried_on_short_data(|_| {});

		let slower = rungs_tried_on_short_data(|tuner| tuner.learn_pace(3.0));

		assert!(slower.last() < tried.last(), "{tried:?} {slower:?}");
	}

	#[test]
	fn data_that_the_strongest_rung_packs_unnoticed_is_tried_with_it() {
		let mut tuner = tuner(Preference::FAST, 1 << 20);
		let advice = tuner.advise(1 << 20, 0.3, Duration::ZERO);
		let own = Measurement {
			packed_bytes: (1 << 20) / 4,
			codec_time: Duration::from_millis(10),
		};

		let trial = tuner.unnoticed_trial(&advice, 1 << 20, own);

		assert_eq!(trial, Some(Preference::FAST.rungs().len() - 1));
	}

	#[test]
	fn a_block_packed_small_and_quickly_is_tried_with_a_stronger_rung() {
		let mut tuner = tuner(Preference::FAST, SMALL_BLOCK);
		let advice = tuner.advise(SMALL_BLOCK, 0.5, Duration::ZERO);
		let own = Measurement {
			packed_bytes: SMALL_BLOCK / 25,
			codec_time: Duration::from_millis(100),
		};

		let trial = tuner.unnoticed_trial(&advice, SMALL_BLOCK, own);

		assert!(
			trial.is_some_and(|trial| trial > advice.rung),
			"{advice:?} {trial:?}"
		);
	}

	#[test]
	fn a_rung_that_packed_blocks_larger_than_the_rung_advised_is_tried_no_more() {
		let (raw_len, compressibility) = (64 << 20, 0.3);
		let mut tuner = tuner(Preference::NORMAL, 3 << 29);
		let measure = |rung: usize, packed: f64| Measurement {
			packed_bytes: (packed * raw_len as f64) as u64,
			codec_time: Duration::from_secs_f64(
				LADDER[rung].encode_seconds(compressibility) * raw_len as f64,
			),
		};

		let tried: Vec<Option<usize>> = (0..8)
			.map(|_| {
				let mut advice = tuner.advise(raw_len, compressibility, Duration::ZERO);
				let packed = LADDER[advice.rung].size(compressibility);
				let own = measure(advice.rung, packed);
				advice.trial = tuner.unnoticed_trial(&advice, raw_len, own);
				let report = BlockReport {
					bytes: raw_len,
					coded_bytes: raw_len,
					packed_bytes: own.packed_bytes,
					codec_time: own.codec_time,
					..BlockReport::default()
				};
				let larger = advice.trial.map(|trial| measure(trial, 1.2 * packed));
				tuner.record(advice, own, larger, &report);
				advice.trial
			})
			.collect();

		assert_ne!(tried.first(), tried.last(), "{tried:?}");
	}

	#[test]
	fn a_block_that_took_the_unnoticed_seconds_is_tried_with_no_other_rung() {
		let mut tuner = tuner(Preference::FAST, SMALL_BLOCK);
		let advice = tuner.advise(SMALL_BLOCK, 0.5, Duration::ZERO);
		let own = Measurement {
			packed_bytes: SMALL_BLOCK / 25,
			codec_time: Duration::from_secs_f64(UNNOTICED_SECONDS),
		};

		let trial = tuner.unnoticed_trial(&advice, SMALL_BLOCK, own);

		assert_eq!(trial, None);
	}

	/// The rung that the normal preference tries on a block compressing to 0.3, of
	/// data of `total` bytes, once the rung advised packed it `slowness` times
	/// slower than the ladder says, past the seconds no one notices.
	fn rung_tried_after_a_slow_one(raw_len: u64, total: u64, slowness: f64) -> Option<usize> {
		let mut tuner = tuner(Preference::NORMAL, total);
		let advice = tuner.advise(raw_len, 0.3, Duration::ZERO);
		let rung = &LADDER[advice.rung];
		let seconds = slowness * raw_len as f64 * rung.encode_seconds(0.3);
		assert!(seconds > raw_len as f64 * tuner.unnoticed(raw_len as f64));
		let own = Measurement {
			packed_bytes: (raw_len as f64 * rung.size(0.3)) as u64,
			codec_time: Duration::from_secs_f64(seconds),
		};
		tuner.unnoticed_trial(&advice, raw_len, own)
	}

	/// The seconds of a thread no one notices that `preference` on `threads` gives a
	/// byte of a block of long data.
	fn unnoticed_on(preference: Preference, threads: usize) -> f64 {
		Tuner::new(preference, threads, 3 << 30, None).unnoticed((64 << 20) as f64)
	}

	#[test]
	fn fewer_threads_get_the_unnoticed_seconds_of_more() {
		let (fewer, more) = (
			unnoticed_on(Preference::NORMAL, 4),
			unnoticed_on(Preference::NORMAL, 24),
		);

		assert!((fewer / more - 1.0).abs() < 1e-9, "{fewer} {more}");
	}

	#[test]
	fn the_fast_preference_gets_fewer_unnoticed_seconds_on_fewer_threads() {
		assert!(unnoticed_on(Preference::FAST, 4) < unnoticed_on(Preference::FAST, 24));
	}

	#[test]
	fn a_block_sounded_slower_than_expected_is_still_tried_with_a_stronger_rung() {
		let trial = rung_tried_after_a_slow_one(64 << 20, 9 << 29, 1.5);

		assert!(trial > Some(SOUNDING_RUNG), "{trial:?}");
	}

	#[test]
	fn a_block_given_its_rung_by_what_was_learned_is_compressed_once() {
		let trial = rung_tried_after_a_slow_one(BLOCK as u64, ENDLESS, 1.0);

		assert_eq!(trial, None);
	}

	#[test]
	fn the_strongest_preference_alone_takes_the_strongest_lzma2() {
		let strongest = CodecSetting::Lzma2(Lzma2Level::Maximum);
		for compressibility in [0.2, 0.3, 0.5] {
			let settings = Preference::ALL
				.map(|preference| LADDER[first_rung(preference, compressibility)].setting);

			assert_eq!(settings[4], strongest, "{compressibility}");
			assert!(!settings[..4].contains(&strongest), "{settings:?}");
		}
	}

	#[test]
	fn a_block_that_the_first_rung_hardly_compressed_is_tried_with_no_other() {
		let mut tuner = tuner(Preference::STRONG, SMALL_BLOCK);
		let advice = tuner.advise(SMALL_BLOCK, 0.5, Duration::ZERO);
		let trial_once_packed_to = |share: f64| {
			let own = Measurement {
				packed_bytes: (SMALL_BLOCK as f64 * share) as u64,
				codec_time: Duration::from_millis(100),
			};
			tuner.unnoticed_trial(&advice, SMALL_BLOCK, own)
		};

		assert!(trial_once_packed_to(0.55).is_some());
		assert_eq!(trial_once_packed_to(0.65), None);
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
		Learning::new(SIZE_DEVIATION, vec![false; 2])
	}

	fn learn_steps(learning: &mut Learning, first: usize, second: usize, ratio: f64) {
		for _ in 0..10_000 {
			learning.learn_steps(first, second, ratio);
		}
	}

	#[test]
	fn a_pair_of_neighbours_carries_what_one_showed_over_to_the_other() {
		let mut learning = learning();
		learning.learn(0, 0.8);

		learn_steps(&mut learning, 0, 1, 0.5);

		assert!((learning.ratio(1, || 0.0) - 0.4).abs() < 1e-3);
	}

	#[test]
	fn a_pair_further_apart_carries_what_one_showed_over_to_the_other() {
		let mut learning = learning();
		learning.learn(0, 0.8);

		learn_steps(&mut learning, 0, 2, 0.25);

		assert!((learning.ratio(2, || 0.0) - 0.2).abs() < 1e-3);
	}

	#[test]
	fn rungs_beyond_the_pairs_measured_keep_the_steps_of_the_ladder() {
		let mut learning = learning();
		learning.learn(0, 0.8);

		learn_steps(&mut learning, 1, 0, 2.0);

		assert!((learning.ratio(2, || 0.0) - 0.4).abs() < 1e-3);
	}

	#[test]
	fn what_is_expected_moves_smoothly_as_the_blocks_shift_to_another_rung() {
		let mut learning = learning();
		for (rung, blocks) in [(0, 4), (1, 3)] {
			for _ in 0..blocks {
				learning.learn(rung, 0.5_f64.powi(rung as i32));
			}
		}
		let before = learning.ratio(0, || 0.0);

		for _ in 0..2 {
			learning.learn(1, 0.5);
		}

		assert!(learning.ratio(0, || 0.0) / before > 0.9);
	}

	#[test]
	fn pairs_that_scatter_weigh_less_against_the_ladder() {
		let mean_of = |values: [f64; 4]| {
			let mut mean = Mean::default();
			values.into_iter().for_each(|value| mean.add(value));
			mean
		};
		let steady = mean_of([-0.5; 4]);
		let scattered = mean_of([-1.0, 0.0, -1.0, 0.0]);

		let drawn = [steady, scattered].map(|mean| mean.drawn_toward(0.0, SIZE_DEVIATION));

		assert!(drawn[0] < drawn[1], "{drawn:?}");
	}

	/// What the class at 4 expects of a step where `pairs` of the class at `place`
	/// halved the size and the others showed nothing.
	fn step_beside_halving_at(place: usize, pairs: u32) -> f64 {
		let mut steps = vec![Mean::default(); CLASS_COUNT];
		for _ in 0..pairs {
			steps[place].add(surprise(0.5));
		}
		neighbours_level(4, &steps, 0.0)
	}

	#[test]
	fn a_class_without_pairs_leans_toward_the_step_its_neighbour_showed() {
		let step = step_beside_halving_at(5, 100);

		assert!(step < 0.2 * surprise(0.5), "{step}");
		assert!(step > surprise(0.5), "{step}");
	}

	#[test]
	fn a_class_far_away_in_compressibility_tells_little_of_a_step() {
		let near = step_beside_halving_at(5, 100);
		let far = step_beside_halving_at(9, 100);

		assert!(far > 0.2 * near, "{near} {far}");
	}

	#[test]
	fn the_pairs_of_a_class_are_not_what_the_others_showed_it() {
		assert_eq!(step_beside_halving_at(4, 100), 0.0);
	}

	#[test]
	fn a_class_without_pairs_takes_the_steps_the_others_showed_it() {
		let mut class = learning();
		class.learn(0, 0.8);

		class.priors[0] = surprise(0.5);

		assert!((class.ratio(1, || 0.0) - 0.4).abs() < 1e-9);
	}

	#[test]
	fn a_class_that_showed_nothing_takes_what_the_others_showed() {
		assert!((learning().ratio(1, || surprise(2.0)) - 2.0).abs() < 1e-9);
	}

	/// A rung that took a quarter of the time expected, below a blind step.
	fn learning_below_a_blind_step() -> Learning {
		let mut learning = Learning::new(TIME_DEVIATION, vec![true]);
		learning.learn(0, 0.25);
		learning
	}

	#[test]
	fn a_rung_tells_nothing_of_the_rung_across_a_blind_step() {
		let learning = learning_below_a_blind_step();

		assert!((learning.ratio(1, || 0.0) - 1.0).abs() < 1e-9);
	}

	#[test]
	fn a_rung_tells_of_the_rung_across_a_blind_step_once_a_pair_measured_it() {
		let mut learning = learning_below_a_blind_step();
		learning.learn_steps(0, 1, 1.0);

		assert!(learning.ratio(1, || 0.0) < 0.75);
	}

	#[test]
	fn one_block_moves_what_is_expected_at_most_by_the_largest_surprise() {
		let mut learning = learning();

		learning.learn(0, 1000.0);

		assert!((learning.ratio(0, || 0.0) - LARGEST_SURPRISE).abs() < 1e-9);
	}
}

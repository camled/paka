//! The automatic choice of the setting each block is compressed with.

use std::fmt;
use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;

use crate::codec::CodecSetting;
use crate::disk_gauge::DiskSpeed;
use crate::error::Error;
use crate::probe::Probe;
use crate::progress::{BlockReport, Progress};
use crate::tuner::{Advice, Headway, Measurement, Tuner};

const POISONED: &str = "a packing thread panicked while holding the tuner";

/// How the automatic choice weighs the time packing takes against the size of the
/// archive: the two in between are even steps from the fast choice to the strong
/// one on any kind of data, which no price of a second gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
	/// A second of packing has to save 300 MB.
	Fast,
	/// Saves a third of what the strong choice saves over the fast one, in the
	/// least time that takes.
	Normal,
	/// Saves two thirds of what the strong choice saves over the fast one, in the
	/// least time that takes.
	Good,
	/// A second of packing has to save 1.5 MB. Past it a second saves too little on
	/// any kind of data to be worth it; the smallest archive at any cost of time is
	/// what the fixed settings are for.
	Strong,
}

impl Preference {
	/// Every preference, from fastest to strongest.
	pub const ALL: [Preference; 4] = [
		Preference::Fast,
		Preference::Normal,
		Preference::Good,
		Preference::Strong,
	];

	/// The name a preference goes by on the command line.
	pub fn name(&self) -> &'static str {
		match self {
			Preference::Fast => "fast",
			Preference::Normal => "normal",
			Preference::Good => "good",
			Preference::Strong => "strong",
		}
	}

	/// The share of what the strong choice saves over the fast one that the
	/// preference goes for.
	pub(crate) fn gain_share(&self) -> f64 {
		match self {
			Preference::Fast => 0.0,
			Preference::Normal => 1.0 / 3.0,
			Preference::Good => 2.0 / 3.0,
			Preference::Strong => 1.0,
		}
	}

	/// How many blocks each thread gets about, so that the threads finish
	/// together: fewer for the stronger preferences, whose larger blocks save more
	/// than the threads finishing apart costs them.
	pub(crate) fn blocks_per_thread(&self) -> u64 {
		match self {
			Preference::Fast => 4,
			Preference::Normal => 3,
			Preference::Good | Preference::Strong => 2,
		}
	}

	/// The largest block of the preference. The stronger ones pack mostly with
	/// LZMA2, which finds no more in a block past twice its dictionary, while fewer
	/// blocks leave threads idle at the end.
	pub(crate) fn largest_block(&self) -> usize {
		match self {
			Preference::Fast | Preference::Normal => 256 << 20,
			Preference::Good | Preference::Strong => 128 << 20,
		}
	}
}

impl fmt::Display for Preference {
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		formatter.write_str(self.name())
	}
}

impl FromStr for Preference {
	type Err = Error;

	/// Reads the [`Preference::name`] of a preference.
	fn from_str(text: &str) -> Result<Self, Error> {
		Preference::ALL
			.into_iter()
			.find(|preference| preference.name() == text)
			.ok_or_else(|| {
				Error::argument(format!(
					"Unknown preference: {text}; expected fast, normal, good or strong"
				))
			})
	}
}

/// What sets the codec of each block.
#[derive(Debug)]
pub(crate) enum Policy {
	/// The same setting for every block.
	Fixed(CodecSetting),
	/// The setting the tuner picks from the probe of each block and from what it
	/// learned of blocks alike.
	Auto(Box<Mutex<Tuner>>),
}

/// The setting of a block, and what the policy needs to learn from it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Choice {
	pub setting: CodecSetting,
	/// Another setting to compress the block with as well, to learn how the two
	/// compare; the smaller result is kept.
	pub trial: Option<CodecSetting>,
	advice: Option<Advice>,
}

impl Choice {
	/// Whether the block hardly compresses, as the probe found.
	pub fn is_incompressible(&self) -> bool {
		self.advice.is_some_and(|advice| advice.is_incompressible())
	}

	/// Whether blocks alike moved to the setting of this one with it.
	pub fn moved(&self) -> bool {
		self.advice.is_some_and(|advice| advice.moved)
	}
}

impl Policy {
	/// Picks the setting of a block; the probe measures it if the policy needs that.
	pub fn choose(
		&self,
		raw: &[u8],
		probe: &mut Probe,
		read_end: Duration,
	) -> Result<Choice, Error> {
		Ok(match self {
			Policy::Fixed(setting) => Choice {
				setting: *setting,
				trial: None,
				advice: None,
			},
			Policy::Auto(tuner) => {
				let compressibility = probe.compressibility(raw)?;
				let mut tuner = tuner.lock().expect(POISONED);
				let advice = tuner.advise(raw.len() as u64, compressibility, read_end);
				Choice {
					setting: tuner.setting(advice.rung),
					trial: advice.trial.map(|rung| tuner.setting(rung)),
					advice: Some(advice),
				}
			}
		})
	}

	/// Learns from the `headway` of compressing a block of `raw_len` bytes, and
	/// moves the block to a faster setting, to be compressed again, once it would
	/// hold packing up.
	pub fn learn_headway(&self, choice: &mut Choice, raw_len: u64, headway: Headway) {
		if let (Policy::Auto(tuner), Some(advice)) = (self, choice.advice.as_mut()) {
			let mut tuner = tuner.lock().expect(POISONED);
			tuner.learn_headway(advice, raw_len, headway);
			choice.setting = tuner.setting(advice.rung);
		}
	}

	/// Adds a trial of a stronger setting to a block of `raw_len` bytes that the
	/// setting chosen compressed as `own`, where the two fit in the seconds no one
	/// notices.
	pub fn add_unnoticed_trial(&self, choice: &mut Choice, raw_len: u64, own: Measurement) {
		if let (Policy::Auto(tuner), Some(advice)) = (self, choice.advice.as_mut())
			&& advice.trial.is_none()
		{
			let tuner = tuner.lock().expect(POISONED);
			advice.trial = tuner.unnoticed_trial(advice, raw_len, own);
			choice.trial = advice.trial.map(|rung| tuner.setting(rung));
		}
	}

	/// Learns what the disks gave when measured; tells `progress` what the
	/// price of the codec's time comes from.
	pub fn learn_disk(&self, disk: DiskSpeed, progress: &Progress) {
		if let Policy::Auto(tuner) = self {
			let mut tuner = tuner.lock().expect(POISONED);
			tuner.learn_disk(disk);
			progress.tune(tuner.tuning());
		}
	}

	/// Learns how long compressing takes on this computer now over what the
	/// ladder expects, as measured.
	pub fn learn_pace(&self, pace: f64) {
		if let Policy::Auto(tuner) = self {
			tuner.lock().expect(POISONED).learn_pace(pace);
		}
	}

	/// Expects up to `bytes` of the files to be found copies of others, and left
	/// out of what is to be packed.
	pub fn expect_copies(&self, bytes: u64) {
		if let Policy::Auto(tuner) = self {
			tuner.lock().expect(POISONED).expect_copies(bytes);
		}
	}

	/// Takes the `copies` found among `compared` bytes of the copies expected out
	/// of what is to be packed.
	pub fn settle_copies(&self, compared: u64, copies: u64) {
		if let Policy::Auto(tuner) = self {
			tuner
				.lock()
				.expect(POISONED)
				.settle_copies(compared, copies);
		}
	}

	/// Whether the policy learns from the speed of the disks.
	pub fn learns_disk(&self) -> bool {
		matches!(self, Policy::Auto(_))
	}

	/// Learns from what the setting chosen, and the trial if any, made of a block,
	/// and from the report of packing it; tells `progress` when the price of the
	/// codec's time comes from something else since.
	pub fn record(
		&self,
		choice: Choice,
		own: Measurement,
		trial: Option<Measurement>,
		report: &BlockReport,
		progress: &Progress,
	) {
		if let (Policy::Auto(tuner), Some(advice)) = (self, choice.advice) {
			let mut tuner = tuner.lock().expect(POISONED);
			let before = tuner.tuning();
			tuner.record(advice, own, trial, report);
			let after = tuner.tuning();
			// Most blocks leave the tuning as it was; telling only of a change keeps
			// the lock of the progress off the way of every block.
			if after != before {
				progress.tune(after);
			}
		}
	}
}

/// What compressing a block with a rung is expected to give, per byte of the block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Estimate {
	/// The compressed size relative to the raw one.
	pub size: f64,
	/// The seconds packing and extracting take, with every thread busy.
	pub seconds: f64,
}

impl Estimate {
	/// What the estimate is worth at `rate`, per byte of the block: the bytes it
	/// saves, less the bytes the time it takes is worth.
	pub fn worth(&self, rate: f64) -> f64 {
		(1.0 - self.size) - rate * self.seconds
	}
}

/// The estimate worth most at `rate`; of equal ones, the first.
pub(crate) fn choose(estimates: impl IntoIterator<Item = Estimate>, rate: f64) -> usize {
	estimates
		.into_iter()
		.map(|estimate| estimate.worth(rate))
		.enumerate()
		.fold((0, f64::NEG_INFINITY), |best, (index, worth)| {
			if worth > best.1 { (index, worth) } else { best }
		})
		.0
}

#[cfg(test)]
mod tests {
	use super::*;

	const FAST: Estimate = Estimate {
		size: 0.5,
		seconds: 1e-9,
	};
	const STRONG: Estimate = Estimate {
		size: 0.3,
		seconds: 1e-7,
	};

	#[test]
	fn a_high_rate_takes_the_fast_estimate() {
		assert_eq!(choose([FAST, STRONG], 1e7), 0);
	}

	#[test]
	fn a_low_rate_takes_the_strong_estimate() {
		assert_eq!(choose([FAST, STRONG], 1e5), 1);
	}

	#[test]
	fn of_equal_estimates_the_first_is_taken() {
		assert_eq!(choose([FAST, FAST], 1e6), 0);
	}

	#[test]
	fn a_stronger_preference_never_gives_a_thread_more_blocks() {
		let blocks = Preference::ALL.map(|preference| preference.blocks_per_thread());

		assert!(
			blocks.is_sorted_by(|faster, stronger| faster >= stronger),
			"{blocks:?}"
		);
	}

	#[test]
	fn a_preference_is_read_by_its_name() {
		for preference in Preference::ALL {
			assert_eq!(preference.name().parse::<Preference>().unwrap(), preference);
		}
		assert!("slow".parse::<Preference>().is_err());
	}
}

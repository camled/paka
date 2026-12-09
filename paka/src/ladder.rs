//! The settings the automatic choice picks from, with what they are expected to
//! give.

use crate::codec::{CodecSetting, Lzma2Level};

const MIB: f64 = (1 << 20) as f64;
/// What the probe finds on the data that the encode speeds of the rungs are given for.
const MEASURED_COMPRESSIBILITY: f64 = 0.3336;
/// Below this, what the probe measures tells nothing more: data made of long
/// repeats takes the codec the time of reading it, and leaves next to nothing.
const LOWEST_COMPRESSIBILITY: f64 = 0.05;

/// A setting the automatic choice may take, with what it gives, measured on a
/// processor of 12 cores and 24 threads, with every thread busy, and fitted to what
/// the probe found on each block. Four kinds of data weigh alike in the fit: two
/// databases, the folders of software projects with what their builds made, and a
/// mix of programs, source code and packed files.
#[derive(Debug)]
pub(crate) struct Rung {
	pub setting: CodecSetting,
	/// The size relative to the raw one of a block the probe found to compress to
	/// `c` is `c` to the power of this plus `size_curvature` times the logarithm
	/// of `c`: the stronger the rung, the more it gains on data that compresses well.
	pub size_exponent: f64,
	pub size_curvature: f64,
	/// The bytes a second one thread compresses on data the probe found to compress
	/// to [`MEASURED_COMPRESSIBILITY`].
	pub encode_speed: f64,
	/// The time grows with what the probe found to this power.
	pub time_exponent: f64,
	/// The bytes a second one thread decompresses.
	pub decode_speed: f64,
}

/// The rungs, from the fastest to the strongest: each one compresses better than
/// the one before, and more slowly. No Zstandard level 1: at most a quarter faster
/// than level 3, which packs 3 to 4 points of the data smaller, and the disks hold
/// packing up at that speed anyway.
pub(crate) const LADDER: [Rung; 6] = [
	Rung {
		setting: CodecSetting::Zstd {
			level: 3,
			long: false,
		},
		size_exponent: 1.203,
		size_curvature: -0.161,
		encode_speed: 440.5 * MIB,
		time_exponent: 0.96,
		decode_speed: 915.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Zstd {
			level: 5,
			long: true,
		},
		size_exponent: 1.338,
		size_curvature: -0.159,
		encode_speed: 154.4 * MIB,
		time_exponent: 0.69,
		decode_speed: 771.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Zstd {
			level: 9,
			long: true,
		},
		size_exponent: 1.483,
		size_curvature: -0.11,
		encode_speed: 54.8 * MIB,
		time_exponent: 0.92,
		decode_speed: 845.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Normal),
		size_exponent: 1.923,
		size_curvature: 0.094,
		encode_speed: 11.1 * MIB,
		time_exponent: 1.6,
		decode_speed: 246.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Strong),
		size_exponent: 1.934,
		size_curvature: 0.064,
		encode_speed: 5.5 * MIB,
		time_exponent: 1.02,
		decode_speed: 261.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Maximum),
		// Measured on a quarter of the blocks: fitted as a share of the rung below.
		size_exponent: 1.971,
		size_curvature: 0.064,
		encode_speed: 5.28 * MIB,
		time_exponent: 1.02,
		decode_speed: 253.0 * MIB,
	},
];

impl Rung {
	/// The size relative to the raw one of a block that the probe found to compress
	/// to `compressibility`.
	pub fn size(&self, compressibility: f64) -> f64 {
		let logarithm = compressibility.clamp(LOWEST_COMPRESSIBILITY, 1.0).ln();
		(logarithm * (self.size_exponent + self.size_curvature * logarithm)).exp()
	}

	/// The seconds one thread takes to compress a byte of a block that the probe
	/// found to compress to `compressibility`: the time goes mostly into what is
	/// left after the matches.
	pub fn encode_seconds(&self, compressibility: f64) -> f64 {
		let relative = compressibility.max(LOWEST_COMPRESSIBILITY) / MEASURED_COMPRESSIBILITY;
		relative.powf(self.time_exponent) / self.encode_speed
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// What the probe finds on the data the rungs were measured on.
	const MEASURED_RANGE: [f64; 5] = [0.15, 0.25, 0.35, 0.5, 0.7];

	#[test]
	fn data_that_compresses_worse_takes_longer_to_compress() {
		for rung in &LADDER {
			assert!(
				rung.encode_seconds(0.5) > rung.encode_seconds(0.2),
				"{rung:?}"
			);
		}
	}

	#[test]
	fn data_that_does_not_compress_is_expected_to_stay_as_large() {
		assert!(LADDER.iter().all(|rung| rung.size(1.0) == 1.0));
	}

	#[test]
	fn no_rung_is_expected_to_compress_below_nothing() {
		assert!(LADDER.iter().all(|rung| rung.size(0.0) > 0.0));
	}

	#[test]
	fn each_rung_compresses_better_and_more_slowly_than_the_one_before() {
		for pair in LADDER.windows(2) {
			for compressibility in MEASURED_RANGE {
				assert!(
					pair[1].size(compressibility) < pair[0].size(compressibility),
					"{compressibility}: {pair:?}"
				);
				assert!(
					pair[1].encode_seconds(compressibility)
						> pair[0].encode_seconds(compressibility),
					"{compressibility}: {pair:?}"
				);
			}
		}
	}
}

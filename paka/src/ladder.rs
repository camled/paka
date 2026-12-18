//! The settings the automatic choice picks from, with what they are expected to
//! give.

use crate::codec::{CodecSetting, Lzma2Level};

const MIB: f64 = (1 << 20) as f64;
/// What the probe finds on the data that the encode speeds of the rungs are given for.
const MEASURED_COMPRESSIBILITY: f64 = 0.3336;
/// Below this, what the probe measures tells nothing more: data made of long
/// repeats takes the codec the time of reading it, and leaves next to nothing.
const LOWEST_COMPRESSIBILITY: f64 = 0.05;
/// Above this, the time of a rung goes straight to what it takes on data that
/// does not compress: Zstandard gives up on such data and gets faster, where the
/// power measured below would have it ever slower.
const TURNING_COMPRESSIBILITY: f64 = 0.6;

/// A setting the automatic choice may take, with what it gives, measured on a
/// processor of 24 cores, with every thread busy, in blocks of 128 MiB, and
/// fitted to what the probe found on each block. Four kinds of data weigh alike
/// in the fit: two databases, the folders of software projects with what their
/// builds made, and a mix of programs, source code and packed files.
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
	/// The time grows with what the probe found to this power, up to
	/// [`TURNING_COMPRESSIBILITY`].
	pub time_exponent: f64,
	/// The bytes a second one thread compresses on data that does not compress.
	pub incompressible_speed: f64,
	/// The bytes a second one thread decompresses.
	pub decode_speed: f64,
}

/// The rungs, from the fastest to the strongest: each one compresses better than
/// the one before, and more slowly. No Zstandard level 3: twice as fast as level 5,
/// which is a few seconds where the disks are fast and nothing where they hold
/// packing up, for an archive 3% larger. The figures of the last rung come from those
/// of the one before, and from how much smaller and slower it packed six sets of
/// data; those of LZMA2 fast likewise from those it had with a hash chain of 3
/// bytes, and keep it above normal; those of the others were measured block by block.
pub(crate) const LADDER: [Rung; 6] = [
	Rung {
		setting: CodecSetting::Zstd { level: 5 },
		size_exponent: 1.243,
		size_curvature: -0.226,
		encode_speed: 136.6 * MIB,
		time_exponent: 0.71,
		incompressible_speed: 268.0 * MIB,
		decode_speed: 771.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Zstd { level: 9 },
		size_exponent: 1.366,
		size_curvature: -0.191,
		encode_speed: 47.5 * MIB,
		time_exponent: 0.8,
		incompressible_speed: 141.0 * MIB,
		decode_speed: 845.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Fast),
		size_exponent: 1.795,
		size_curvature: 0.027,
		encode_speed: 16.2 * MIB,
		time_exponent: 1.59,
		incompressible_speed: 3.5 * MIB,
		decode_speed: 229.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Normal),
		size_exponent: 1.835,
		size_curvature: 0.032,
		encode_speed: 10.0 * MIB,
		time_exponent: 1.63,
		incompressible_speed: 2.2 * MIB,
		decode_speed: 246.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Strong),
		size_exponent: 1.85,
		size_curvature: 0.001,
		encode_speed: 4.6 * MIB,
		time_exponent: 1.02,
		incompressible_speed: 2.3 * MIB,
		decode_speed: 261.0 * MIB,
	},
	Rung {
		setting: CodecSetting::Lzma2(Lzma2Level::Maximum),
		size_exponent: 1.868,
		size_curvature: 0.001,
		encode_speed: 4.0 * MIB,
		time_exponent: 1.02,
		incompressible_speed: 2.2 * MIB,
		decode_speed: 262.0 * MIB,
	},
];

impl Rung {
	/// The size relative to the raw one of a block that the probe found to compress
	/// to `compressibility`.
	pub fn size(&self, compressibility: f64) -> f64 {
		let logarithm = compressibility.clamp(LOWEST_COMPRESSIBILITY, 1.0).ln();
		(logarithm * (self.size_exponent + self.size_curvature * logarithm)).exp()
	}

	/// What the probe would find on a block that the rung compresses to `size`
	/// relative to the raw one: the inverse of [`Rung::size`].
	pub fn compressibility(&self, size: f64) -> f64 {
		let logarithm = size.ln();
		let root = (self.size_exponent.powi(2) + 4.0 * self.size_curvature * logarithm)
			.max(0.0)
			.sqrt();
		(2.0 * logarithm / (self.size_exponent + root))
			.exp()
			.clamp(LOWEST_COMPRESSIBILITY, 1.0)
	}

	/// The seconds one thread takes to compress a byte of a block that the probe
	/// found to compress to `compressibility`: the time goes mostly into what is
	/// left after the matches, and past the turn toward what data that does not
	/// compress takes.
	pub fn encode_seconds(&self, compressibility: f64) -> f64 {
		let compressibility = compressibility.clamp(LOWEST_COMPRESSIBILITY, 1.0);
		let measured = compressibility.min(TURNING_COMPRESSIBILITY);
		let seconds =
			(measured / MEASURED_COMPRESSIBILITY).powf(self.time_exponent) / self.encode_speed;
		let past_the_turn =
			(compressibility / measured).ln() / (1.0 / TURNING_COMPRESSIBILITY).ln();
		seconds * (1.0 / self.incompressible_speed / seconds).powf(past_the_turn)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// What the probe finds on the data the rungs were measured on.
	const MEASURED_RANGE: [f64; 5] = [0.15, 0.25, 0.35, 0.5, 0.7];

	#[test]
	fn the_compressibility_of_a_size_is_the_one_that_gives_it() {
		for rung in &LADDER {
			for compressibility in MEASURED_RANGE {
				let found = rung.compressibility(rung.size(compressibility));
				assert!((found - compressibility).abs() < 1e-9, "{rung:?}: {found}");
			}
		}
	}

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
	fn zstandard_takes_data_that_does_not_compress_faster_than_data_that_hardly_does() {
		for rung in &LADDER[..2] {
			assert!(
				rung.encode_seconds(1.0) < rung.encode_seconds(0.8),
				"{rung:?}"
			);
		}
	}

	#[test]
	fn a_rung_takes_data_that_does_not_compress_at_the_speed_measured_on_it() {
		for rung in &LADDER {
			let speed = 1.0 / rung.encode_seconds(1.0);
			assert!(
				(speed / rung.incompressible_speed - 1.0).abs() < 1e-9,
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

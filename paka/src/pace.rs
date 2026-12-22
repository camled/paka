//! Measures how fast this computer compresses right now, before packing: the
//! ladder expects the computer it was measured on with nothing else running, and
//! the first blocks are picked before any of them is compressed.

use std::time::Instant;

use crate::codec::{Encoder, packed_bound};
use crate::ladder::Rung;
use crate::probe::Probe;
use crate::progress::Progress;
use crate::workers;

/// The time `rung` takes over what the ladder expects of it, compressing the
/// `samples` of the files on a thread each, all at once as packing does. None
/// when a sample could not be compressed, as when packing was cancelled.
pub(crate) fn measure(samples: &[Vec<u8>], rung: &Rung, progress: &Progress) -> Option<f64> {
	let timed = workers::run(
		samples.len(),
		"a thread measuring the pace panicked",
		|thread| compress_timed(&samples[thread], rung, progress),
	);
	let (seconds, expected) =
		timed
			.into_iter()
			.try_fold((0.0, 0.0), |(seconds, expected), timed| {
				let (own_seconds, own_expected) = timed?;
				Some((seconds + own_seconds, expected + own_expected))
			})?;
	(expected > 0.0).then(|| seconds / expected)
}

/// The seconds compressing a sample took, and those the ladder expects.
fn compress_timed(raw: &[u8], rung: &Rung, progress: &Progress) -> Option<(f64, f64)> {
	if raw.is_empty() {
		return Some((0.0, 0.0));
	}
	let compressibility = Probe::new().ok()?.compressibility(raw).ok()?;
	let mut encoder = Encoder::new(raw.len(), || progress.is_cancelled()).ok()?;
	let mut packed = vec![0; packed_bound(raw.len())];
	let started = Instant::now();
	encoder.encode(rung.setting, raw, &mut packed).ok()?;
	let expected = raw.len() as f64 * rung.encode_seconds(compressibility);
	Some((started.elapsed().as_secs_f64(), expected))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ladder::LADDER;

	#[test]
	fn the_pace_is_the_time_compressing_the_samples_took_over_what_the_ladder_expects() {
		let samples = vec![b"sample of a file ".repeat(1 << 12); 2];

		let pace = measure(&samples, &LADDER[0], &Progress::new()).unwrap();

		assert!(pace > 0.0 && pace.is_finite(), "{pace}");
	}

	#[test]
	fn samples_with_nothing_read_tell_no_pace() {
		let samples = vec![Vec::new(); 2];

		assert_eq!(measure(&samples, &LADDER[0], &Progress::new()), None);
	}
}

//! A quick measure of how well a block compresses, taken before it is compressed.

use zstd::bulk::Compressor;
use zstd::zstd_safe::compress_bound;

use crate::error::{Error, IoAction};

/// The probe compresses this share of a block: slices spread over all of it.
const PROBED_SHARE: usize = 64;
/// The length of a slice: long enough for the matches of nearby data, short
/// enough for many of them to see all of the block.
const SLICE_LEN: usize = 16 << 10;
/// The fastest level that still finds matches as the stronger codecs do.
const PROBE_LEVEL: i32 = 1;

/// Compresses slices of blocks to tell how well they compress; one per thread.
pub(crate) struct Probe {
	compressor: Compressor<'static>,
	packed: Vec<u8>,
}

impl Probe {
	pub fn new() -> Result<Self, Error> {
		let compressor = Compressor::new(PROBE_LEVEL)
			.map_err(|error| Error::io(IoAction::StartCompressor, error))?;
		Ok(Probe {
			compressor,
			packed: vec![0; compress_bound(SLICE_LEN)],
		})
	}

	/// The size Zstandard at level 1 compresses a few slices spread over the block
	/// to, relative to their own size: near 0 for data that compresses well, near
	/// 1 for data that does not.
	pub fn compressibility(&mut self, raw: &[u8]) -> Result<f64, Error> {
		let mut raw_len = 0;
		let mut packed_len = 0;
		for slice in slices(raw) {
			packed_len += self
				.compressor
				.compress_to_buffer(slice, &mut self.packed)
				.map_err(|error| Error::io(IoAction::Compress, error))?;
			raw_len += slice.len();
		}
		Ok(if raw_len == 0 {
			1.0
		} else {
			packed_len as f64 / raw_len as f64
		})
	}
}

/// The slices of a block the probe compresses, spread evenly from its start to its
/// end; a block too short for more is one slice.
fn slices(raw: &[u8]) -> impl Iterator<Item = &[u8]> {
	let count = (raw.len() / PROBED_SHARE / SLICE_LEN).max(1);
	let len = SLICE_LEN.min(raw.len());
	let last_start = raw.len() - len;
	(0..count).map(move |slice| {
		let start = last_start * slice / (count - 1).max(1);
		&raw[start..start + len]
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Bytes no codec can compress.
	fn noise(len: usize) -> Vec<u8> {
		let mut state = 0x9E37_79B9_7F4A_7C15_u64;
		(0..len)
			.map(|_| {
				state ^= state << 13;
				state ^= state >> 7;
				state ^= state << 17;
				state as u8
			})
			.collect()
	}

	fn compressibility(raw: &[u8]) -> f64 {
		Probe::new().unwrap().compressibility(raw).unwrap()
	}

	#[test]
	fn noise_hardly_compresses() {
		assert!(compressibility(&noise(8 << 20)) > 0.95);
	}

	#[test]
	fn repeated_text_compresses_well() {
		let text = "The quick brown fox jumps over the lazy dog. ".repeat(200_000);
		assert!(compressibility(text.as_bytes()) < 0.05);
	}

	#[test]
	fn slices_of_a_long_block_cover_its_start_and_its_end() {
		let raw: Vec<u8> = (0..4 << 20).map(|byte| byte as u8).collect();
		let slices: Vec<&[u8]> = slices(&raw).collect();
		assert_eq!(slices[0].as_ptr(), raw.as_ptr());
		assert_eq!(
			slices[slices.len() - 1].as_ptr_range().end,
			raw.as_ptr_range().end
		);
	}

	#[test]
	fn the_probe_takes_a_share_of_a_long_block() {
		let raw = vec![0; 64 << 20];
		let probed: usize = slices(&raw).map(<[u8]>::len).sum();
		assert_eq!(probed, raw.len() / PROBED_SHARE);
	}

	#[test]
	fn a_short_block_is_probed_whole() {
		let raw = noise(1000);
		let slices: Vec<&[u8]> = slices(&raw).collect();
		assert_eq!(slices, [raw.as_slice()]);
	}

	#[test]
	fn an_empty_block_is_taken_as_not_compressing() {
		assert_eq!(compressibility(&[]), 1.0);
	}
}

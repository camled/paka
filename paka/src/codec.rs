//! The codecs that compress blocks, and the settings they run with.

use std::fmt;
use std::io;
use std::ops::{ControlFlow, RangeInclusive};
use std::str::FromStr;

use liblzma::stream::{Action, Check, Filters, LzmaOptions, MatchFinder, Mode, Status, Stream};
use zstd::bulk::{Compressor, Decompressor};
use zstd::zstd_safe::{CParameter, compress_bound};

use crate::error::{Error, IoAction};
use crate::format::Codec;
use crate::progress::Progress;

/// Zstandard levels: from fastest to strongest.
pub const ZSTD_LEVELS: RangeInclusive<i32> = -7..=22;

/// The smallest window and dictionary a codec is given, as a power of two.
const MIN_WINDOW_LOG: u32 = 12;
const MIB: u32 = 1 << 20;
/// The input LZMA2 is given between checks whether the operation was cancelled.
const LZMA2_STEP: usize = 1 << 20;
/// What a Zstandard compressor takes at most: the match finder of the strongest
/// levels. It keeps no window of its own, as it finds the repeats in the block it
/// is given whole.
const ZSTD_MEMORY: u64 = 96 << 20;
/// The dictionary of LZMA2 at every level: a quarter of it leaves 3% to 5% on
/// source code, and twice as much takes twice the memory for little.
const LZMA2_DICTIONARY: u32 = 64 * MIB;

/// How blocks are compressed: a codec and its parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecSetting {
	/// Zstandard at a level of [`ZSTD_LEVELS`]. Its window spans the whole block,
	/// so that it finds repeats far apart in it.
	Zstd { level: i32 },
	/// LZMA2 in an .xz frame. On data such as database pages it makes archives
	/// half the size Zstandard makes, several times slower; it decompresses at a
	/// fifth of the speed of Zstandard.
	Lzma2(Lzma2Level),
}

/// The settings of LZMA2 worth having, from fastest to strongest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lzma2Level {
	/// Weighs against each other the matches it finds at the first try: on
	/// databases most of what normal gains over Zstandard at level 9, in little
	/// more than half the time.
	Fast,
	/// Looks further for longer matches to weigh.
	Normal,
	/// Searches a binary tree for the longest matches: half as fast again.
	Strong,
	/// The longest matches in a window of 64 MiB: half as fast as strong, for a few
	/// percent.
	Maximum,
}

impl CodecSetting {
	/// The codec the blocks are compressed with.
	pub(crate) fn codec(&self) -> Codec {
		match self {
			CodecSetting::Zstd { .. } => Codec::Zstd,
			CodecSetting::Lzma2(_) => Codec::Lzma2,
		}
	}

	/// The memory a thread keeps from block to block once it compressed with the
	/// setting, roughly.
	pub(crate) fn kept_memory(&self) -> u64 {
		match self {
			CodecSetting::Zstd { .. } => ZSTD_MEMORY,
			CodecSetting::Lzma2(_) => 0,
		}
	}

	/// The memory compressing a block of up to `block_len` bytes takes until the
	/// block is done, roughly.
	pub(crate) fn block_memory(&self, block_len: usize) -> u64 {
		match self {
			CodecSetting::Zstd { .. } => 0,
			CodecSetting::Lzma2(level) => level.memory(block_len),
		}
	}

	pub(crate) fn validate(&self) -> Result<(), Error> {
		match self {
			CodecSetting::Zstd { level, .. } if !ZSTD_LEVELS.contains(level) => {
				Err(Error::argument(format!(
					"The Zstandard level must be between {} and {}",
					ZSTD_LEVELS.start(),
					ZSTD_LEVELS.end()
				)))
			}
			_ => Ok(()),
		}
	}
}

impl Lzma2Level {
	/// Every level, from fastest to strongest.
	pub const ALL: [Lzma2Level; 4] = [
		Lzma2Level::Fast,
		Lzma2Level::Normal,
		Lzma2Level::Strong,
		Lzma2Level::Maximum,
	];

	/// The name a level goes by on the command line.
	pub fn name(&self) -> &'static str {
		match self {
			Lzma2Level::Fast => "fast",
			Lzma2Level::Normal => "normal",
			Lzma2Level::Strong => "strong",
			Lzma2Level::Maximum => "max",
		}
	}

	/// The options of the encoder for a block of `block_len` bytes: its dictionary
	/// spans no more than the block.
	fn options(&self, block_len: usize) -> LzmaOptions {
		let parameters = self.parameters();
		let mut options = LzmaOptions::new_preset(6).expect("preset 6 exists");
		options
			.mode(parameters.mode)
			.match_finder(parameters.finder)
			.dict_size(LZMA2_DICTIONARY.min(window_len(block_len)))
			.nice_len(parameters.nice_len)
			.depth(parameters.depth);
		options
	}

	/// What the encoder takes, after the table of the documentation of xz: hash
	/// chains about 8 times the dictionary, binary trees about 12 times.
	fn memory(&self, block_len: usize) -> u64 {
		let parameters = self.parameters();
		let dictionary = u64::from(LZMA2_DICTIONARY.min(window_len(block_len)));
		match parameters.finder {
			MatchFinder::BinaryTree2 | MatchFinder::BinaryTree3 | MatchFinder::BinaryTree4 => {
				12 * dictionary
			}
			MatchFinder::HashChain3 | MatchFinder::HashChain4 => 8 * dictionary,
		}
	}

	fn parameters(&self) -> LzmaParameters {
		match self {
			Lzma2Level::Fast => LzmaParameters {
				mode: Mode::Normal,
				finder: MatchFinder::HashChain3,
				nice_len: 16,
				depth: 1,
			},
			Lzma2Level::Normal => LzmaParameters {
				mode: Mode::Normal,
				finder: MatchFinder::HashChain4,
				nice_len: 32,
				depth: 4,
			},
			Lzma2Level::Strong => LzmaParameters {
				mode: Mode::Normal,
				finder: MatchFinder::BinaryTree4,
				nice_len: 32,
				depth: 0,
			},
			Lzma2Level::Maximum => LzmaParameters {
				mode: Mode::Normal,
				finder: MatchFinder::BinaryTree4,
				nice_len: 64,
				depth: 0,
			},
		}
	}
}

impl fmt::Display for CodecSetting {
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		match self {
			CodecSetting::Zstd { level } => write!(formatter, "ZSTD {level}"),
			CodecSetting::Lzma2(level) => write!(formatter, "LZMA2 {}", level.name()),
		}
	}
}

impl FromStr for Lzma2Level {
	type Err = Error;

	/// Reads the [`Lzma2Level::name`] of a level.
	fn from_str(text: &str) -> Result<Self, Error> {
		Lzma2Level::ALL
			.into_iter()
			.find(|level| level.name() == text)
			.ok_or_else(|| {
				Error::argument(format!(
					"Unknown LZMA2 level: {text}; expected fast, normal, strong or max"
				))
			})
	}
}

/// The parameters of LZMA2 that the levels set; the rest are those of preset 6.
struct LzmaParameters {
	mode: Mode,
	finder: MatchFinder,
	nice_len: u32,
	/// How far the match finder searches; 0 lets the encoder choose.
	depth: u32,
}

/// The smallest power of two that holds a block, which serves as its window.
fn window_len(block_len: usize) -> u32 {
	let len = u32::try_from(block_len.next_power_of_two()).unwrap_or(u32::MAX);
	len.max(1 << MIN_WINDOW_LOG)
}

/// The room the compressed form of a block of `block_len` bytes may take, whatever
/// the codec.
pub(crate) fn packed_bound(block_len: usize) -> usize {
	// SAFETY: the function only computes a number.
	let lzma = unsafe { liblzma_sys::lzma_stream_buffer_bound(block_len) };
	compress_bound(block_len).max(lzma)
}

/// Compresses blocks on one thread, reusing what it can from block to block.
pub(crate) struct Encoder<'a> {
	zstd: Compressor<'static>,
	/// The operation whose cancellation stops a block midway.
	progress: &'a Progress,
}

impl<'a> Encoder<'a> {
	/// An encoder of blocks of up to `largest_block` bytes for the operation of
	/// `progress`.
	pub fn new(largest_block: usize, progress: &'a Progress) -> Result<Self, Error> {
		let mut zstd = Compressor::new(0).map_err(cannot_start)?;
		// The frames carry a checksum, verified on decompression.
		zstd.set_parameter(CParameter::ChecksumFlag(true))
			.map_err(cannot_start)?;
		// The window spans the largest block, and repeats are looked for all over it.
		let window_log = window_len(largest_block).trailing_zeros();
		zstd.set_parameter(CParameter::WindowLog(window_log))
			.map_err(cannot_start)?;
		zstd.set_parameter(CParameter::EnableLongDistanceMatching(true))
			.map_err(cannot_start)?;
		Ok(Encoder { zstd, progress })
	}

	/// Compresses a block into `packed`, which holds [`packed_bound`] bytes of it;
	/// gives the length of the compressed block.
	pub fn encode(
		&mut self,
		setting: CodecSetting,
		raw: &[u8],
		packed: &mut [u8],
	) -> Result<usize, Error> {
		let encoded = self.encode_watched(setting, raw, packed, &mut |_| ControlFlow::Continue(()));
		Ok(encoded?.expect("nothing breaks the compression off"))
	}

	/// Compresses a block as [`Self::encode`] does, telling `watch` how many bytes
	/// are compressed so far where the codec takes the block by steps; gives no
	/// length once `watch` breaks the compression off.
	pub fn encode_watched(
		&mut self,
		setting: CodecSetting,
		raw: &[u8],
		packed: &mut [u8],
		watch: &mut dyn FnMut(usize) -> ControlFlow<()>,
	) -> Result<Option<usize>, Error> {
		match setting {
			CodecSetting::Zstd { level } => self
				.encode_zstd(level, raw, packed)
				.map(Some)
				.map_err(compression_failed),
			CodecSetting::Lzma2(level) => self.encode_lzma2(level, raw, packed, watch),
		}
	}

	fn encode_zstd(&mut self, level: i32, raw: &[u8], packed: &mut [u8]) -> io::Result<usize> {
		self.zstd
			.set_parameter(CParameter::CompressionLevel(level))?;
		self.zstd.compress_to_buffer(raw, packed)
	}

	/// LZMA2 takes seconds over a large block, so it is fed a step at a time, and
	/// stops between steps once the operation is cancelled or `watch` breaks it
	/// off.
	fn encode_lzma2(
		&self,
		level: Lzma2Level,
		raw: &[u8],
		packed: &mut [u8],
		watch: &mut dyn FnMut(usize) -> ControlFlow<()>,
	) -> Result<Option<usize>, Error> {
		let mut filters = Filters::new();
		filters.lzma2(&level.options(raw.len()));
		let mut stream = Stream::new_stream_encoder(&filters, Check::Crc64)
			.map_err(|error| compression_failed(error.into()))?;
		for step_end in (LZMA2_STEP..raw.len()).step_by(LZMA2_STEP) {
			if self.progress.is_cancelled() {
				return Err(Error::Cancelled);
			}
			feed(&mut stream, &raw[..step_end], packed).map_err(compression_failed)?;
			if watch(step_end).is_break() {
				return Ok(None);
			}
		}
		finish(&mut stream, raw, packed)
			.map(Some)
			.map_err(compression_failed)
	}
}

/// Runs a stream over all of `input` into `output` without ending the stream.
fn feed(stream: &mut Stream, input: &[u8], output: &mut [u8]) -> io::Result<()> {
	while (stream.total_in() as usize) < input.len() {
		let consumed = stream.total_in() as usize;
		let produced = stream.total_out() as usize;
		stream.process(&input[consumed..], &mut output[produced..], Action::Run)?;
		if stream.total_in() as usize == consumed && stream.total_out() as usize == produced {
			return Err(stream_does_not_fit());
		}
	}
	Ok(())
}

/// Decompresses blocks on one thread, reusing what it can from block to block.
pub(crate) struct Decoder {
	zstd: Decompressor<'static>,
}

/// The memory decompressing a block of `block_len` bytes of the codec takes beside
/// the block, at most.
pub(crate) fn decoding_memory(codec: Codec, block_len: usize) -> u64 {
	match codec {
		Codec::Zstd => 0,
		Codec::Lzma2 => lzma2_decoder_memory(block_len),
	}
}

/// The dictionary of an .xz frame spans no more than the block.
fn lzma2_decoder_memory(block_len: usize) -> u64 {
	u64::from(window_len(block_len)) + u64::from(MIB)
}

impl Decoder {
	pub fn new() -> Result<Self, Error> {
		let zstd =
			Decompressor::new().map_err(|error| Error::io(IoAction::StartDecompressor, error))?;
		Ok(Decoder { zstd })
	}

	/// Decompresses a block of the codec into `raw`; gives the length of the data.
	pub fn decode(&mut self, codec: Codec, packed: &[u8], raw: &mut [u8]) -> io::Result<usize> {
		match codec {
			Codec::Zstd => self.zstd.decompress_to_buffer(packed, raw),
			Codec::Lzma2 => decode_lzma2(packed, raw),
		}
	}
}

/// Decodes an .xz frame. A frame that asks for more memory than its block needs
/// is refused instead of being given it.
fn decode_lzma2(packed: &[u8], raw: &mut [u8]) -> io::Result<usize> {
	let mut stream = Stream::new_stream_decoder(lzma2_decoder_memory(raw.len()), 0)?;
	finish(&mut stream, packed, raw)
}

/// Runs a stream over all of `input` into `output`; gives the length of the
/// output. The stream must end exactly where the input does.
fn finish(stream: &mut Stream, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
	loop {
		let consumed = stream.total_in() as usize;
		let produced = stream.total_out() as usize;
		let status = stream.process(&input[consumed..], &mut output[produced..], Action::Finish)?;
		let is_stuck =
			stream.total_in() as usize == consumed && stream.total_out() as usize == produced;
		match status {
			Status::StreamEnd if stream.total_in() as usize == input.len() => {
				return Ok(stream.total_out() as usize);
			}
			Status::StreamEnd => {
				return Err(io::Error::other("data follows the end of the stream"));
			}
			_ if is_stuck => return Err(stream_does_not_fit()),
			_ => {}
		}
	}
}

/// The error of a stream that can neither take more input nor give more output.
fn stream_does_not_fit() -> io::Error {
	io::Error::other("the stream does not fit its room")
}

fn cannot_start(error: io::Error) -> Error {
	Error::io(IoAction::StartCompressor, error)
}

fn compression_failed(error: io::Error) -> Error {
	Error::io(IoAction::Compress, error)
}

#[cfg(test)]
mod tests {
	use super::*;

	const LEN: usize = 1 << 20;

	/// Text with repeats near and far, so that every setting compresses it.
	fn sample() -> Vec<u8> {
		(0..LEN as u32)
			.flat_map(|number| format!("{} ", number % 9973).into_bytes())
			.take(LEN)
			.collect()
	}

	fn round_trip(setting: CodecSetting) -> Vec<u8> {
		let raw = sample();
		let mut packed = vec![0; packed_bound(raw.len())];
		let progress = Progress::new();
		let mut encoder = Encoder::new(raw.len(), &progress).unwrap();
		let packed_len = encoder.encode(setting, &raw, &mut packed).unwrap();
		assert!(packed_len < raw.len() / 4, "{setting:?} hardly compresses");
		let mut unpacked = vec![0; raw.len()];
		let unpacked_len = Decoder::new()
			.unwrap()
			.decode(setting.codec(), &packed[..packed_len], &mut unpacked)
			.unwrap();
		unpacked.truncate(unpacked_len);
		unpacked
	}

	#[test]
	fn every_setting_gives_back_the_data_it_compressed() {
		let settings = [
			CodecSetting::Zstd { level: 5 },
			CodecSetting::Lzma2(Lzma2Level::Fast),
			CodecSetting::Lzma2(Lzma2Level::Normal),
			CodecSetting::Lzma2(Lzma2Level::Strong),
			CodecSetting::Lzma2(Lzma2Level::Maximum),
		];
		for setting in settings {
			assert_eq!(round_trip(setting), sample(), "{setting:?}");
		}
	}

	#[test]
	fn an_encoder_switches_between_settings_from_block_to_block() {
		let raw = sample();
		let mut packed = vec![0; packed_bound(raw.len())];
		let progress = Progress::new();
		let mut encoder = Encoder::new(raw.len(), &progress).unwrap();
		let strong = CodecSetting::Zstd { level: 9 };
		let fast = CodecSetting::Zstd { level: 1 };
		let first = encoder.encode(strong, &raw, &mut packed).unwrap();
		encoder
			.encode(CodecSetting::Lzma2(Lzma2Level::Fast), &raw, &mut packed)
			.unwrap();
		encoder.encode(fast, &raw, &mut packed).unwrap();
		assert_eq!(encoder.encode(strong, &raw, &mut packed).unwrap(), first);
	}

	#[test]
	fn a_cancelled_operation_stops_an_lzma2_block_midway() {
		let raw = sample().repeat(2);
		let mut packed = vec![0; packed_bound(raw.len())];
		let progress = Progress::new();
		progress.cancel();
		let encoded = Encoder::new(raw.len(), &progress).unwrap().encode(
			CodecSetting::Lzma2(Lzma2Level::Fast),
			&raw,
			&mut packed,
		);
		assert!(matches!(encoded, Err(Error::Cancelled)));
	}

	#[test]
	fn watched_compression_tells_how_far_an_lzma2_block_got_until_broken_off() {
		let raw: Vec<u8> = sample().repeat(3);
		let mut packed = vec![0; packed_bound(raw.len())];
		let progress = Progress::new();
		let mut told = Vec::new();

		let encoded = Encoder::new(raw.len(), &progress)
			.unwrap()
			.encode_watched(
				CodecSetting::Lzma2(Lzma2Level::Fast),
				&raw,
				&mut packed,
				&mut |compressed| {
					told.push(compressed);
					ControlFlow::Break(())
				},
			)
			.unwrap();

		assert_eq!((encoded, told), (None, vec![LZMA2_STEP]));
	}

	#[test]
	fn a_damaged_lzma2_block_is_refused() {
		let raw = sample();
		let mut packed = vec![0; packed_bound(raw.len())];
		let setting = CodecSetting::Lzma2(Lzma2Level::Fast);
		let len = Encoder::new(raw.len(), &Progress::new())
			.unwrap()
			.encode(setting, &raw, &mut packed)
			.unwrap();
		packed[len / 2] ^= 0x55;
		let mut unpacked = vec![0; raw.len()];
		let decoded = Decoder::new()
			.unwrap()
			.decode(Codec::Lzma2, &packed[..len], &mut unpacked);
		assert_ne!(decoded.ok(), Some(raw.len()));
	}

	#[test]
	fn an_lzma2_block_asking_for_a_dictionary_larger_than_itself_is_refused() {
		let raw = &sample()[..4096];
		let mut options = LzmaOptions::new_preset(6).unwrap();
		options.dict_size(64 << 20);
		let mut filters = Filters::new();
		filters.lzma2(&options);
		let mut stream = Stream::new_stream_encoder(&filters, Check::Crc64).unwrap();
		let mut packed = vec![0; packed_bound(raw.len())];
		let len = finish(&mut stream, raw, &mut packed).unwrap();
		let mut unpacked = vec![0; raw.len()];
		let decoded = Decoder::new()
			.unwrap()
			.decode(Codec::Lzma2, &packed[..len], &mut unpacked);
		let error = decoded.unwrap_err();
		let cause = error.get_ref().and_then(|cause| cause.downcast_ref());
		assert!(
			matches!(cause, Some(liblzma::stream::Error::MemLimit)),
			"{error}"
		);
	}

	#[test]
	fn the_dictionary_spans_no_more_than_the_block() {
		let small_block = CodecSetting::Lzma2(Lzma2Level::Maximum).block_memory(1 << 20);
		let large_block = CodecSetting::Lzma2(Lzma2Level::Maximum).block_memory(64 << 20);
		assert_eq!(small_block, 12 << 20);
		assert_eq!(large_block, 12 * (64 << 20));
	}
}

//! The colours of the block map and of the marks of the figures, in the window and
//! on the command line: the settings of compression cool for Zstandard, warm for LZMA2, the
//! darker the stronger; in a variant for light and one for dark backgrounds.

use crate::codec::{CodecSetting, Lzma2Level};
pub use crate::win32::apps_use_dark_theme;

/// The highest levels of Zstandard counted as fast, normal and strong; above them,
/// the strongest.
const FAST_ZSTD_LEVEL: i32 = 3;
const NORMAL_ZSTD_LEVEL: i32 = 6;
const STRONG_ZSTD_LEVEL: i32 = 12;
/// How far the colour of data that did not compress at all fades into the
/// background; the better it compressed, the less it fades.
const UNCOMPRESSED_FADE: f64 = 0.6;

/// A colour by its red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
	pub red: u8,
	pub green: u8,
	pub blue: u8,
}

/// The colours of the block map: of the settings of the codecs, of the work not
/// done yet and of the duplicates.
#[derive(Clone, Copy, Debug)]
pub struct MapColors {
	fast_zstd: Rgb,
	zstd: Rgb,
	strong_zstd: Rgb,
	strongest_zstd: Rgb,
	fast_lzma2: Rgb,
	normal_lzma2: Rgb,
	strong_lzma2: Rgb,
	maximum_lzma2: Rgb,
	/// What the colours are shown on.
	background: Rgb,
	undone: Rgb,
	duplicates: Rgb,
}

impl MapColors {
	/// The variant for the theme the system sets apps.
	pub fn of_system() -> Self {
		match apps_use_dark_theme() {
			true => MapColors::DARK,
			false => MapColors::LIGHT,
		}
	}

	/// For light backgrounds.
	pub const LIGHT: MapColors = MapColors {
		fast_zstd: rgb(0x2A, 0xA1, 0x98),
		zstd: rgb(0x1F, 0x7F, 0xC4),
		strong_zstd: rgb(0x3B, 0x4F, 0xC4),
		strongest_zstd: rgb(0x6A, 0x3F, 0xC1),
		fast_lzma2: rgb(0xE0, 0xA0, 0x20),
		normal_lzma2: rgb(0xD9, 0x70, 0x1F),
		strong_lzma2: rgb(0xC0, 0x40, 0x2A),
		maximum_lzma2: rgb(0xA8, 0x32, 0x6E),
		background: rgb(0xFF, 0xFF, 0xFF),
		undone: rgb(0xD6, 0xD6, 0xD6),
		duplicates: rgb(0x61, 0x61, 0x61),
	};

	/// For dark backgrounds.
	pub const DARK: MapColors = MapColors {
		fast_zstd: rgb(0x3C, 0xC9, 0xBD),
		zstd: rgb(0x4C, 0xA8, 0xEC),
		strong_zstd: rgb(0x74, 0x84, 0xF0),
		strongest_zstd: rgb(0x9D, 0x7B, 0xF0),
		fast_lzma2: rgb(0xF2, 0xBE, 0x4A),
		normal_lzma2: rgb(0xF0, 0x90, 0x4A),
		strong_lzma2: rgb(0xEE, 0x6A, 0x52),
		maximum_lzma2: rgb(0xE0, 0x60, 0x9E),
		background: rgb(0x1C, 0x1C, 0x1C),
		undone: rgb(0x3B, 0x3B, 0x3B),
		duplicates: rgb(0xAB, 0xAB, 0xAB),
	};

	/// The colour of the work not done yet.
	pub fn undone(&self) -> Rgb {
		self.undone
	}

	/// The colour of the files stored with others of the same contents; far from
	/// that of the work not done yet.
	pub fn duplicates(&self) -> Rgb {
		self.duplicates
	}

	/// The colour of the data compressed with `setting` to `ratio` of its size:
	/// the paler, the less it compressed.
	pub fn of_compressed(&self, setting: CodecSetting, ratio: Option<f64>) -> Rgb {
		let fade = ratio.map_or(0.0, |ratio| ratio.min(1.0) * UNCOMPRESSED_FADE);
		self.of(setting).mixed(self.background, fade)
	}

	/// The colour of the data compressed with `setting`.
	pub fn of(&self, setting: CodecSetting) -> Rgb {
		match setting {
			CodecSetting::Zstd { level, .. } if level <= FAST_ZSTD_LEVEL => self.fast_zstd,
			CodecSetting::Zstd { level, .. } if level <= NORMAL_ZSTD_LEVEL => self.zstd,
			CodecSetting::Zstd { level, .. } if level <= STRONG_ZSTD_LEVEL => self.strong_zstd,
			CodecSetting::Zstd { .. } => self.strongest_zstd,
			CodecSetting::Lzma2(level) => match level {
				Lzma2Level::Fast => self.fast_lzma2,
				Lzma2Level::Normal => self.normal_lzma2,
				Lzma2Level::Strong => self.strong_lzma2,
				Lzma2Level::Maximum => self.maximum_lzma2,
			},
		}
	}
}

impl Rgb {
	/// The colour with `share`, from 0 to 1, of `other` mixed in.
	fn mixed(self, other: Rgb, share: f64) -> Rgb {
		let channel = |one: u8, two: u8| {
			let (one, two) = (f64::from(one), f64::from(two));
			(one + (two - one) * share).round() as u8
		};
		Rgb {
			red: channel(self.red, other.red),
			green: channel(self.green, other.green),
			blue: channel(self.blue, other.blue),
		}
	}
}

const fn rgb(red: u8, green: u8, blue: u8) -> Rgb {
	Rgb { red, green, blue }
}

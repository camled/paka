//! The compression the user picked last in the window "Add to archive", which the
//! window offers the next time.

use std::fmt;

use paka::CodecSetting;
use windows::core::Result;

use crate::preset::Preset;
use crate::registry;

/// The registry value that keeps the choice.
const VALUE: &str = "Compression";
/// The name of the custom preset, beside the levels of the others.
const CUSTOM_PRESET: &str = "custom";
const ZSTD: &str = "zstd";
const LZMA2: &str = "lzma2";

/// What the user picked in the window "Add to archive".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressionChoice {
	pub preset: Preset,
	/// The setting as the list of codecs offers it.
	pub codec: CodecSetting,
	pub block_size: u32,
}

impl CompressionChoice {
	/// The choice kept last; `None` before the first, or when what is kept does
	/// not read as one.
	pub fn remembered() -> Result<Option<Self>> {
		Ok(registry::text(VALUE)?.as_deref().and_then(parse))
	}

	/// Keeps the choice for the next time.
	pub fn remember(&self) -> Result<()> {
		registry::set_text(VALUE, &self.to_string())
	}
}

impl fmt::Display for CompressionChoice {
	/// As it is kept: the preset, the codec with its level and the block size in
	/// bytes, such as `a3 zstd 5 67108864`.
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		let (codec, level) = match self.codec {
			CodecSetting::Zstd { level, .. } => (ZSTD, level.to_string()),
			CodecSetting::Lzma2(level) => (LZMA2, level.name().to_owned()),
		};
		write!(
			formatter,
			"{} {codec} {level} {}",
			preset_name(self.preset),
			self.block_size
		)
	}
}

/// Reads a choice as [`CompressionChoice`] writes it.
fn parse(text: &str) -> Option<CompressionChoice> {
	let words: Vec<&str> = text.split(' ').collect();
	let [preset, codec, level, block_size] = words[..] else {
		return None;
	};
	let codec = match codec {
		ZSTD => CodecSetting::Zstd {
			level: level.parse().ok()?,
		},
		LZMA2 => CodecSetting::Lzma2(level.parse().ok()?),
		_ => return None,
	};
	Some(CompressionChoice {
		preset: Preset::all().find(|&each| preset_name(each) == preset)?,
		codec,
		block_size: block_size.parse().ok()?,
	})
}

/// The level of the preset as the command line takes it, or the name of the custom
/// one.
fn preset_name(preset: Preset) -> String {
	match preset {
		Preset::Adaptive(preference) => preference.name().to_owned(),
		Preset::Fixed(level) => level.to_string(),
		Preset::Custom => CUSTOM_PRESET.to_owned(),
	}
}

#[cfg(test)]
mod tests {
	use paka::{Lzma2Level, Preference};

	use super::*;

	#[test]
	fn a_kept_choice_of_zstandard_reads_back_the_same() {
		let choice = CompressionChoice {
			preset: Preset::Custom,
			codec: CodecSetting::Zstd { level: 9 },
			block_size: 16 << 20,
		};

		assert_eq!(parse(&choice.to_string()), Some(choice));
	}

	#[test]
	fn a_kept_choice_of_lzma2_reads_back_the_same() {
		let choice = CompressionChoice {
			preset: Preset::Adaptive(Preference::STRONG),
			codec: CodecSetting::Lzma2(Lzma2Level::Strong),
			block_size: 256 << 20,
		};

		assert_eq!(parse(&choice.to_string()), Some(choice));
	}

	#[test]
	fn a_kept_fixed_level_reads_back_the_same() {
		let choice = CompressionChoice {
			preset: Preset::Fixed(4),
			codec: CodecSetting::Zstd { level: 5 },
			block_size: 64 << 20,
		};

		assert_eq!(parse(&choice.to_string()), Some(choice));
	}

	#[test]
	fn a_choice_kept_in_another_form_is_not_read() {
		assert_eq!(parse("custom brotli 5 67108864"), None);
	}
}

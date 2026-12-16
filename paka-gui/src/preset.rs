//! Presets: how to compress, picked by what the user wants of the archive; and the
//! names of the settings of compression.

use paka::{
	AutoCompression, Codec, CodecSetting, Compression, FixedCompression, Lzma2Level, Preference,
};

use crate::strings::Text;

/// The fixed settings the custom preset starts from: smaller archives than
/// Zstandard alone gives, for no more work.
pub const CUSTOM: FixedCompression = FixedCompression {
	codec: CodecSetting::Zstd { level: 5 },
	block_size: 64 << 20,
};

/// How to compress, picked by its name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preset {
	/// The setting of each block chosen from its data, by an adaptive level.
	Adaptive(Preference),
	/// One of [`FixedCompression::LEVELS`], by its number from 1: the same setting
	/// for every block.
	Fixed(usize),
	/// Settings the user chooses, the same for every block.
	Custom,
}

impl Preset {
	/// Every preset, in the order of the list.
	pub fn all() -> impl Iterator<Item = Preset> {
		let adaptive = Preference::ALL.into_iter().map(Preset::Adaptive);
		let fixed = (1..=FixedCompression::LEVELS.len()).map(Preset::Fixed);
		adaptive.chain(fixed).chain([Preset::Custom])
	}

	pub fn name(self) -> String {
		match self {
			Preset::Adaptive(preference) => adaptive_name(preference),
			Preset::Fixed(level) => format!("{} {level}", Text::PresetFixed.load()),
			Preset::Custom => Text::PresetCustom.load(),
		}
	}

	/// The compression the preset stands for; nothing for the custom one, whose
	/// settings the user chooses.
	pub fn compression(self) -> Option<Compression> {
		match self {
			Preset::Adaptive(preference) => Some(Compression::Auto(AutoCompression {
				preference,
				min_speed: None,
			})),
			Preset::Fixed(level) => Some(Compression::Fixed(FixedCompression::LEVELS[level - 1])),
			Preset::Custom => None,
		}
	}
}

/// The name of an adaptive level: its number, and what the first, the middle and
/// the last one are for.
fn adaptive_name(preference: Preference) -> String {
	let level = format!("{} {}", Text::PresetAdaptive.load(), preference.level());
	let purpose = match preference {
		Preference::FAST => Text::PresetFast,
		Preference::NORMAL => Text::PresetNormal,
		Preference::STRONG => Text::PresetStrong,
		_ => return level,
	};
	format!("{level} ({})", purpose.load().to_lowercase())
}

/// The name of a codec, the same in every language.
pub fn codec_name(codec: Codec) -> &'static str {
	match codec {
		Codec::Zstd => "ZSTD",
		Codec::Lzma2 => "LZMA2",
	}
}

/// The name of a setting of compression in the language of the user interface.
pub fn setting_name(setting: CodecSetting) -> String {
	match setting {
		CodecSetting::Zstd { level } => format!("{} {level}", codec_name(Codec::Zstd)),
		CodecSetting::Lzma2(level) => match level {
			Lzma2Level::Fast => Text::Lzma2Fast,
			Lzma2Level::Normal => Text::Lzma2Normal,
			Lzma2Level::Strong => Text::Lzma2Strong,
			Lzma2Level::Maximum => Text::Lzma2Maximum,
		}
		.load(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_presets_are_the_adaptive_levels_then_the_fixed_ones_then_the_users_own() {
		let presets: Vec<Option<Compression>> = Preset::all().map(Preset::compression).collect();
		let adaptive = Preference::ALL.map(|preference| {
			Compression::Auto(AutoCompression {
				preference,
				min_speed: None,
			})
		});
		let fixed = FixedCompression::LEVELS.map(Compression::Fixed);
		let expected: Vec<Option<Compression>> = adaptive
			.into_iter()
			.chain(fixed)
			.map(Some)
			.chain([None])
			.collect();

		assert_eq!(presets, expected);
	}
}

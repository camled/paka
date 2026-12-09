//! Presets: how to compress, picked by what the user wants of the archive; and the
//! names of the settings of compression.

use paka::{Codec, CodecSetting, FixedCompression, Lzma2Level, Preference};

use crate::strings::Text;

/// The fixed settings the custom preset starts from: smaller archives than
/// Zstandard alone gives, for no more work.
pub const CUSTOM: FixedCompression = FixedCompression {
	codec: CodecSetting::Zstd {
		level: 5,
		long: true,
	},
	block_size: 64 << 20,
};

/// How to compress, picked by its name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preset {
	Fast,
	Normal,
	Strong,
	Maximum,
	/// Settings the user chooses, the same for every block.
	Custom,
}

impl Preset {
	/// In the order of the list.
	pub const ALL: [Preset; 5] = [
		Preset::Fast,
		Preset::Normal,
		Preset::Strong,
		Preset::Maximum,
		Preset::Custom,
	];

	pub fn name(self) -> String {
		match self {
			Preset::Fast => Text::PresetFast,
			Preset::Normal => Text::PresetNormal,
			Preset::Strong => Text::PresetStrong,
			Preset::Maximum => Text::PresetMaximum,
			Preset::Custom => Text::PresetCustom,
		}
		.load()
	}

	/// What the setting of each block is chosen for; nothing for the custom
	/// preset, whose settings the user chooses.
	pub fn preference(self) -> Option<Preference> {
		match self {
			Preset::Fast => Some(Preference::Fast),
			Preset::Normal => Some(Preference::Normal),
			Preset::Strong => Some(Preference::Strong),
			Preset::Maximum => Some(Preference::Maximum),
			Preset::Custom => None,
		}
	}
}

/// The name of a codec, the same in every language.
pub fn codec_name(codec: Codec) -> &'static str {
	match codec {
		Codec::Zstd => "ZSTD",
		Codec::Lzma2 => "LZMA2",
	}
}

/// The name of a setting of compression in the language of the user interface:
/// Zstandard goes unmarked with long distance matching, which nearly every block
/// uses.
pub fn setting_name(setting: CodecSetting) -> String {
	match setting {
		CodecSetting::Zstd { level, long: true } => {
			format!("{} {level}", codec_name(Codec::Zstd))
		}
		CodecSetting::Zstd { level, long: false } => {
			let name = setting_name(CodecSetting::Zstd { level, long: true });
			Text::ShortRangeSetting.format(&[&name])
		}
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
	fn the_presets_choose_from_the_fastest_to_the_strongest_and_then_let_the_user_choose() {
		let preferences: Vec<Option<Preference>> =
			Preset::ALL.into_iter().map(Preset::preference).collect();
		let mut expected: Vec<Option<Preference>> = Preference::ALL.into_iter().map(Some).collect();
		expected.push(None);

		assert_eq!(preferences, expected);
	}
}

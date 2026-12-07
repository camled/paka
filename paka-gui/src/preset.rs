//! Presets: the settings of compression that go together, picked by what the user
//! wants of the archive.

use crate::strings::Text;

/// Blocks small enough for every thread to get one even when there is little
/// to pack.
const SMALL_BLOCK: u32 = 4 << 20;
/// Blocks large enough for long distance matching to find repeats between
/// files; measured to make the archive notably smaller than the small ones.
const LARGE_BLOCK: u32 = 64 << 20;

/// How an archive is compressed: the settings a preset sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Compression {
	pub level: i32,
	/// The size of the blocks of small files and of the parts of large ones,
	/// in bytes.
	pub block_size: u32,
	pub long_distance: bool,
}

impl Compression {
	/// Faster than reading the files from the fastest disks, so packing is no
	/// slower than with a lower level.
	const FAST: Compression = Compression {
		level: 3,
		block_size: SMALL_BLOCK,
		long_distance: false,
	};
	/// Smaller archives than packing with no settings, for no more work.
	pub const NORMAL: Compression = Compression {
		level: 5,
		block_size: LARGE_BLOCK,
		long_distance: true,
	};
	/// About three times the work of the normal preset, still hundreds of
	/// megabytes a second.
	const STRONG: Compression = Compression {
		level: 9,
		block_size: LARGE_BLOCK,
		long_distance: true,
	};
	/// The smallest archives zstd makes in a time worth waiting; extracting is
	/// barely slower.
	const MAXIMUM: Compression = Compression {
		level: 19,
		block_size: LARGE_BLOCK,
		long_distance: true,
	};
}

/// Settings of compression for a purpose, picked by its name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preset {
	Fast,
	Normal,
	Strong,
	Maximum,
	/// Settings the user chose that no other preset has.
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

	/// What the preset sets; nothing for the custom one.
	pub fn compression(self) -> Option<Compression> {
		match self {
			Preset::Fast => Some(Compression::FAST),
			Preset::Normal => Some(Compression::NORMAL),
			Preset::Strong => Some(Compression::STRONG),
			Preset::Maximum => Some(Compression::MAXIMUM),
			Preset::Custom => None,
		}
	}

	/// The preset that sets `compression`, or the custom one when none does.
	pub fn of(compression: Compression) -> Preset {
		Self::ALL
			.into_iter()
			.find(|preset| preset.compression() == Some(compression))
			.unwrap_or(Preset::Custom)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_settings_of_a_preset_are_that_preset() {
		for preset in Preset::ALL {
			if let Some(compression) = preset.compression() {
				assert_eq!(Preset::of(compression), preset);
			}
		}
	}

	#[test]
	fn settings_no_preset_sets_are_the_custom_preset() {
		let compression = Compression {
			level: 3,
			..Compression::NORMAL
		};

		assert_eq!(Preset::of(compression), Preset::Custom);
	}
}

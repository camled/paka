//! What the open archive is made of, drawn in the panel of the main window: how
//! far each codec packed its data and what the copies of files saved, the types
//! of files that take the most room, the figures about the archive and, while
//! files are selected in the list, what those come to.

use std::collections::HashMap;

use paka::{Archive, Codec, CodecSetting, Lzma2Level, Statistics};

use crate::controls::Scale;
use crate::figures::user_format;
use crate::layout::{GAP, LABEL_GAP, LABEL_HEIGHT, SECTION_GAP};
use crate::listing::ENDING_MARK;
use crate::operation_report::size_change;
use crate::preset;
use crate::selected_part::SelectedPart;
use crate::strings::Text;
use crate::table::Row;

/// The types of files shown by name; the others are shown together.
const SHOWN_TYPES: usize = 5;
/// The level of Zstandard whose colour stands for the whole codec.
const TYPICAL_ZSTD_LEVEL: i32 = 5;

// Sizes at the design resolution.
pub const BAR_HEIGHT: i32 = 12;
/// Of a codec, a type of files and a figure alike.
pub const CHART_ROW_HEIGHT: i32 = 16;

/// The setting whose colour stands for everything `codec` packed in an archive,
/// which keeps the codec of a block but not its setting.
pub fn typical_setting(codec: Codec) -> CodecSetting {
	match codec {
		Codec::Zstd => CodecSetting::Zstd {
			level: TYPICAL_ZSTD_LEVEL,
		},
		Codec::Lzma2 => CodecSetting::Lzma2(Lzma2Level::Normal),
	}
}

/// What kind of files a share of an archive is.
#[derive(Debug, PartialEq, Eq)]
pub enum FileType {
	/// Files whose names end with this, from its dot on, in small letters.
	Extension(String),
	NoExtension,
	/// The types not shown by name.
	Other,
}

/// The bytes of the files of one type.
#[derive(Debug, PartialEq, Eq)]
pub struct TypeShare {
	pub file_type: FileType,
	pub size: u64,
}

impl TypeShare {
	/// The name of the type in the language of the user interface.
	pub fn label(&self) -> String {
		match &self.file_type {
			FileType::Extension(extension) => extension.clone(),
			FileType::NoExtension => Text::NoExtension.load(),
			FileType::Other => Text::OtherTypes.load(),
		}
	}

	/// What finds the files of the type when searched for.
	pub fn search_text(&self) -> Option<String> {
		match &self.file_type {
			FileType::Extension(extension) => Some(format!("{ENDING_MARK}{extension}")),
			FileType::NoExtension | FileType::Other => None,
		}
	}
}

/// What a codec packed.
pub struct PackedPart {
	pub codec: Codec,
	/// The bytes of the data.
	pub bytes: u64,
	/// What it packed them to.
	pub packed_bytes: u64,
}

impl PackedPart {
	/// The name of the codec, the bytes it packed and what to.
	pub fn label(&self) -> String {
		let change = size_change(self.bytes, self.packed_bytes);
		format!("{} {change}", preset::codec_name(self.codec))
	}
}

/// The picture of an archive; empty while no archive is open.
#[derive(Default)]
pub struct ArchiveChart {
	/// The name of the archive file, which heads the panel.
	pub name: String,
	/// The bytes of the files.
	pub size: u64,
	/// What they were packed to.
	pub packed_size: u64,
	/// The codecs that packed them.
	pub packed: Vec<PackedPart>,
	/// The bytes of the files stored as copies of other files, which take no room.
	pub duplicate_size: u64,
	/// From the largest; the types not named come last.
	pub types: Vec<TypeShare>,
	/// The figures about the archive, each under its label.
	pub figures: Vec<Row>,
	/// What the files selected in the list come to; nothing while none are.
	pub selected: Option<SelectedPart>,
}

impl ArchiveChart {
	/// The picture of the archive, yet without the name of its file.
	pub fn of(archive: &Archive, statistics: &Statistics, figures: Vec<Row>) -> Self {
		let files = (0..archive.file_count()).map(|file| {
			let entry = archive.entry(file);
			(entry.path, entry.size)
		});
		let packed = statistics.codecs.iter().map(|used| PackedPart {
			codec: used.codec,
			bytes: used.bytes,
			packed_bytes: used.packed_bytes,
		});
		ArchiveChart {
			name: String::new(),
			size: statistics.size,
			packed_size: statistics.packed,
			packed: packed.collect(),
			duplicate_size: statistics.duplicate_size,
			types: largest_types(files, SHOWN_TYPES),
			figures,
			selected: None,
		}
	}

	/// The bytes of the files, what they were packed to and what part that is.
	pub fn size_change(&self) -> String {
		size_change(self.size, self.packed_size)
	}

	/// The height the picture takes, in pixels; none while it shows no archive.
	pub fn height(&self, scale: Scale) -> i32 {
		match (&self.selected, self.figures.len()) {
			(_, 0) => 0,
			(Some(selected), _) => self.selected_type_row_top(scale, selected.types.len()),
			(None, count) => self.figure_row_top(scale, count),
		}
	}

	/// Where the caption of the packed data and the sizes of the files after it
	/// begin, below the heading of the panel, in pixels below the top.
	pub fn caption_top(scale: Scale) -> i32 {
		scale.pixels(LABEL_HEIGHT + LABEL_GAP)
	}

	/// Where the bar of the packed data begins, in pixels below the top.
	pub fn bar_top(scale: Scale) -> i32 {
		Self::caption_top(scale) + scale.pixels(LABEL_HEIGHT + GAP)
	}

	/// What the copies of files are called and the bytes they would take; nothing
	/// for an archive with no copies.
	pub fn duplicates_label(&self) -> Option<String> {
		let size = user_format().bytes(self.duplicate_size);
		(self.duplicate_size > 0).then(|| format!("{} {size}", Text::DuplicatesLabel.load()))
	}

	/// The rows below the bar: one for each codec and one for the copies, if any.
	fn packed_rows(&self) -> usize {
		self.packed.len() + usize::from(self.duplicate_size > 0)
	}

	/// Where the row at `position` below the bar begins, in pixels below the top.
	pub fn packed_row_top(scale: Scale, position: usize) -> i32 {
		Self::bar_top(scale)
			+ scale.pixels(BAR_HEIGHT + GAP)
			+ position as i32 * scale.pixels(CHART_ROW_HEIGHT)
	}

	/// Where the caption of the types begins, in pixels below the top.
	pub fn types_caption_top(&self, scale: Scale) -> i32 {
		Self::packed_row_top(scale, self.packed_rows()) + scale.pixels(SECTION_GAP)
	}

	/// Where the row of the type at `position` begins, in pixels below the top.
	pub fn type_row_top(&self, scale: Scale, position: usize) -> i32 {
		self.types_caption_top(scale)
			+ scale.pixels(LABEL_HEIGHT + LABEL_GAP)
			+ position as i32 * scale.pixels(CHART_ROW_HEIGHT)
	}

	/// Where the line between the types and the figures lies, in pixels below the
	/// top.
	pub fn figures_line_top(&self, scale: Scale) -> i32 {
		self.type_row_top(scale, self.types.len()) + scale.pixels(SECTION_GAP)
	}

	/// Where the row of the figure at `position` begins, in pixels below the top.
	pub fn figure_row_top(&self, scale: Scale, position: usize) -> i32 {
		self.figures_line_top(scale)
			+ scale.pixels(GAP)
			+ position as i32 * scale.pixels(CHART_ROW_HEIGHT)
	}

	/// Where the heading of the selected files begins, in pixels below the top.
	pub fn selected_heading_top(&self, scale: Scale) -> i32 {
		self.figure_row_top(scale, self.figures.len()) + scale.pixels(SECTION_GAP)
	}

	/// Where the row of the figure at `position` about the selected files begins,
	/// in pixels below the top.
	pub fn selected_figure_row_top(&self, scale: Scale, position: usize) -> i32 {
		self.selected_heading_top(scale)
			+ scale.pixels(LABEL_HEIGHT + LABEL_GAP)
			+ position as i32 * scale.pixels(CHART_ROW_HEIGHT)
	}

	/// Where the row of the type at `position` of the selected files begins, in
	/// pixels below the top.
	pub fn selected_type_row_top(&self, scale: Scale, position: usize) -> i32 {
		let figures = self.selected.as_ref().map_or(0, |part| part.figures.len());
		self.selected_figure_row_top(scale, figures)
			+ scale.pixels(GAP)
			+ position as i32 * scale.pixels(CHART_ROW_HEIGHT)
	}

	/// The type whose row is `y` pixels below the top.
	pub fn type_at(&self, scale: Scale, y: i32) -> Option<&TypeShare> {
		let below_first = y - self.type_row_top(scale, 0);
		let position = usize::try_from(below_first / scale.pixels(CHART_ROW_HEIGHT)).ok()?;
		self.types.get(position).filter(|_| below_first >= 0)
	}
}

/// The `shown` types that take the most bytes of the files given by path and
/// size, the largest first, then the other types together; types of no bytes are
/// left out.
pub fn largest_types<'a>(
	files: impl Iterator<Item = (&'a str, u64)>,
	shown: usize,
) -> Vec<TypeShare> {
	let mut sizes: HashMap<&str, u64> = HashMap::new();
	for (path, size) in files {
		*sizes.entry(extension(path)).or_default() += size;
	}
	// Extensions that differ in case only are one type; folding them here, not for
	// every file, allocates once for each spelling.
	let mut folded: HashMap<String, u64> = HashMap::new();
	for (extension, size) in sizes {
		*folded.entry(extension.to_lowercase()).or_default() += size;
	}
	let mut types: Vec<(String, u64)> = folded.into_iter().filter(|&(_, size)| size > 0).collect();
	types.sort_unstable_by(|one, other| other.1.cmp(&one.1).then_with(|| one.0.cmp(&other.0)));
	let others: u64 = types.iter().skip(shown).map(|&(_, size)| size).sum();
	types.truncate(shown);
	let named = types.into_iter().map(|(extension, size)| TypeShare {
		file_type: match extension.is_empty() {
			true => FileType::NoExtension,
			false => FileType::Extension(extension),
		},
		size,
	});
	let other = (others > 0).then_some(TypeShare {
		file_type: FileType::Other,
		size: others,
	});
	named.chain(other).collect()
}

/// The end of the name of the file from its last dot on; empty when the name has
/// no dot, begins with its only one or ends with one.
fn extension(path: &str) -> &str {
	let name = path.rsplit('\\').next().unwrap_or(path);
	match name.rfind('.') {
		Some(dot) if dot > 0 && dot + 1 < name.len() => &name[dot..],
		_ => "",
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn share(file_type: FileType, size: u64) -> TypeShare {
		TypeShare { file_type, size }
	}

	fn extension_share(extension: &str, size: u64) -> TypeShare {
		share(FileType::Extension(extension.to_owned()), size)
	}

	#[test]
	fn types_come_largest_first() {
		let files = [("a.txt", 1), (r"folder\b.dll", 5), ("c.txt", 2)];

		let types = largest_types(files.into_iter(), SHOWN_TYPES);

		assert_eq!(
			types,
			[extension_share(".dll", 5), extension_share(".txt", 3)]
		);
	}

	#[test]
	fn extensions_that_differ_in_case_are_one_type() {
		let files = [("a.TXT", 1), ("b.txt", 2)];

		let types = largest_types(files.into_iter(), SHOWN_TYPES);

		assert_eq!(types, [extension_share(".txt", 3)]);
	}

	#[test]
	fn a_dot_in_a_folder_or_at_an_end_of_a_name_makes_no_extension() {
		let files = [(r"folder.d\name", 1), (".hidden", 2), ("ends.", 4)];

		let types = largest_types(files.into_iter(), SHOWN_TYPES);

		assert_eq!(types, [share(FileType::NoExtension, 7)]);
	}

	#[test]
	fn types_beyond_the_shown_ones_are_counted_together() {
		let files = [
			("a.1", 9),
			("a.2", 8),
			("a.3", 7),
			("a.4", 6),
			("a.5", 5),
			("a.6", 2),
			("a.7", 1),
		];

		let types = largest_types(files.into_iter(), SHOWN_TYPES);

		assert_eq!(types.len(), SHOWN_TYPES + 1);
		assert_eq!(types.last(), Some(&share(FileType::Other, 3)));
	}

	#[test]
	fn types_of_empty_files_are_left_out() {
		let types = largest_types([("a.txt", 0)].into_iter(), SHOWN_TYPES);

		assert_eq!(types, []);
	}
}

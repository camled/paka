//! What the files selected in the list of the main window come to, shown in its
//! panel below the figures of the archive.

use std::ops::RangeInclusive;

use paka::{Archive, report};
use windows::Win32::Storage::FileSystem::{
	FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
};

use crate::archive_chart::{TypeShare, largest_types};
use crate::figures::user_format;
use crate::listing::{date_range, own_packed_size};
use crate::operation_report::{duplicates, size_change};
use crate::strings::Text;
use crate::table::Row;

/// The types of the selected files shown by name; the others are shown together.
const SHOWN_TYPES: usize = 3;

/// How many files are selected, the figures about them, each under its label,
/// and the types of files that take the most of them.
pub struct SelectedPart {
	pub count: String,
	pub figures: Vec<Row>,
	/// From the largest; the types not named come last.
	pub types: Vec<TypeShare>,
}

impl SelectedPart {
	/// What `files` of the archive, whose files are `archive_size` bytes, come to;
	/// nothing when there are none.
	pub fn of(archive: &Archive, archive_size: u64, files: &[u32]) -> Option<Self> {
		let dates = match files {
			[] => return None,
			&[file] => own_figures(archive, file),
			_ => Vec::new(),
		};
		let chosen = files.iter().map(|&file| {
			let entry = archive.entry(file);
			Chosen {
				size: entry.size,
				packed_size: own_packed_size(archive, file),
				modified: entry.modified,
				is_duplicate: archive.original(file).is_some(),
				is_stored: entry.is_stored,
			}
		});
		let tally = chosen.fold(Tally::default(), Tally::with);
		let sizes = files.iter().map(|&file| {
			let entry = archive.entry(file);
			(entry.path.name(), entry.size)
		});
		Some(SelectedPart {
			count: user_format().count(tally.files),
			figures: tally.figures(archive_size, dates),
			types: largest_types(sizes, SHOWN_TYPES),
		})
	}
}

/// What only one file has to show: when it was created and modified, and the
/// attributes that set it apart.
fn own_figures(archive: &Archive, file: u32) -> Vec<Row> {
	let entry = archive.entry(file);
	let named = [
		(FILE_ATTRIBUTE_READONLY, Text::ReadOnlyAttribute),
		(FILE_ATTRIBUTE_HIDDEN, Text::HiddenAttribute),
		(FILE_ATTRIBUTE_SYSTEM, Text::SystemAttribute),
	];
	let attributes: Vec<String> = named
		.into_iter()
		.filter(|(attribute, _)| entry.attributes & attribute.0 != 0)
		.map(|(_, name)| name.load())
		.collect();
	let mut rows = vec![
		(Text::CreatedLabel.load(), report::timestamp(entry.created)),
		(
			Text::ModifiedColumn.load(),
			report::timestamp(entry.modified),
		),
	];
	if !attributes.is_empty() {
		rows.push((Text::AttributesLabel.load(), attributes.join(", ")));
	}
	rows
}

/// What the tally takes of a selected file.
struct Chosen {
	size: u64,
	/// The bytes of the archive that hold its data; none for a copy.
	packed_size: u64,
	modified: u64,
	is_duplicate: bool,
	is_stored: bool,
}

/// The sums over the selected files.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
	files: u64,
	size: u64,
	packed_size: u64,
	duplicates: u64,
	duplicate_size: u64,
	unstored: u64,
	/// The earliest and the latest time a file was modified.
	modified: Option<RangeInclusive<u64>>,
}

impl Tally {
	fn with(self, file: Chosen) -> Self {
		let (earliest, latest) = self
			.modified
			.map_or((u64::MAX, 0), RangeInclusive::into_inner);
		let copies = u64::from(file.is_duplicate);
		Tally {
			files: self.files + 1,
			size: self.size + file.size,
			packed_size: self.packed_size + file.packed_size,
			duplicates: self.duplicates + copies,
			duplicate_size: self.duplicate_size + copies * file.size,
			unstored: self.unstored + u64::from(!file.is_stored),
			modified: Some(earliest.min(file.modified)..=latest.max(file.modified)),
		}
	}

	/// The rows of the panel: how many files, their size and its part of the
	/// `archive_size` bytes of all the files, then `dates` or, when there are
	/// none, the days the files were modified, then the copies and the files left
	/// out, if any.
	fn figures(&self, archive_size: u64, dates: Vec<Row>) -> Vec<Row> {
		let format = user_format();
		let days = self
			.modified
			.as_ref()
			.filter(|_| dates.is_empty())
			.map(|modified| (Text::FileDatesLabel.load(), date_range(modified)));
		let copies = (self.duplicates > 0).then(|| {
			let copies = duplicates(self.duplicates, self.duplicate_size);
			(Text::DuplicatesLabel.load(), copies)
		});
		let unstored =
			(self.unstored > 0).then(|| (Text::UnstoredLabel.load(), format.count(self.unstored)));
		let mut rows = vec![
			(
				Text::SizeColumn.load(),
				size_change(self.size, self.packed_size),
			),
			(
				Text::ShareLabel.load(),
				format.percent(self.size, archive_size),
			),
		];
		rows.extend(dates);
		rows.extend(days);
		rows.extend(copies);
		rows.extend(unstored);
		rows
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn file(size: u64, packed_size: u64, modified: u64) -> Chosen {
		Chosen {
			size,
			packed_size,
			modified,
			is_duplicate: false,
			is_stored: true,
		}
	}

	fn tally(files: impl IntoIterator<Item = Chosen>) -> Tally {
		files.into_iter().fold(Tally::default(), Tally::with)
	}

	#[test]
	fn sizes_of_the_files_add_up() {
		let tally = tally([file(10, 4, 1), file(5, 1, 1)]);

		assert_eq!((tally.files, tally.size, tally.packed_size), (2, 15, 5));
	}

	#[test]
	fn the_dates_span_the_earliest_and_the_latest_file() {
		let tally = tally([file(1, 1, 20), file(1, 1, 10), file(1, 1, 30)]);

		assert_eq!(tally.modified, Some(10..=30));
	}

	#[test]
	fn copies_are_counted_with_their_bytes() {
		let copy = Chosen {
			is_duplicate: true,
			..file(7, 0, 1)
		};

		let tally = tally([file(7, 3, 1), copy]);

		assert_eq!((tally.duplicates, tally.duplicate_size), (1, 7));
	}

	#[test]
	fn files_left_out_are_counted() {
		let left_out = Chosen {
			is_stored: false,
			..file(7, 0, 1)
		};

		assert_eq!(tally([left_out]).unstored, 1);
	}
}

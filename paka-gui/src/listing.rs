//! The files of the open archive, as the main window shows them.

use std::collections::HashSet;
use std::fs;
use std::ops::RangeInclusive;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{Archive, Error, Statistics, default_threads, report};
use windows::Win32::UI::Controls::{LVM_GETCOLUMNWIDTH, LVM_SETCOLUMNWIDTH};

use crate::controls::{Column, Control, Scale};
use crate::figures::{NumberFormat, UNKNOWN};
use crate::operation_report::{self, CodecShare};
use crate::preset;
use crate::strings::Text;
use crate::table::Row;

/// Width of the path column at the design resolution, and the least it gets
/// when it takes the room the other columns leave.
const PATH_WIDTH: i32 = 300;

/// The columns of the list, in display order.
pub fn columns() -> [Column; COLUMN_COUNT] {
	[
		Column {
			title: Text::PathColumn.load(),
			width: PATH_WIDTH,
			is_right_aligned: false,
		},
		Column {
			title: Text::SizeColumn.load(),
			width: 80,
			is_right_aligned: true,
		},
		Column {
			title: Text::PackedColumn.load(),
			width: 90,
			is_right_aligned: true,
		},
		Column {
			title: Text::ModifiedColumn.load(),
			width: 130,
			is_right_aligned: false,
		},
	]
}

const PATH_COLUMN: usize = 0;
const SIZE_COLUMN: usize = 1;
const PACKED_COLUMN: usize = 2;
const MODIFIED_COLUMN: usize = 3;
const COLUMN_COUNT: usize = 4;

/// The column the rows are ordered by, and which way; by path, ascending, at first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sorting {
	pub column: usize,
	pub is_descending: bool,
}

impl Sorting {
	/// The order after a click on the title of a column: the other way round for
	/// the column the rows are ordered by, ascending by another one.
	pub fn clicked(self, column: usize) -> Self {
		Sorting {
			column,
			is_descending: column == self.column && !self.is_descending,
		}
	}
}

/// Widens the path column of the list to the room the other columns leave, so
/// long paths are not cut while there is space for them.
pub fn stretch_path_column(list: Control, scale: Scale) {
	let others: i32 = (SIZE_COLUMN..COLUMN_COUNT)
		.map(|column| list.send(LVM_GETCOLUMNWIDTH, column, 0) as i32)
		.sum();
	let width = (list.client_width() - others).max(scale.pixels(PATH_WIDTH));
	list.send(LVM_SETCOLUMNWIDTH, PATH_COLUMN, width as isize);
}

/// The labels of the statistics, but for the names of the codecs, which are
/// shorter.
pub const STATISTICS_LABELS: &[Text] = &[
	Text::FilesLabel,
	Text::DirectoriesLabel,
	Text::FileDatesLabel,
	Text::DuplicatesLabel,
	Text::CodecsLabel,
	Text::BlocksLabel,
	Text::MemoryLabel,
	Text::ArchiveFileLabel,
	Text::ModifiedColumn,
	Text::FormatLabel,
	Text::UnstoredLabel,
];

/// An open archive and the files of it that pass the search.
pub struct Listing {
	path: PathBuf,
	/// The size of the archive file and when it was last written, before it was
	/// opened or when it was last noted.
	stamp: Option<FileStamp>,
	archive: Arc<Archive>,
	statistics: Statistics,
	sorting: Sorting,
	/// The file shown in each row.
	rows: Vec<u32>,
}

impl Listing {
	/// Opens an archive; it lists no files until it is searched.
	pub fn open(path: &Path, sorting: Sorting) -> Result<Self, Error> {
		let stamp = file_stamp(path);
		let archive = Arc::new(Archive::open(path)?);
		let statistics = archive.statistics();
		Ok(Listing {
			path: path.to_owned(),
			stamp,
			archive,
			statistics,
			sorting,
			rows: Vec::new(),
		})
	}

	/// Whether the archive file has been written since it was opened, as adding
	/// files writes it.
	pub fn is_outdated(&self) -> bool {
		file_stamp(&self.path) != self.stamp
	}

	/// Takes the archive file as it is now for the one listed: the listing is not
	/// outdated until the file is written again.
	pub fn note_file(&mut self) {
		self.stamp = file_stamp(&self.path);
	}

	pub fn path(&self) -> &Path {
		&self.path
	}

	pub fn archive(&self) -> &Arc<Archive> {
		&self.archive
	}

	pub fn row_count(&self) -> usize {
		self.rows.len()
	}

	/// The archive's number of the file in a row.
	pub fn file(&self, row: usize) -> u32 {
		self.rows[row]
	}

	/// Lists only the files whose path contains the fragment; all for an empty one.
	pub fn search(&mut self, fragment: &str) {
		self.rows = self.archive.find(fragment).collect();
		self.order_rows();
	}

	pub fn sorting(&self) -> Sorting {
		self.sorting
	}

	/// Orders the rows, now and after each search.
	pub fn sort(&mut self, sorting: Sorting) {
		self.sorting = sorting;
		self.order_rows();
	}

	fn order_rows(&mut self) {
		let key: fn(&Archive, u32) -> u64 = match self.sorting.column {
			SIZE_COLUMN => |archive, file| archive.entry(file).size,
			PACKED_COLUMN => own_packed_size,
			MODIFIED_COLUMN => |archive, file| archive.entry(file).modified,
			// Files are numbered in path order.
			_ => |_, _| 0,
		};
		let archive = &self.archive;
		self.rows
			.sort_unstable_by_key(|&file| (key(archive, file), file));
		if self.sorting.is_descending {
			self.rows.reverse();
		}
	}

	/// The rows that show the files, ascending.
	pub fn rows_of<'a>(&'a self, files: &'a HashSet<u32>) -> impl Iterator<Item = usize> + 'a {
		self.rows
			.iter()
			.enumerate()
			.filter(|(_, file)| files.contains(file))
			.map(|(row, _)| row)
	}

	/// The text of a cell; empty for a row the list no longer has.
	pub fn cell(&self, row: usize, column: usize) -> String {
		let Some(&file) = self.rows.get(row) else {
			return String::new();
		};
		let format = NumberFormat::user();
		let entry = self.archive.entry(file);
		match column {
			PATH_COLUMN => entry.path.to_owned(),
			SIZE_COLUMN => format.bytes(entry.size),
			PACKED_COLUMN if !entry.is_stored => UNKNOWN.to_owned(),
			PACKED_COLUMN if self.archive.original(file).is_some() => Text::DuplicateMark.load(),
			PACKED_COLUMN => format.bytes(self.archive.packed_size(file)),
			_ => report::timestamp(entry.modified),
		}
	}

	/// What the window says about the files listed.
	pub fn status(&self) -> String {
		let format = NumberFormat::user();
		let (mut size, mut packed) = (0, 0);
		for &file in &self.rows {
			size += self.archive.entry(file).size;
			packed += own_packed_size(&self.archive, file);
		}
		Text::StatusLine.format(&[
			&format.count(self.rows.len() as u64),
			&format.count(u64::from(self.archive.file_count())),
			&format.bytes(size),
			&format.bytes(packed),
			&format.percent(packed, size),
		])
	}

	/// The figures about the whole archive: what it holds, how it is compressed and
	/// the archive file.
	pub fn statistics(&self) -> Vec<Row> {
		let mut rows = self.contents_figures();
		rows.extend(self.compression_figures());
		rows.extend(self.archive_file_figures());
		rows
	}

	/// The files and folders, when the files were modified, their copies and the
	/// files left out.
	fn contents_figures(&self) -> Vec<Row> {
		let format = NumberFormat::user();
		let statistics = &self.statistics;
		let duplicates = match statistics.duplicates {
			0 => format.count(0),
			count => operation_report::duplicates(count, statistics.duplicate_size),
		};
		let dates = statistics
			.modified
			.as_ref()
			.map(|modified| (Text::FileDatesLabel.load(), date_range(modified)));
		let mut rows = vec![
			(Text::FilesLabel.load(), format.count(statistics.files)),
			(
				Text::DirectoriesLabel.load(),
				format.count(statistics.directories),
			),
			(Text::LinksLabel.load(), format.count(statistics.links)),
		];
		rows.extend(dates);
		rows.extend([
			(Text::DuplicatesLabel.load(), duplicates),
			(
				Text::UnstoredLabel.load(),
				format.count(statistics.unstored),
			),
		]);
		rows
	}

	/// What the data was packed to, with a row for every codec, the blocks and
	/// the memory extracting them takes.
	fn compression_figures(&self) -> Vec<Row> {
		let format = NumberFormat::user();
		let statistics = &self.statistics;
		let codecs: Vec<CodecShare> = statistics
			.codecs
			.iter()
			.map(|used| CodecShare {
				name: preset::codec_name(used.codec).to_owned(),
				bytes: used.bytes,
				packed_bytes: used.packed_bytes,
			})
			.collect();
		let memory = self
			.archive
			.extract_memory(&self.archive.select_all())
			.bytes(default_threads());
		let mut rows = vec![(
			Text::CodecsLabel.load(),
			operation_report::size_change(statistics.size, statistics.packed),
		)];
		rows.extend(operation_report::codec_shares(&codecs));
		rows.extend([
			(
				Text::BlocksLabel.load(),
				Text::BlocksValue.format(&[
					&format.count(u64::from(statistics.blocks)),
					&format.bytes(u64::from(statistics.largest_block)),
				]),
			),
			(
				Text::MemoryLabel.load(),
				Text::UpTo.format(&[&format.bytes(memory)]),
			),
		]);
		rows
	}

	/// The size of the archive file with that of its index, when it was last
	/// written, and whether a later version of Paka wrote it.
	fn archive_file_figures(&self) -> Vec<Row> {
		let format = NumberFormat::user();
		let statistics = &self.statistics;
		let index = statistics.archive_size.saturating_sub(statistics.packed);
		let mut rows = vec![(
			Text::ArchiveFileLabel.load(),
			Text::ArchiveFileValue
				.format(&[&format.bytes(statistics.archive_size), &format.bytes(index)]),
		)];
		rows.extend(
			self.stamp
				.map(|(_, written)| (Text::ModifiedColumn.load(), report::timestamp(written))),
		);
		if statistics.has_unknown_sections {
			rows.push((Text::FormatLabel.load(), Text::NewerFormat.load()));
		}
		rows
	}
}

/// The dates of the earliest and the latest time; one date when they fall on it.
fn date_range(times: &RangeInclusive<u64>) -> String {
	let (earliest, latest) = (report::date(*times.start()), report::date(*times.end()));
	match earliest == latest {
		true => earliest,
		false => Text::DateRange.format(&[&earliest, &latest]),
	}
}

/// How many bytes of the archive hold the data of a file and of no file before it:
/// none for a duplicate, whose data its original holds.
fn own_packed_size(archive: &Archive, file: u32) -> u64 {
	match archive.original(file) {
		Some(_) => 0,
		None => archive.packed_size(file),
	}
}

/// The size of a file and when it was last written, in FILETIME units: a coarse
/// clock may miss a write that the size shows.
type FileStamp = (u64, u64);

/// The stamp of a file; `None` when it cannot be told.
fn file_stamp(path: &Path) -> Option<FileStamp> {
	let metadata = fs::metadata(path).ok()?;
	Some((metadata.len(), metadata.last_write_time()))
}

#[cfg(test)]
mod tests {
	use super::{MODIFIED_COLUMN, SIZE_COLUMN, Sorting};

	#[test]
	fn clicking_the_sorted_column_reverses_the_order() {
		let ascending = Sorting {
			column: SIZE_COLUMN,
			is_descending: false,
		};
		let clicked = ascending.clicked(SIZE_COLUMN);
		assert!(clicked.is_descending);
		assert!(!clicked.clicked(SIZE_COLUMN).is_descending);
	}

	#[test]
	fn clicking_another_column_sorts_by_it_ascending() {
		let descending = Sorting {
			column: SIZE_COLUMN,
			is_descending: true,
		};
		let expected = Sorting {
			column: MODIFIED_COLUMN,
			is_descending: false,
		};
		assert_eq!(descending.clicked(MODIFIED_COLUMN), expected);
	}
}

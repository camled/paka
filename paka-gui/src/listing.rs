//! The files of the open archive, as the main window shows them.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use paka::{Archive, Error, PackedSize, Statistics, report};
use windows::Win32::UI::Controls::{LVM_GETCOLUMNWIDTH, LVM_SETCOLUMNWIDTH};

use crate::controls::{Column, Control, Scale};
use crate::figures::{NumberFormat, UNKNOWN};
use crate::operation_report::{self, CodecShare};
use crate::preset;
use crate::strings::Text;
use crate::table::Row;

/// Marks a packed size estimated from the share of a block.
const ESTIMATE_MARK: &str = "≈ ";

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

/// Every label of the statistics.
pub const STATISTICS_LABELS: &[Text] = &[
	Text::FilesLabel,
	Text::DirectoriesLabel,
	Text::SizeColumn,
	Text::DuplicatesLabel,
	Text::PackedLabel,
	Text::CodecsLabel,
	Text::BlocksLabel,
	Text::ArchiveFileLabel,
	Text::UnstoredLabel,
];

/// An open archive and the files of it that pass the search.
pub struct Listing {
	path: PathBuf,
	/// The size of the archive file and when it was last written, before it was
	/// opened.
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
			PACKED_COLUMN => |archive, file| bytes(own_packed_size(archive, file)),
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
			PACKED_COLUMN => match self.archive.packed_size(file) {
				PackedSize::Exact(size) => format.bytes(size),
				PackedSize::Estimated(size) => format!("{ESTIMATE_MARK}{}", format.bytes(size)),
			},
			_ => report::timestamp(entry.modified),
		}
	}

	/// What the window says about the files listed.
	pub fn status(&self) -> String {
		let format = NumberFormat::user();
		let (mut size, mut packed, mut is_estimated) = (0, 0, false);
		for &file in &self.rows {
			size += self.archive.entry(file).size;
			let file_packed = own_packed_size(&self.archive, file);
			packed += bytes(file_packed);
			is_estimated |= matches!(file_packed, PackedSize::Estimated(_));
		}
		let mark = if is_estimated { ESTIMATE_MARK } else { "" };
		Text::StatusLine.format(&[
			&format.count(self.rows.len() as u64),
			&format.count(u64::from(self.archive.file_count())),
			&format.bytes(size),
			&format!("{mark}{}", format.bytes(packed)),
			&format.percent(packed, size),
		])
	}

	/// The figures about the whole archive, with a row for every codec.
	pub fn statistics(&self) -> Vec<Row> {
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
		let duplicates = match statistics.duplicates {
			0 => format.count(0),
			count => operation_report::duplicates(count, statistics.duplicate_size),
		};
		let mut rows = vec![
			(Text::FilesLabel.load(), format.count(statistics.files)),
			(
				Text::DirectoriesLabel.load(),
				format.count(statistics.directories),
			),
			(Text::DuplicatesLabel.load(), duplicates),
			(
				Text::UnstoredLabel.load(),
				format.count(statistics.unstored),
			),
			(Text::SizeColumn.load(), format.bytes(statistics.size)),
			(
				Text::PackedLabel.load(),
				Text::PackedValue.format(&[
					&format.bytes(statistics.packed),
					&format.percent(statistics.packed, statistics.size),
				]),
			),
		];
		rows.extend(operation_report::codec_shares(&codecs));
		rows.extend([
			(
				Text::BlocksLabel.load(),
				format.count(u64::from(statistics.blocks)),
			),
			(
				Text::ArchiveFileLabel.load(),
				format.bytes(statistics.archive_size),
			),
		]);
		rows
	}
}

/// How many bytes of the archive hold the data of a file and of no file before it:
/// none for a duplicate, whose data its original holds.
fn own_packed_size(archive: &Archive, file: u32) -> PackedSize {
	match archive.original(file) {
		Some(_) => PackedSize::Exact(0),
		None => archive.packed_size(file),
	}
}

fn bytes(size: PackedSize) -> u64 {
	match size {
		PackedSize::Exact(bytes) | PackedSize::Estimated(bytes) => bytes,
	}
}

/// The size of a file and when it was last written: a coarse clock may miss a
/// write that the size shows.
type FileStamp = (u64, SystemTime);

/// The stamp of a file; `None` when it cannot be told.
fn file_stamp(path: &Path) -> Option<FileStamp> {
	let metadata = fs::metadata(path).ok()?;
	Some((metadata.len(), metadata.modified().ok()?))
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

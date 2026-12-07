//! The files of the open archive, as the main window shows them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{Archive, Error, PackedSize, Statistics, report};
use windows::Win32::UI::Controls::{LVM_GETCOLUMNWIDTH, LVM_SETCOLUMNWIDTH};

use crate::controls::{Column, Control, Scale};
use crate::figures::{NumberFormat, UNKNOWN};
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
const COLUMN_COUNT: usize = 4;

/// Widens the path column of the list to the room the other columns leave, so
/// long paths are not cut while there is space for them.
pub fn stretch_path_column(list: Control, scale: Scale) {
	let others: i32 = (SIZE_COLUMN..COLUMN_COUNT)
		.map(|column| list.send(LVM_GETCOLUMNWIDTH, column, 0) as i32)
		.sum();
	let width = (list.client_width() - others).max(scale.pixels(PATH_WIDTH));
	list.send(LVM_SETCOLUMNWIDTH, PATH_COLUMN, width as isize);
}

/// An open archive and the files of it that pass the search.
pub struct Listing {
	path: PathBuf,
	archive: Arc<Archive>,
	statistics: Statistics,
	/// The file shown in each row.
	rows: Vec<u32>,
}

impl Listing {
	/// Opens an archive and lists all of its files.
	pub fn open(path: &Path) -> Result<Self, Error> {
		let archive = Arc::new(Archive::open(path)?);
		let statistics = archive.statistics();
		let rows = (0..archive.file_count()).collect();
		Ok(Listing {
			path: path.to_owned(),
			archive,
			statistics,
			rows,
		})
	}

	/// Whether the archive file has changed since it was opened, as adding files
	/// changes it.
	pub fn is_outdated(&self) -> bool {
		fs::metadata(&self.path).is_ok_and(|file| file.len() != self.statistics.archive_size)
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
			match self.archive.packed_size(file) {
				PackedSize::Exact(file_packed) => packed += file_packed,
				PackedSize::Estimated(file_packed) => {
					packed += file_packed;
					is_estimated = true;
				}
			}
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

	/// The figures about the whole archive.
	pub fn statistics(&self) -> Vec<Row> {
		let format = NumberFormat::user();
		let statistics = &self.statistics;
		vec![
			(Text::FilesLabel.load(), format.count(statistics.files)),
			(
				Text::DirectoriesLabel.load(),
				format.count(statistics.directories),
			),
			(Text::SizeColumn.load(), format.bytes(statistics.size)),
			(
				Text::PackedLabel.load(),
				Text::PackedValue.format(&[
					&format.bytes(statistics.packed),
					&format.percent(statistics.packed, statistics.size),
				]),
			),
			(
				Text::BlocksLabel.load(),
				format.count(u64::from(statistics.blocks)),
			),
			(
				Text::ArchiveFileLabel.load(),
				format.bytes(statistics.archive_size),
			),
			(
				Text::UnstoredLabel.load(),
				format.count(statistics.unstored),
			),
		]
	}
}

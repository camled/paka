//! The files of the open archive, as the list shows them.

use std::path::Path;
use std::sync::Arc;

use paka::{Archive, Error, report};
use windows::core::w;

use crate::controls::Column;

/// The columns of the list, in display order.
pub const COLUMNS: [Column; 3] = [
	Column {
		title: w!("Path"),
		width: 520,
		is_right_aligned: false,
	},
	Column {
		title: w!("Size"),
		width: 90,
		is_right_aligned: true,
	},
	Column {
		title: w!("Modified"),
		width: 140,
		is_right_aligned: false,
	},
];

const PATH_COLUMN: usize = 0;
const SIZE_COLUMN: usize = 1;

/// An open archive and the files of it that pass the search.
pub struct Listing {
	archive: Arc<Archive>,
	/// The file shown in each row.
	rows: Vec<u32>,
}

impl Listing {
	/// Opens an archive and lists all of its files.
	pub fn open(path: &Path) -> Result<Self, Error> {
		let archive = Arc::new(Archive::open(path)?);
		let rows = (0..archive.file_count()).collect();
		Ok(Listing { archive, rows })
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
		let entry = self.archive.entry(file);
		match column {
			PATH_COLUMN => entry.path.to_owned(),
			SIZE_COLUMN => report::bytes(entry.size),
			_ => report::timestamp(entry.modified),
		}
	}

	/// What the window says about the list.
	pub fn caption(&self) -> String {
		format!(
			"{} of {} files",
			report::count(self.rows.len() as u64),
			report::count(u64::from(self.archive.file_count()))
		)
	}
}

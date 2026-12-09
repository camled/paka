//! A list of files under column titles: the paths a task window works on, or the
//! files it skipped and why. The columns take the width of their text, so the
//! paths are shown whole, and the last of them fills the rest of the list.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HFONT;
use windows::Win32::UI::Controls::{
	LVM_GETCOLUMNWIDTH, LVM_SETCOLUMNWIDTH, LVSCW_AUTOSIZE, LVSCW_AUTOSIZE_USEHEADER,
};

use crate::controls::{Column, Control, Rectangle};
use crate::strings::Text;
use crate::table::{self, Row};

/// Files under the titles of its columns.
#[derive(Clone, Copy)]
pub struct FileList {
	list: Control,
	column_count: usize,
}

impl FileList {
	/// A list with a column under each of the titles.
	pub fn new(parent: HWND, titles: &[Text]) -> Self {
		let columns: Vec<Column> = titles
			.iter()
			.map(|title| Column {
				title: title.load(),
				width: 0,
				is_right_aligned: false,
			})
			.collect();
		FileList {
			list: Control::titled_table(parent, &columns),
			column_count: titles.len(),
		}
	}

	pub fn set_font(self, font: HFONT) {
		self.list.set_font(font);
	}

	pub fn set_visible(self, is_visible: bool) {
		self.list.set_visible(is_visible);
	}

	pub fn place(self, rectangle: Rectangle) {
		self.list.place(rectangle);
		self.fit_columns();
	}

	/// Shows the rows of two columns in place of what is shown.
	pub fn show(self, rows: &[Row]) {
		table::fill(self.list, rows);
		self.fit_columns();
	}

	/// Shows the paths in the first column in place of what is shown.
	pub fn show_paths(self, paths: &[PathBuf]) {
		table::fill_column(self.list, paths.iter().map(|path| path.to_string_lossy()));
		self.fit_columns();
	}

	/// Fits the columns to their text, the last of them to the rest of the list too.
	fn fit_columns(self) {
		for position in 0..self.column_count {
			self.fit_column(position);
		}
		self.fill_rest(self.column_count - 1);
	}

	/// Widens the column to the width of the list the columns before it leave.
	fn fill_rest(self, position: usize) {
		let before: isize = (0..position).map(|each| self.column_width(each)).sum();
		let rest = self.list.client_width() as isize - before;
		let width = self.column_width(position).max(rest);
		self.list.send(LVM_SETCOLUMNWIDTH, position, width);
	}

	fn column_width(self, position: usize) -> isize {
		self.list.send(LVM_GETCOLUMNWIDTH, position, 0)
	}

	/// Makes a column as wide as the wider of its text and its title.
	fn fit_column(self, position: usize) {
		let width_fitting = |fit: i32| {
			self.list.send(LVM_SETCOLUMNWIDTH, position, fit as isize);
			self.column_width(position)
		};
		let width = width_fitting(LVSCW_AUTOSIZE).max(width_fitting(LVSCW_AUTOSIZE_USEHEADER));
		self.list.send(LVM_SETCOLUMNWIDTH, position, width);
	}
}

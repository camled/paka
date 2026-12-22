//! A list of files under column titles: the paths a task window works on, or the
//! files it skipped and why. The columns take the width of their text, so the
//! paths are shown whole, and the last of them fills the rest of the list.

use std::cell::Cell;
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
pub struct FileList {
	list: Control,
	column_count: usize,
	/// The width of the text of the last column.
	last_width: Cell<isize>,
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
			last_width: Cell::default(),
		}
	}

	pub fn set_font(&self, font: HFONT) {
		self.list.set_font(font);
	}

	pub fn set_visible(&self, is_visible: bool) {
		self.list.set_visible(is_visible);
	}

	pub fn place(&self, rectangle: Rectangle) {
		self.list.place(rectangle);
		self.fill_rest();
	}

	/// Shows the rows of two columns in place of what is shown.
	pub fn show(&self, rows: &[Row]) {
		table::fill(self.list, rows);
		self.fit_columns();
	}

	/// Shows the paths in the first column in place of what is shown.
	pub fn show_paths(&self, paths: &[PathBuf]) {
		table::fill_column(self.list, paths.iter().map(|path| path.to_string_lossy()));
		self.fit_columns();
	}

	/// Fits the columns to their text, the last of them to the rest of the list too.
	/// This looks at every row, so it is done only when the rows change.
	fn fit_columns(&self) {
		let last = self.column_count - 1;
		for position in 0..last {
			self.fit_column(position);
		}
		self.last_width
			.set(self.width_fitting(last, LVSCW_AUTOSIZE));
		self.fill_rest();
	}

	/// Widens the last column to the width of the list the columns before it leave.
	fn fill_rest(&self) {
		let last = self.column_count - 1;
		let before: isize = (0..last).map(|each| self.column_width(each)).sum();
		let rest = self.list.client_width() as isize - before;
		let width = self.last_width.get().max(rest);
		self.list.send(LVM_SETCOLUMNWIDTH, last, width);
	}

	fn column_width(&self, position: usize) -> isize {
		self.list.send(LVM_GETCOLUMNWIDTH, position, 0)
	}

	/// Makes a column as wide as the wider of its text and its title.
	fn fit_column(&self, position: usize) {
		let [text, title] =
			[LVSCW_AUTOSIZE, LVSCW_AUTOSIZE_USEHEADER].map(|fit| self.width_fitting(position, fit));
		self.list
			.send(LVM_SETCOLUMNWIDTH, position, text.max(title));
	}

	/// The width the list gives a column that is to fit something.
	fn width_fitting(&self, position: usize, fit: i32) -> isize {
		self.list.send(LVM_SETCOLUMNWIDTH, position, fit as isize);
		self.column_width(position)
	}
}

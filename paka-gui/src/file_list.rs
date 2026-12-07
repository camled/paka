//! A list of files with a second column under column titles: the files a task
//! window works on, or those it skipped and why. The columns take the width of
//! their text, so the paths are shown whole.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HFONT;
use windows::Win32::UI::Controls::{
	LVCF_TEXT, LVCOLUMNW, LVM_GETCOLUMNWIDTH, LVM_SETCOLUMNW, LVM_SETCOLUMNWIDTH, LVSCW_AUTOSIZE,
	LVSCW_AUTOSIZE_USEHEADER,
};
use windows::core::{HSTRING, PWSTR};

use crate::controls::{Column, Control, Rectangle};
use crate::strings::Text;
use crate::table::{self, Row};

const COLUMN_COUNT: usize = 2;

/// Files under two column titles.
#[derive(Clone, Copy)]
pub struct FileList {
	list: Control,
}

impl FileList {
	pub fn new(parent: HWND) -> Self {
		let list = Control::titled_table(parent, &[Column::untitled(0), Column::untitled(0)]);
		FileList { list }
	}

	pub fn set_font(self, font: HFONT) {
		self.list.set_font(font);
	}

	pub fn place(self, rectangle: Rectangle) {
		self.list.place(rectangle);
		self.fit_columns();
	}

	/// Shows the rows under the titles in place of what is shown.
	pub fn show(self, titles: [Text; COLUMN_COUNT], rows: &[Row]) {
		for (position, title) in titles.into_iter().enumerate() {
			self.set_title(position, &title.load());
		}
		table::fill(self.list, rows);
		self.fit_columns();
	}

	fn fit_columns(self) {
		for position in 0..COLUMN_COUNT {
			self.fit_column(position);
		}
	}

	/// Makes a column as wide as the wider of its text and its title.
	fn fit_column(self, position: usize) {
		let width_fitting = |fit: i32| {
			self.list.send(LVM_SETCOLUMNWIDTH, position, fit as isize);
			self.list.send(LVM_GETCOLUMNWIDTH, position, 0)
		};
		let width = width_fitting(LVSCW_AUTOSIZE).max(width_fitting(LVSCW_AUTOSIZE_USEHEADER));
		self.list.send(LVM_SETCOLUMNWIDTH, position, width);
	}

	fn set_title(self, position: usize, title: &str) {
		let title = HSTRING::from(title);
		let column = LVCOLUMNW {
			mask: LVCF_TEXT,
			pszText: PWSTR(title.as_ptr().cast_mut()),
			..Default::default()
		};
		self.list
			.send(LVM_SETCOLUMNW, position, (&raw const column) as isize);
	}
}

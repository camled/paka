//! A table of labelled values, such as the statistics of an operation.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HFONT;
use windows::Win32::UI::Controls::{
	LVITEMW, LVM_DELETEALLITEMS, LVM_GETCOLUMNWIDTH, LVM_GETITEMCOUNT, LVM_INSERTITEMW,
	LVM_SETCOLUMNWIDTH, LVM_SETITEMTEXTW,
};
use windows::core::{HSTRING, PWSTR};

use crate::controls::{Column, Control, Rectangle};

const LABEL_COLUMN: usize = 0;
const VALUE_COLUMN: usize = 1;

/// A label and its value.
pub type Row = (String, String);

/// Rows of a label and a value; the values take the width the labels leave and
/// end with an ellipsis when they are longer.
#[derive(Clone, Copy)]
pub struct Table {
	list: Control,
}

impl Table {
	/// `label_width` is at the design resolution.
	pub fn new(parent: HWND, label_width: i32) -> Self {
		let column = |width| Column {
			title: String::new(),
			width,
			is_right_aligned: false,
		};
		let list = Control::table(parent, &[column(label_width), column(0)]);
		Table { list }
	}

	pub fn set_font(self, font: HFONT) {
		self.list.set_font(font);
	}

	pub fn place(self, rectangle: Rectangle) {
		self.list.place(rectangle);
		self.fit_value_column();
	}

	/// Shows the rows in place of the ones shown.
	pub fn show(self, rows: &[Row]) {
		if self.list.send(LVM_GETITEMCOUNT, 0, 0) as usize != rows.len() {
			self.list.send(LVM_DELETEALLITEMS, 0, 0);
			for position in 0..rows.len() {
				let item = LVITEMW {
					iItem: position as i32,
					..Default::default()
				};
				self.list
					.send(LVM_INSERTITEMW, 0, (&raw const item) as isize);
			}
		}
		for (position, (label, value)) in rows.iter().enumerate() {
			self.set_cell(position, LABEL_COLUMN, label);
			self.set_cell(position, VALUE_COLUMN, value);
		}
		// More rows can bring a scroll bar, which narrows the inside of the list.
		self.fit_value_column();
	}

	fn fit_value_column(self) {
		let label_width = self.list.send(LVM_GETCOLUMNWIDTH, LABEL_COLUMN, 0) as i32;
		let value_width = (self.list.client_width() - label_width).max(0);
		self.list
			.send(LVM_SETCOLUMNWIDTH, VALUE_COLUMN, value_width as isize);
	}

	fn set_cell(self, row: usize, column: usize, text: &str) {
		let text = HSTRING::from(text);
		let item = LVITEMW {
			iSubItem: column as i32,
			pszText: PWSTR(text.as_ptr().cast_mut()),
			..Default::default()
		};
		self.list
			.send(LVM_SETITEMTEXTW, row, (&raw const item) as isize);
	}
}

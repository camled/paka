//! A table of labelled values, such as the statistics of an operation.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::HFONT;
use windows::Win32::UI::Controls::{
	LVIR_BOUNDS, LVITEMW, LVM_DELETEALLITEMS, LVM_GETCOLUMNWIDTH, LVM_GETITEMCOUNT,
	LVM_GETITEMRECT, LVM_GETSTRINGWIDTHW, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETITEMTEXTW,
};
use windows::core::{HSTRING, PWSTR};

use crate::controls::{Column, Control, Rectangle, Scale};
use crate::strings::Text;

const LABEL_COLUMN: usize = 0;
const VALUE_COLUMN: usize = 1;
/// Room for the margins of a label and between the longest label and the values,
/// at the design resolution.
const LABEL_GAP: i32 = 12;

/// A label and its value.
pub type Row = (String, String);

/// Rows of a label and a value; the labels take the width of the longest, the
/// values the width they leave, and end with an ellipsis when they are longer.
#[derive(Clone, Copy)]
pub struct Table {
	parent: HWND,
	list: Control,
	/// Every label the rows can have.
	labels: &'static [Text],
}

impl Table {
	/// The label column takes the width of the longest of `labels`, so that it
	/// keeps its width while rows come and go.
	pub fn new(parent: HWND, labels: &'static [Text]) -> Self {
		let columns = [Column::untitled(0), Column::untitled(0)];
		let list = Control::table(parent, &columns);
		Table {
			parent,
			list,
			labels,
		}
	}

	pub fn set_font(self, font: HFONT) {
		self.list.set_font(font);
		self.fit_label_column();
	}

	pub fn place(self, rectangle: Rectangle) {
		self.list.place(rectangle);
		self.fit_value_column();
	}

	/// Shows the rows in place of the ones shown.
	pub fn show(self, rows: &[Row]) {
		fill(self.list, rows);
		// More rows can bring a scroll bar, which narrows the inside of the list.
		self.fit_value_column();
	}

	pub fn row_count(self) -> usize {
		row_count(self.list)
	}

	/// The height that shows all the rows, in pixels; none for no rows.
	pub fn fitting_height(self) -> i32 {
		match self.row_count() {
			0 => 0,
			// The approximate view rectangle of a list view holds a row more than it has.
			count => count as i32 * row_height(self.list) + self.list.frame_height(),
		}
	}

	fn fit_label_column(self) {
		let longest = self
			.labels
			.iter()
			.map(|label| string_width(self.list, &label.load()))
			.max()
			.unwrap_or(0);
		let width = longest + Scale::of(self.parent).pixels(LABEL_GAP);
		self.list
			.send(LVM_SETCOLUMNWIDTH, LABEL_COLUMN, width as isize);
	}

	fn fit_value_column(self) {
		let label_width = self.list.send(LVM_GETCOLUMNWIDTH, LABEL_COLUMN, 0) as i32;
		let value_width = (self.list.client_width() - label_width).max(0);
		self.list
			.send(LVM_SETCOLUMNWIDTH, VALUE_COLUMN, value_width as isize);
	}
}

/// The height of a row of a list view that has rows.
fn row_height(list: Control) -> i32 {
	let mut row = RECT {
		left: LVIR_BOUNDS as i32,
		..Default::default()
	};
	let measured = list.send(LVM_GETITEMRECT, 0, &raw mut row as isize);
	assert_ne!(
		measured, 0,
		"a list view with rows can measure its first one"
	);
	row.bottom - row.top
}

/// The width of `text` in the font of a list view, in pixels.
fn string_width(list: Control, text: &str) -> i32 {
	let text = HSTRING::from(text);
	list.send(LVM_GETSTRINGWIDTHW, 0, text.as_ptr() as isize) as i32
}

/// Shows the rows of a list view in place of the ones shown.
pub fn fill(list: Control, rows: &[Row]) {
	if row_count(list) != rows.len() {
		list.send(LVM_DELETEALLITEMS, 0, 0);
		for position in 0..rows.len() {
			let item = LVITEMW {
				iItem: position as i32,
				..Default::default()
			};
			list.send(LVM_INSERTITEMW, 0, (&raw const item) as isize);
		}
	}
	for (position, (label, value)) in rows.iter().enumerate() {
		set_cell(list, position, LABEL_COLUMN, label);
		set_cell(list, position, VALUE_COLUMN, value);
	}
}

fn row_count(list: Control) -> usize {
	list.send(LVM_GETITEMCOUNT, 0, 0) as usize
}

fn set_cell(list: Control, row: usize, column: usize, text: &str) {
	let text = HSTRING::from(text);
	let item = LVITEMW {
		iSubItem: column as i32,
		pszText: PWSTR(text.as_ptr().cast_mut()),
		..Default::default()
	};
	list.send(LVM_SETITEMTEXTW, row, (&raw const item) as isize);
}

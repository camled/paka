//! A table of labelled values, such as the statistics of an operation.

use std::cell::RefCell;

use paka::report::Mark;
use windows::Win32::Foundation::{HWND, LRESULT, RECT};
use windows::Win32::Graphics::Gdi::HFONT;
use windows::Win32::UI::Controls::{
	CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDDS_SUBITEM, CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW,
	CDRF_NOTIFYSUBITEMDRAW, CDRF_SKIPDEFAULT, LVIR_BOUNDS, LVITEMW, LVM_DELETEALLITEMS,
	LVM_GETCOLUMNWIDTH, LVM_GETITEMCOUNT, LVM_GETITEMRECT, LVM_GETSTRINGWIDTHW, LVM_GETSUBITEMRECT,
	LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETITEMTEXTW, NMCUSTOMDRAW, NMCUSTOMDRAW_DRAW_STAGE,
	NMLVCUSTOMDRAW,
};
use windows::core::{HSTRING, PWSTR};

use crate::controls::{Column, Control, Rectangle, Scale};
use crate::strings::Text;
use crate::theme::{Theme, ValueCell};

const LABEL_COLUMN: usize = 0;
const VALUE_COLUMN: usize = 1;
/// The custom draw stage before a cell of a row is drawn.
const SUBITEM_PREPAINT: NMCUSTOMDRAW_DRAW_STAGE =
	NMCUSTOMDRAW_DRAW_STAGE(CDDS_ITEMPREPAINT.0 | CDDS_SUBITEM.0);
/// Room for the margins of a label and between the longest label and the values,
/// at the design resolution.
const LABEL_GAP: i32 = 12;

/// A label and its value.
pub type Row = (String, String);

/// A label, its value and what the value is marked with, if anything.
#[derive(Clone, PartialEq)]
pub struct Figure {
	pub label: String,
	pub value: String,
	pub mark: Option<Mark>,
}

impl From<Row> for Figure {
	fn from((label, value): Row) -> Self {
		Figure {
			label,
			value,
			mark: None,
		}
	}
}

/// Rows of a label and a value; the labels take the width of the longest, the
/// values the width they leave, and end with an ellipsis when they are longer. A
/// value can have a mark before it, in the colours of the block map.
pub struct Table {
	parent: HWND,
	list: Control,
	/// Every label the rows can have.
	labels: &'static [Text],
	/// The rows shown, whose values the table draws itself.
	figures: RefCell<Vec<Figure>>,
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
			figures: RefCell::default(),
		}
	}

	pub fn set_font(&self, font: HFONT) {
		self.list.set_font(font);
		self.fit_label_column();
	}

	pub fn place(&self, rectangle: Rectangle) {
		self.list.place(rectangle);
		self.fit_value_column();
	}

	/// Shows the figures in place of the ones shown.
	pub fn show(&self, figures: &[Figure]) {
		if *self.figures.borrow() == figures {
			return;
		}
		let shown = self.figures.replace(figures.to_vec());
		self.list.redraw();
		// The values are drawn from the figures; only the labels are cells of the list.
		let has_other_labels = shown
			.iter()
			.map(|figure| &figure.label)
			.ne(figures.iter().map(|figure| &figure.label));
		if has_other_labels {
			resize(self.list, figures.len());
			for (position, figure) in figures.iter().enumerate() {
				set_cell(self.list, position, LABEL_COLUMN, &figure.label);
			}
			// More rows can bring a scroll bar, which narrows the inside of the list.
			self.fit_value_column();
		}
	}

	pub fn row_count(&self) -> usize {
		row_count(self.list)
	}

	/// Answers a custom draw notification of the list of the table, whose values
	/// it draws in the colours of `theme`; `None` for another control.
	pub fn draw_custom(&self, draw: &NMCUSTOMDRAW, theme: &Theme) -> Option<LRESULT> {
		if Control::from(draw.hdr.hwndFrom) != self.list {
			return None;
		}
		// SAFETY: the custom draw notifications of a list view are NMLVCUSTOMDRAW,
		// which begins with the NMCUSTOMDRAW.
		let draw = unsafe { &*std::ptr::from_ref(draw).cast::<NMLVCUSTOMDRAW>() };
		let answer = match draw.nmcd.dwDrawStage {
			CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW,
			CDDS_ITEMPREPAINT => CDRF_NOTIFYSUBITEMDRAW,
			SUBITEM_PREPAINT if draw.iSubItem == VALUE_COLUMN as i32 => {
				self.draw_value(draw, theme);
				CDRF_SKIPDEFAULT
			}
			_ => CDRF_DODEFAULT,
		};
		Some(LRESULT(answer as isize))
	}

	fn draw_value(&self, draw: &NMLVCUSTOMDRAW, theme: &Theme) {
		let row = draw.nmcd.dwItemSpec;
		if let Some(figure) = self.figures.borrow().get(row) {
			theme.draw_value(&ValueCell {
				hdc: draw.nmcd.hdc,
				area: self.value_area(row),
				text: &figure.value,
				mark: figure.mark,
				font: self.list.font(),
				color: draw.clrText,
			});
		}
	}

	/// Where the value of `row` goes, in pixels of the list.
	fn value_area(&self, row: usize) -> RECT {
		let mut area = RECT {
			top: VALUE_COLUMN as i32,
			left: LVIR_BOUNDS as i32,
			..Default::default()
		};
		self.list
			.send(LVM_GETSUBITEMRECT, row, &raw mut area as isize);
		area
	}

	/// The height that shows all the rows, in pixels; none for no rows.
	pub fn fitting_height(&self) -> i32 {
		match self.row_count() {
			0 => 0,
			// The approximate view rectangle of a list view holds a row more than it has.
			count => count as i32 * row_height(self.list) + self.list.frame_height(),
		}
	}

	fn fit_label_column(&self) {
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

	fn fit_value_column(&self) {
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
	resize(list, rows.len());
	for (position, (label, value)) in rows.iter().enumerate() {
		set_cell(list, position, LABEL_COLUMN, label);
		set_cell(list, position, VALUE_COLUMN, value);
	}
}

/// Shows the texts in the first column of a list view in place of the rows shown.
pub fn fill_column(list: Control, texts: impl ExactSizeIterator<Item = impl AsRef<str>>) {
	resize(list, texts.len());
	for (position, text) in texts.enumerate() {
		set_cell(list, position, LABEL_COLUMN, text.as_ref());
	}
}

/// Gives a list view `count` empty rows, unless it has as many.
fn resize(list: Control, count: usize) {
	if row_count(list) == count {
		return;
	}
	list.send(LVM_DELETEALLITEMS, 0, 0);
	for position in 0..count {
		let item = LVITEMW {
			iItem: position as i32,
			..Default::default()
		};
		list.send(LVM_INSERTITEMW, 0, (&raw const item) as isize);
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

//! Labelled input fields the windows are built from.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use windows::Win32::Foundation::HWND;

use crate::controls::{Control, Fonts, Rectangle};
use crate::layout::{Frame, GAP};
use crate::strings::Text;

// Sizes at the design resolution.
const NUMBER_WIDTH: i32 = 50;
pub const SHORT_LABEL_WIDTH: i32 = 56;
const PATH_LABEL_WIDTH: i32 = 80;
const BROWSE_WIDTH: i32 = 32;
const BROWSE_TEXT: &str = "…";
const ID_NONE: u16 = 0;

/// A label and a box for a number.
#[derive(Clone, Copy)]
pub struct NumberField {
	label: Control,
	edit: Control,
}

impl NumberField {
	pub fn new(window: HWND, label: Text, value: &str) -> Self {
		NumberField {
			label: Control::label(window, &label.load()),
			edit: Control::edit(window, value, ID_NONE),
		}
	}

	pub fn set_fonts(self, fonts: Fonts) {
		self.label.set_font(fonts.text);
		self.edit.set_font(fonts.text);
	}

	pub fn set_enabled(self, is_enabled: bool) {
		self.edit.set_enabled(is_enabled);
	}

	/// Places the field in the row at `y` from `x`; returns where the next one goes.
	pub fn place(self, frame: &Frame, x: i32, y: i32) -> i32 {
		self.label.place(frame.label(x, y, SHORT_LABEL_WIDTH));
		let x = x + frame.pixels(SHORT_LABEL_WIDTH);
		self.edit.place(frame.cell(x, y, NUMBER_WIDTH));
		x + frame.pixels(NUMBER_WIDTH + 2 * GAP)
	}

	/// The number typed in; `not_number` tells the user what is wrong otherwise.
	pub fn value<T: FromStr>(self, not_number: Text) -> Result<T, Box<dyn Error>> {
		let parsed = self.edit.text().trim().parse();
		parsed.map_err(|_| not_number.load().into())
	}
}

/// A label, a box for a path and a button that lets the user choose the path.
#[derive(Clone, Copy)]
pub struct PathField {
	label: Control,
	edit: Control,
	browse: Control,
}

impl PathField {
	/// `browse_id` is the command the button sends.
	pub fn new(window: HWND, label: Text, path: &Path, browse_id: u16) -> Self {
		PathField {
			label: Control::label(window, &label.load()),
			edit: Control::edit(window, &path.to_string_lossy(), ID_NONE),
			browse: Control::button(window, BROWSE_TEXT, browse_id),
		}
	}

	pub fn set_fonts(self, fonts: Fonts) {
		for control in [self.label, self.edit, self.browse] {
			control.set_font(fonts.text);
		}
	}

	pub fn set_enabled(self, is_enabled: bool) {
		self.edit.set_enabled(is_enabled);
		self.browse.set_enabled(is_enabled);
	}

	/// Places the field across the whole row at `y`.
	pub fn place(self, frame: &Frame, y: i32) {
		self.label
			.place(frame.label(frame.left, y, PATH_LABEL_WIDTH));
		let browse = frame.cell(frame.right - frame.pixels(BROWSE_WIDTH), y, BROWSE_WIDTH);
		let x = frame.left + frame.pixels(PATH_LABEL_WIDTH);
		self.edit.place(Rectangle {
			width: browse.x - frame.pixels(GAP) - x,
			..frame.cell(x, y, 0)
		});
		self.browse.place(browse);
	}

	pub fn path(self) -> PathBuf {
		PathBuf::from(self.edit.text().trim())
	}

	pub fn set_path(self, path: &Path) {
		self.edit.set_text(&path.to_string_lossy());
	}
}

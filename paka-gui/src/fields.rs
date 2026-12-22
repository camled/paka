//! Input fields with their labels, which the windows are built from.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use paka::{Password, default_threads};
use windows::Win32::Foundation::HWND;

use crate::controls::{
	CHECK_BOX_GAP, CHECK_BOX_SIZE, Control, Fonts, ID_NONE, TIP_MARK_GAP, TIP_MARK_SIZE,
};
use crate::layout::{Frame, GAP, SECTION_GAP};
use crate::strings::Text;

// Sizes at the design resolution.
/// The narrowest drop-down list, so that short lists line up.
const CHOICE_WIDTH: i32 = 60;
/// Room for the arrow of a drop-down list and the margins around its value.
const CHOICE_ARROW_ROOM: i32 = 32;
const BROWSE_WIDTH: i32 = 28;
const PASSWORD_WIDTH: i32 = 160;
const BROWSE_TEXT: &str = "…";

/// Values to pick one of, by their names.
pub struct Choices<T> {
	pub values: Vec<T>,
	pub name: fn(T) -> String,
	/// The value picked until the user picks another; one of the values.
	pub picked: T,
}

impl<T: PartialEq> Choices<T> {
	/// Picks `value` if it is one of the values; keeps the value picked otherwise.
	pub fn picking(self, value: T) -> Self {
		match self.values.contains(&value) {
			true => Choices {
				picked: value,
				..self
			},
			false => self,
		}
	}
}

impl Choices<usize> {
	/// Numbers of threads from one to [`default_threads`], which is picked.
	pub fn threads() -> Self {
		let threads = default_threads();
		Choices {
			values: (1..=threads).collect(),
			name: |count| count.to_string(),
			picked: threads,
		}
	}
}

/// A label and a drop-down list right of it to pick a value from.
pub struct ChoiceField<T> {
	label: Control,
	list: Control,
	values: Vec<T>,
	/// The position of the value while the list shows another text in its place.
	kept: Cell<Option<usize>>,
}

impl<T: Copy + PartialEq> ChoiceField<T> {
	/// `id` is the command the list sends when the user picks a value.
	pub fn new(window: HWND, label: Text, choices: Choices<T>, id: u16) -> Self {
		let names: Vec<String> = choices
			.values
			.iter()
			.map(|&value| (choices.name)(value))
			.collect();
		let field = ChoiceField {
			label: Control::label(window, &label.load()),
			list: Control::choice(window, id, &names),
			values: choices.values,
			kept: Cell::new(None),
		};
		field.set_value(choices.picked);
		field
	}

	pub fn set_fonts(&self, fonts: &Fonts) {
		self.label.set_font(fonts.text);
		self.list.set_font(fonts.text);
	}

	pub fn set_enabled(&self, is_enabled: bool) {
		self.list.set_enabled(is_enabled);
	}

	/// Places the field in the row at `y` from `x`; returns where the next field
	/// goes.
	pub fn place(&self, frame: &Frame, x: i32, y: i32) -> i32 {
		self.place_list_at(frame, x + self.label_width(frame), y)
	}

	/// Places the field in the row at `y` with its list at `list_x`, in line with
	/// the fields above and below, and its label right before it; returns where
	/// the next field goes.
	pub fn place_list_at(&self, frame: &Frame, list_x: i32, y: i32) -> i32 {
		frame.place_label_before(self.label, list_x, y);
		let list_width = self.list_width(frame);
		self.list.place_choice(frame.cell(list_x, y, list_width));
		list_x + list_width + frame.pixels(SECTION_GAP)
	}

	/// The width of the label with the gap before the list.
	pub fn label_width(&self, frame: &Frame) -> i32 {
		frame.label_width(self.label)
	}

	/// The width of the field: its label and its list.
	pub fn width(&self, frame: &Frame) -> i32 {
		self.label_width(frame) + self.list_width(frame)
	}

	/// The width of the list: wide enough for its longest value.
	fn list_width(&self, frame: &Frame) -> i32 {
		let fitting_width = self.list.widest_choice_width() + frame.pixels(CHOICE_ARROW_ROOM);
		frame.pixels(CHOICE_WIDTH).max(fitting_width)
	}

	pub fn value(&self) -> T {
		let position = self.kept.get().unwrap_or_else(|| self.list.picked());
		self.values[position]
	}

	/// Shows `text` in place of the value, which the field keeps: the value is not
	/// the user's to choose.
	pub fn show_instead(&self, text: &str) {
		match self.kept.get() {
			Some(_) => self.list.remove_choice(self.values.len()),
			None => self.kept.set(Some(self.list.picked())),
		}
		self.list.add_choice(text);
		self.list.pick(self.values.len());
	}

	/// Shows the value kept while the list showed another text.
	pub fn show_value(&self) {
		if let Some(position) = self.kept.take() {
			self.list.remove_choice(self.values.len());
			self.list.pick(position);
		}
	}

	/// Picks `value`, which is one of the values of the list.
	pub fn set_value(&self, value: T) {
		let position = self.values.iter().position(|&each| each == value);
		self.list
			.pick(position.expect("a value picked is one of the values"));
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

	pub fn set_fonts(self, fonts: &Fonts) {
		for control in [self.label, self.edit, self.browse] {
			control.set_font(fonts.text);
		}
	}

	pub fn set_enabled(self, is_enabled: bool) {
		self.edit.set_enabled(is_enabled);
		self.browse.set_enabled(is_enabled);
	}

	/// The width of the label with the gap before the box.
	pub fn label_width(self, frame: &Frame) -> i32 {
		frame.label_width(self.label)
	}

	/// Places the field in the row at `y` up to the right edge, its box at `box_x`,
	/// in line with the fields below, and its label right before it.
	pub fn place(self, frame: &Frame, box_x: i32, y: i32) {
		frame.place_label_before(self.label, box_x, y);
		let browse_width = frame.pixels(BROWSE_WIDTH);
		let browse = frame.cell(frame.right - browse_width, y, browse_width);
		self.edit
			.place(frame.cell(box_x, y, browse.x - frame.pixels(GAP) - box_x));
		self.browse.place(browse);
	}

	pub fn path(self) -> PathBuf {
		PathBuf::from(self.edit.text().trim())
	}

	pub fn set_path(self, path: &Path) {
		self.edit.set_text(&path.to_string_lossy());
	}
}

/// A label and a box right of it for a password, which is not shown.
#[derive(Clone, Copy)]
pub struct PasswordField {
	label: Control,
	edit: Control,
}

impl PasswordField {
	pub fn new(window: HWND, label: Text) -> Self {
		PasswordField {
			label: Control::label(window, &label.load()),
			edit: Control::password(window),
		}
	}

	pub fn set_fonts(self, fonts: &Fonts) {
		self.label.set_font(fonts.text);
		self.edit.set_font(fonts.text);
	}

	pub fn set_enabled(self, is_enabled: bool) {
		self.edit.set_enabled(is_enabled);
	}

	/// The width of the label with the gap before the box.
	pub fn label_width(self, frame: &Frame) -> i32 {
		frame.label_width(self.label)
	}

	/// Places the field in the row at `y` with its box at `box_x`, in line with the
	/// fields above, and its label right before it; returns where the next field goes.
	pub fn place_box_at(self, frame: &Frame, box_x: i32, y: i32) -> i32 {
		frame.place_label_before(self.label, box_x, y);
		let width = frame.pixels(PASSWORD_WIDTH);
		self.edit.place(frame.cell(box_x, y, width));
		box_x + width + frame.pixels(SECTION_GAP)
	}

	/// The password typed; `None` while the box is empty.
	pub fn password(self) -> Option<Password> {
		Password::new(self.edit.text())
	}
}

/// A check box with a tip that tells what ticking it does.
#[derive(Clone, Copy)]
pub struct CheckBoxField {
	check_box: Control,
}

impl CheckBoxField {
	/// `id` is the command the check box sends when it is clicked.
	pub fn new(window: HWND, label: Text, tip: Text, id: u16) -> Self {
		CheckBoxField {
			check_box: Control::check_box(window, &label.load(), &tip.load(), id),
		}
	}

	pub fn set_fonts(self, fonts: &Fonts) {
		self.check_box.set_font(fonts.text);
	}

	pub fn set_enabled(self, is_enabled: bool) {
		self.check_box.set_enabled(is_enabled);
	}

	/// Places the field in the row at `y`, from `x`; returns where the next field
	/// goes.
	pub fn place(self, frame: &Frame, x: i32, y: i32) -> i32 {
		let marks = frame.pixels(CHECK_BOX_SIZE + CHECK_BOX_GAP + TIP_MARK_GAP + TIP_MARK_SIZE);
		let width = marks + self.check_box.text_width();
		self.check_box.place(frame.cell(x, y, width));
		x + width + frame.pixels(SECTION_GAP)
	}

	pub fn is_checked(self) -> bool {
		self.check_box.is_checked()
	}

	pub fn set_checked(self, is_checked: bool) {
		self.check_box.set_checked(is_checked);
	}
}

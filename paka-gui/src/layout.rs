//! Placing controls inside the client area of a window.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::controls::{Control, Rectangle, Scale};

// Sizes at the design resolution.
pub const MARGIN: i32 = 10;
/// Between controls that belong together.
pub const GAP: i32 = 6;
/// Between groups of controls.
pub const SECTION_GAP: i32 = 10;
pub const ROW_HEIGHT: i32 = 24;
pub const LABEL_HEIGHT: i32 = 16;
/// Between a label and the control below it.
const LABEL_GAP: i32 = 3;
/// Room on either side of the text of a button.
const BUTTON_PADDING: i32 = 12;
/// Height of a label with the control below it.
pub const FIELD_HEIGHT: i32 = LABEL_HEIGHT + LABEL_GAP + ROW_HEIGHT;

/// The client area of a window less the margins, in pixels.
pub struct Frame {
	scale: Scale,
	pub left: i32,
	pub right: i32,
	pub top: i32,
	pub bottom: i32,
}

impl Frame {
	pub fn of(window: HWND, scale: Scale) -> Self {
		let mut client = RECT::default();
		// SAFETY: the window is live and the rectangle is a live variable.
		unsafe { GetClientRect(window, &mut client) }.expect("a live window has a size");
		let margin = scale.pixels(MARGIN);
		Frame {
			scale,
			left: margin,
			right: client.right - margin,
			top: margin,
			bottom: client.bottom - margin,
		}
	}

	pub fn pixels(&self, size: i32) -> i32 {
		self.scale.pixels(size)
	}

	pub fn width(&self) -> i32 {
		self.right - self.left
	}

	/// The whole width, at the given height.
	pub fn span(&self, y: i32, height: i32) -> Rectangle {
		Rectangle {
			x: self.left,
			y,
			width: self.width(),
			height,
		}
	}

	/// One row high and `width` pixels wide.
	pub fn cell(&self, x: i32, y: i32, width: i32) -> Rectangle {
		Rectangle {
			x,
			y,
			width,
			height: self.pixels(ROW_HEIGHT),
		}
	}

	/// A label `width` pixels wide at `y`.
	pub fn label(&self, x: i32, y: i32, width: i32) -> Rectangle {
		Rectangle {
			x,
			y,
			width,
			height: self.pixels(LABEL_HEIGHT),
		}
	}

	/// Where the control below a label at `y` begins.
	pub fn below_label(&self, y: i32) -> i32 {
		y + self.pixels(LABEL_HEIGHT + LABEL_GAP)
	}

	/// The width of `button` that fits its text.
	pub fn button_width(&self, button: Control) -> i32 {
		button.text_width() + 2 * self.pixels(BUTTON_PADDING)
	}

	/// Buttons in a row ending at the right edge, in the given order.
	pub fn buttons_at_right(&self, y: i32, buttons: &[Control]) {
		let gap = self.pixels(GAP);
		let mut right = self.right;
		for &button in buttons.iter().rev() {
			let width = self.button_width(button);
			button.place(self.cell(right - width, y, width));
			right -= width + gap;
		}
	}
}

//! Placing controls in rows inside the client area of a window.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::controls::{Rectangle, Scale};

// Sizes at the design resolution.
pub const MARGIN: i32 = 10;
pub const GAP: i32 = 8;
pub const ROW_HEIGHT: i32 = 26;
pub const LABEL_HEIGHT: i32 = 18;
/// How far below the top of its row a label sits to line up with an edit box.
const LABEL_DROP: i32 = 5;
pub const BUTTON_WIDTH: i32 = 130;

/// The client area of a window less the margins, in pixels.
pub struct Frame {
	pub scale: Scale,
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

	/// One row high and `width` design units wide.
	pub fn cell(&self, x: i32, y: i32, width: i32) -> Rectangle {
		Rectangle {
			x,
			y,
			width: self.pixels(width),
			height: self.pixels(ROW_HEIGHT),
		}
	}

	/// A label lined up with the edit boxes of the row that starts at `y`.
	pub fn label(&self, x: i32, y: i32, width: i32) -> Rectangle {
		Rectangle {
			x,
			y: y + self.pixels(LABEL_DROP),
			width: self.pixels(width),
			height: self.pixels(LABEL_HEIGHT),
		}
	}

	/// A button at the right edge.
	pub fn at_right(&self, y: i32) -> Rectangle {
		self.cell(self.right - self.pixels(BUTTON_WIDTH), y, BUTTON_WIDTH)
	}
}

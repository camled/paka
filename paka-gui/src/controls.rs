//! Thin wrappers over the Win32 controls the window is made of.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
	CLEARTYPE_QUALITY, CreateFontW, DEFAULT_CHARSET, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Controls::{
	LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVCFMT_RIGHT, LVCOLUMNW, LVM_INSERTCOLUMNW,
	LVM_SETEXTENDEDLISTVIEWSTYLE, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_OWNERDATA,
	LVS_REPORT, LVS_SHOWSELALWAYS, PBM_SETRANGE32, PROGRESS_CLASSW, WC_LISTVIEWW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
	BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
	ES_READONLY, GetWindowTextLengthW, GetWindowTextW, HMENU, LBS_NOINTEGRALHEIGHT, MoveWindow,
	SendMessageW, SetWindowTextW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT, WS_BORDER, WS_CHILD,
	WS_EX_CLIENTEDGE, WS_HSCROLL, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// The resolution all sizes in the code are written for.
const DESIGN_DPI: i32 = 96;
const POINTS_PER_INCH: i32 = 72;
const FONT_POINTS: i32 = 9;
/// The progress bar counts in thousandths of the work.
pub const PROGRESS_RANGE: isize = 1000;

/// A rectangle in pixels, relative to the parent window.
#[derive(Clone, Copy)]
pub struct Rectangle {
	pub x: i32,
	pub y: i32,
	pub width: i32,
	pub height: i32,
}

/// A column of the list view.
pub struct Column {
	pub title: String,
	/// Width at the design resolution.
	pub width: i32,
	pub is_right_aligned: bool,
}

/// Converts sizes written for the design resolution to pixels of a window.
#[derive(Clone, Copy)]
pub struct Scale {
	dpi: i32,
}

impl Scale {
	pub fn of(window: HWND) -> Self {
		// SAFETY: the function only reads the window handle; an invalid one gives 0.
		let dpi = unsafe { GetDpiForWindow(window) };
		Scale { dpi: dpi as i32 }
	}

	pub fn pixels(self, size: i32) -> i32 {
		size * self.dpi / DESIGN_DPI
	}

	fn font_height(self) -> i32 {
		-(FONT_POINTS * self.dpi / POINTS_PER_INCH)
	}
}

/// The fonts of the window; they live as long as the process.
#[derive(Clone, Copy)]
pub struct Fonts {
	pub text: HFONT,
	pub fixed_width: HFONT,
}

impl Fonts {
	pub fn new(scale: Scale) -> Self {
		Fonts {
			text: font(scale, w!("Segoe UI")),
			fixed_width: font(scale, w!("Consolas")),
		}
	}
}

fn font(scale: Scale, face: PCWSTR) -> HFONT {
	// SAFETY: `face` is a NUL-terminated literal; the other arguments are plain values.
	unsafe {
		CreateFontW(
			scale.font_height(),
			0,
			0,
			0,
			FW_NORMAL.0 as i32,
			0,
			0,
			0,
			DEFAULT_CHARSET,
			OUT_DEFAULT_PRECIS,
			Default::default(),
			CLEARTYPE_QUALITY,
			0,
			face,
		)
	}
}

/// A child window of the main window.
#[derive(Clone, Copy)]
pub struct Control(HWND);

/// What a new control is made of.
struct Recipe<'a> {
	class: PCWSTR,
	text: &'a str,
	/// Styles besides "visible child".
	style: u32,
	ex_style: WINDOW_EX_STYLE,
	id: u16,
}

impl Control {
	fn create(parent: HWND, recipe: &Recipe) -> Self {
		let style = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | recipe.style);
		let id = HMENU(usize::from(recipe.id) as *mut c_void);
		// SAFETY: the class name and the text are NUL-terminated and outlive the call;
		// the parent is a live window of this thread.
		let window = unsafe {
			CreateWindowExW(
				recipe.ex_style,
				recipe.class,
				&HSTRING::from(recipe.text),
				style,
				0,
				0,
				0,
				0,
				Some(parent),
				Some(id),
				None,
				None,
			)
		};
		Control(window.expect("a standard control can always be created"))
	}

	pub fn label(parent: HWND, text: &str) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("STATIC"),
				text,
				style: 0,
				ex_style: WINDOW_EX_STYLE::default(),
				id: 0,
			},
		)
	}

	pub fn button(parent: HWND, text: &str, id: u16) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("BUTTON"),
				text,
				style: WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
				ex_style: WINDOW_EX_STYLE::default(),
				id,
			},
		)
	}

	/// The button that Enter presses.
	pub fn default_button(parent: HWND, text: &str, id: u16) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("BUTTON"),
				text,
				style: WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
				ex_style: WINDOW_EX_STYLE::default(),
				id,
			},
		)
	}

	pub fn edit(parent: HWND, text: &str, id: u16) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("EDIT"),
				text,
				style: WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
				ex_style: WS_EX_CLIENTEDGE,
				id,
			},
		)
	}

	/// A read-only text box of several lines.
	pub fn report(parent: HWND) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("EDIT"),
				text: "",
				style: WS_VSCROLL.0
					| WS_TABSTOP.0
					| (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
				ex_style: WS_EX_CLIENTEDGE,
				id: 0,
			},
		)
	}

	pub fn list_box(parent: HWND) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("LISTBOX"),
				text: "",
				style: WS_BORDER.0
					| WS_VSCROLL.0
					| WS_HSCROLL.0
					| WS_TABSTOP.0
					| LBS_NOINTEGRALHEIGHT as u32,
				ex_style: WINDOW_EX_STYLE::default(),
				id: 0,
			},
		)
	}

	pub fn progress_bar(parent: HWND) -> Self {
		let bar = Self::create(
			parent,
			&Recipe {
				class: PROGRESS_CLASSW,
				text: "",
				style: 0,
				ex_style: WINDOW_EX_STYLE::default(),
				id: 0,
			},
		);
		bar.send(PBM_SETRANGE32, 0, PROGRESS_RANGE);
		bar
	}

	/// A list view that asks its parent for the text of each row it draws.
	pub fn virtual_list(parent: HWND, id: u16, columns: &[Column]) -> Self {
		let list = Self::create(
			parent,
			&Recipe {
				class: WC_LISTVIEWW,
				text: "",
				style: WS_BORDER.0 | WS_TABSTOP.0 | LVS_REPORT | LVS_OWNERDATA | LVS_SHOWSELALWAYS,
				ex_style: WINDOW_EX_STYLE::default(),
				id,
			},
		);
		let row_style = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize;
		list.send(LVM_SETEXTENDEDLISTVIEWSTYLE, 0, row_style);
		let scale = Scale::of(parent);
		for (position, column) in columns.iter().enumerate() {
			let title = HSTRING::from(&column.title);
			let description = LVCOLUMNW {
				mask: LVCF_TEXT | LVCF_WIDTH | LVCF_FMT,
				fmt: match column.is_right_aligned {
					true => LVCFMT_RIGHT,
					false => LVCFMT_LEFT,
				},
				cx: scale.pixels(column.width),
				pszText: PWSTR(title.as_ptr().cast_mut()),
				..Default::default()
			};
			let description = &raw const description;
			list.send(LVM_INSERTCOLUMNW, position, description as isize);
		}
		list
	}

	pub fn send(self, message: u32, wparam: usize, lparam: isize) -> isize {
		// SAFETY: the control is a live window of this thread; every caller passes
		// the parameters its message requires.
		unsafe { SendMessageW(self.0, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
	}

	pub fn set_font(self, font: HFONT) {
		self.send(WM_SETFONT, font.0 as usize, 0);
	}

	pub fn text(self) -> String {
		// SAFETY: the buffer is as long as the function is told it is.
		unsafe {
			let mut buffer = vec![0; GetWindowTextLengthW(self.0) as usize + 1];
			let len = GetWindowTextW(self.0, &mut buffer);
			String::from_utf16_lossy(&buffer[..len as usize])
		}
	}

	pub fn set_text(self, text: &str) {
		// SAFETY: the text is NUL-terminated and outlives the call.
		let set = unsafe { SetWindowTextW(self.0, &HSTRING::from(text)) };
		set.expect("the text of a live control can be set");
	}

	pub fn set_enabled(self, is_enabled: bool) {
		// SAFETY: the function only takes the window handle and a flag.
		let _was_disabled = unsafe { EnableWindow(self.0, is_enabled) };
	}

	pub fn place(self, rectangle: Rectangle) {
		let Rectangle {
			x,
			y,
			width,
			height,
		} = rectangle;
		// SAFETY: the function only takes the window handle and plain values.
		let moved = unsafe { MoveWindow(self.0, x, y, width.max(0), height.max(0), true) };
		moved.expect("a live control can be moved");
	}
}

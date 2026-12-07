//! Thin wrappers over the Win32 controls the windows are made of.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
	CreateFontIndirectW, FW_SEMIBOLD, HFONT, HGDIOBJ, InvalidateRect, LOGFONTW,
};
use windows::Win32::System::SystemServices::SS_OWNERDRAW;
use windows::Win32::UI::Controls::{
	EM_SETCUEBANNER, HDF_SORTDOWN, HDF_SORTUP, HDI_FORMAT, HDITEMW, HDM_GETITEMCOUNT, HDM_GETITEMW,
	HDM_SETITEMW, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVCFMT_RIGHT, LVCOLUMNW,
	LVIS_SELECTED, LVITEMW, LVM_GETHEADER, LVM_INSERTCOLUMNW, LVM_SETEXTENDEDLISTVIEWSTYLE,
	LVM_SETITEMSTATE, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_EX_INFOTIP,
	LVS_NOCOLUMNHEADER, LVS_OWNERDATA, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, WC_COMBOBOXW,
	WC_LISTVIEWW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
	BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_GETITEMHEIGHT, CB_SETCURSEL,
	CB_SETITEMHEIGHT, CBS_DROPDOWNLIST, CreateWindowExW, ES_AUTOHSCROLL, GWL_STYLE, GWLP_USERDATA,
	GetClientRect, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, HMENU,
	MoveWindow, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SW_HIDE, SW_SHOW, SendMessageW,
	SetWindowLongPtrW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_GETFONT,
	WM_SETFONT, WS_CHILD, WS_EX_CLIENTEDGE, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// The resolution all sizes in the code are written for.
const DESIGN_DPI: i32 = 96;
const ID_NONE: u16 = 0;
/// The identifier of the labels drawn in the muted text colour.
pub const MUTED_LABEL_ID: u16 = 1;
/// The item a drop-down list means by -1: its box, which shows the choice picked.
const SELECTION_FIELD: usize = usize::MAX;
/// The item a list view means by -1: every row.
const ALL_ROWS: usize = usize::MAX;
/// A progress bar counts in thousandths of the work.
pub const PROGRESS_RANGE: isize = 1000;

/// A rectangle in pixels, relative to the parent window.
#[derive(Clone, Copy, Default)]
pub struct Rectangle {
	pub x: i32,
	pub y: i32,
	pub width: i32,
	pub height: i32,
}

/// A column of a list view.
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

	fn dpi(self) -> u32 {
		self.dpi as u32
	}
}

/// The fonts of a window; they live as long as the process.
#[derive(Clone, Copy)]
pub struct Fonts {
	pub text: HFONT,
	/// For headings.
	pub strong: HFONT,
}

impl Fonts {
	/// The font the system gives to messages, as Explorer uses it.
	pub fn new(scale: Scale) -> Self {
		let mut metrics = NONCLIENTMETRICSW {
			cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
			..Default::default()
		};
		// SAFETY: the structure is as long as it says and outlives the call.
		let read = unsafe {
			SystemParametersInfoForDpi(
				SPI_GETNONCLIENTMETRICS.0,
				metrics.cbSize,
				Some((&raw mut metrics).cast()),
				0,
				scale.dpi(),
			)
		};
		read.expect("the system tells its fonts");
		let text = metrics.lfMessageFont;
		let strong = LOGFONTW {
			lfWeight: FW_SEMIBOLD.0 as i32,
			..text
		};
		// SAFETY: the descriptions are live variables.
		unsafe {
			Fonts {
				text: CreateFontIndirectW(&text),
				strong: CreateFontIndirectW(&strong),
			}
		}
	}
}

/// A child window of a top-level window.
#[derive(Clone, Copy)]
pub struct Control(HWND);

impl From<HWND> for Control {
	fn from(window: HWND) -> Self {
		Control(window)
	}
}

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
				id: ID_NONE,
			},
		)
	}

	/// A label in the muted text colour, for what matters less.
	pub fn muted_label(parent: HWND, text: &str) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("STATIC"),
				text,
				style: 0,
				ex_style: WINDOW_EX_STYLE::default(),
				id: MUTED_LABEL_ID,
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

	/// An empty edit box that shows `cue` until the user types.
	pub fn search_box(parent: HWND, cue: &str, id: u16) -> Self {
		let search = Self::edit(parent, "", id);
		let cue = HSTRING::from(cue);
		search.send(EM_SETCUEBANNER, 0, cue.as_ptr() as isize);
		search
	}

	/// A thin bar the theme draws, filled as far as [`Control::set_progress`] says.
	pub fn progress_bar(parent: HWND) -> Self {
		Self::create(
			parent,
			&Recipe {
				class: w!("STATIC"),
				text: "",
				style: SS_OWNERDRAW.0,
				ex_style: WINDOW_EX_STYLE::default(),
				id: ID_NONE,
			},
		)
	}

	/// A drop-down list to pick one of `choices` from, the first of them picked.
	pub fn choice(parent: HWND, id: u16, choices: &[String]) -> Self {
		let choice = Self::create(
			parent,
			&Recipe {
				class: WC_COMBOBOXW,
				text: "",
				style: WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32,
				ex_style: WINDOW_EX_STYLE::default(),
				id,
			},
		);
		for text in choices {
			let text = HSTRING::from(text);
			choice.send(CB_ADDSTRING, 0, text.as_ptr() as isize);
		}
		choice.send(CB_SETCURSEL, 0, 0);
		choice
	}

	/// The position of the choice picked in a drop-down list.
	pub fn picked(self) -> usize {
		self.send(CB_GETCURSEL, 0, 0) as usize
	}

	/// A list view that asks its parent for the text of each row it draws, and for
	/// a tip about the row the mouse rests on.
	pub fn virtual_list(parent: HWND, id: u16, columns: &[Column]) -> Self {
		let style = LVS_OWNERDATA | LVS_SHOWSELALWAYS;
		let list = Self::list_view(parent, id, style, columns);
		let tips = LVS_EX_INFOTIP as usize;
		list.send(LVM_SETEXTENDEDLISTVIEWSTYLE, tips, tips as isize);
		list
	}

	/// A list view of rows given in advance, under column titles.
	pub fn titled_table(parent: HWND, columns: &[Column]) -> Self {
		Self::list_view(parent, ID_NONE, LVS_SINGLESEL, columns)
	}

	/// A list view of rows given in advance, without column titles.
	pub fn table(parent: HWND, columns: &[Column]) -> Self {
		let style = LVS_NOCOLUMNHEADER | LVS_SINGLESEL;
		Self::list_view(parent, ID_NONE, style, columns)
	}

	fn list_view(parent: HWND, id: u16, style: u32, columns: &[Column]) -> Self {
		let list = Self::create(
			parent,
			&Recipe {
				class: WC_LISTVIEWW,
				text: "",
				style: WS_TABSTOP.0 | LVS_REPORT | style,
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

	/// Shows an arrow in the title of the column a list view is ordered by,
	/// pointing up for ascending order, and none in the other titles.
	pub fn mark_sorted_column(self, sorted: usize, is_descending: bool) {
		let arrow = match is_descending {
			true => HDF_SORTDOWN,
			false => HDF_SORTUP,
		};
		let header = Control(HWND(self.send(LVM_GETHEADER, 0, 0) as *mut c_void));
		for column in 0..header.send(HDM_GETITEMCOUNT, 0, 0).max(0) as usize {
			let mut title = HDITEMW {
				mask: HDI_FORMAT,
				..Default::default()
			};
			header.send(HDM_GETITEMW, column, &raw mut title as isize);
			let without_arrow = title.fmt.0 & !(HDF_SORTUP.0 | HDF_SORTDOWN.0);
			title.fmt.0 = match column == sorted {
				true => without_arrow | arrow.0,
				false => without_arrow,
			};
			header.send(HDM_SETITEMW, column, &raw const title as isize);
		}
	}

	/// Selects a row of a list view, keeping the rows selected before.
	pub fn select(self, row: usize) {
		let state = LVITEMW {
			stateMask: LVIS_SELECTED,
			state: LVIS_SELECTED,
			..Default::default()
		};
		self.send(LVM_SETITEMSTATE, row, &raw const state as isize);
	}

	/// Clears the selection of a list view.
	pub fn deselect_all(self) {
		let state = LVITEMW {
			stateMask: LVIS_SELECTED,
			..Default::default()
		};
		self.send(LVM_SETITEMSTATE, ALL_ROWS, &raw const state as isize);
	}

	pub fn send(self, message: u32, wparam: usize, lparam: isize) -> isize {
		// SAFETY: the control is a live window of this thread; every caller passes
		// the parameters its message requires.
		unsafe { SendMessageW(self.0, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
	}

	pub fn set_font(self, font: HFONT) {
		self.send(WM_SETFONT, font.0 as usize, 0);
	}

	pub fn font(self) -> HGDIOBJ {
		HGDIOBJ(self.send(WM_GETFONT, 0, 0) as *mut c_void)
	}

	/// The window styles of the control.
	pub fn style(self) -> i32 {
		// SAFETY: the function only reads a value of the control.
		unsafe { GetWindowLongPtrW(self.0, GWL_STYLE) as i32 }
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

	pub fn set_visible(self, is_visible: bool) {
		let command = if is_visible { SW_SHOW } else { SW_HIDE };
		// SAFETY: the function only takes the window handle and a command.
		let _was_visible = unsafe { ShowWindow(self.0, command) };
	}

	/// Fills a progress bar up to `fraction`, from 0 to 1.
	pub fn set_progress(self, fraction: f64) {
		let done = (fraction.clamp(0.0, 1.0) * PROGRESS_RANGE as f64) as isize;
		// SAFETY: the control is a live window of this thread; the theme reads the
		// value when it draws the bar.
		unsafe {
			SetWindowLongPtrW(self.0, GWLP_USERDATA, done);
			let _invalidated = InvalidateRect(Some(self.0), None, false);
		}
	}

	/// Width of the inside of the control, without its border and scroll bar.
	pub fn client_width(self) -> i32 {
		let mut client = RECT::default();
		// SAFETY: the structure outlives the call.
		let measured = unsafe { GetClientRect(self.0, &mut client) };
		measured.expect("a live control can be measured");
		client.right
	}

	/// Places a drop-down list; its box takes the height of the rectangle.
	pub fn place_choice(self, rectangle: Rectangle) {
		self.place(rectangle);
		let border = self.window_height() - self.send(CB_GETITEMHEIGHT, SELECTION_FIELD, 0) as i32;
		let item_height = (rectangle.height - border) as isize;
		self.send(CB_SETITEMHEIGHT, SELECTION_FIELD, item_height);
	}

	fn window_height(self) -> i32 {
		let mut area = RECT::default();
		// SAFETY: the structure outlives the call.
		let measured = unsafe { GetWindowRect(self.0, &mut area) };
		measured.expect("a live control can be measured");
		area.bottom - area.top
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

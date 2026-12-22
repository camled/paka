//! Thin wrappers over the Win32 controls the windows are made of.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
	CreateFontIndirectW, DeleteObject, FW_SEMIBOLD, GetDC, GetTextExtentPoint32W, HFONT, HGDIOBJ,
	InvalidateRect, LOGFONTW, ReleaseDC, SelectObject,
};
use windows::Win32::System::SystemServices::SS_OWNERDRAW;
use windows::Win32::UI::Controls::{
	BST_CHECKED, BST_UNCHECKED, CCS_NODIVIDER, CCS_NOPARENTALIGN, CCS_NORESIZE, EM_SETCUEBANNER,
	HDF_SORTDOWN, HDF_SORTUP, HDI_FORMAT, HDITEMW, HDM_GETITEMCOUNT, HDM_GETITEMW, HDM_SETITEMW,
	HDN_ITEMCHANGEDW, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVCFMT_RIGHT, LVCOLUMNW,
	LVIS_FOCUSED, LVIS_SELECTED, LVITEMW, LVM_DELETECOLUMN, LVM_ENSUREVISIBLE, LVM_GETHEADER,
	LVM_INSERTCOLUMNW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVS_EX_DOUBLEBUFFER,
	LVS_EX_FULLROWSELECT, LVS_EX_LABELTIP, LVS_NOCOLUMNHEADER, LVS_OWNERDATA, LVS_REPORT,
	LVS_SHAREIMAGELISTS, LVS_SHOWSELALWAYS, LVS_SINGLESEL, NMHDR, TB_BUTTONSTRUCTSIZE, TBBUTTON,
	TBSTYLE_CUSTOMERASE, TBSTYLE_FLAT, TBSTYLE_LIST, TOOLBARCLASSNAMEW, TOOLTIPS_CLASSW,
	TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTS_ALWAYSTIP, TTS_NOPREFIX,
	TTTOOLINFOW, WC_COMBOBOXW, WC_LISTVIEWW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::{
	DefSubclassProc, RemoveWindowSubclass, SHACF_AUTOAPPEND_FORCE_OFF, SHACF_AUTOSUGGEST_FORCE_OFF,
	SHAutoComplete, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
	BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING,
	CB_DELETESTRING, CB_GETCOUNT, CB_GETCURSEL, CB_GETITEMHEIGHT, CB_GETLBTEXT, CB_GETLBTEXTLEN,
	CB_SETCURSEL, CB_SETITEMHEIGHT, CBS_DROPDOWNLIST, CW_USEDEFAULT, CreateWindowExW,
	ES_AUTOHSCROLL, ES_PASSWORD, GWL_STYLE, GetClientRect, GetParent, GetWindowLongPtrW,
	GetWindowRect, GetWindowTextLengthW, GetWindowTextW, HMENU, MoveWindow, NONCLIENTMETRICSW,
	SBM_SETSCROLLINFO, SBS_VERT, SCROLLINFO, SIF_PAGE, SIF_POS, SIF_RANGE, SPI_GETNONCLIENTMETRICS,
	SW_HIDE, SW_SHOW, SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
	WM_GETFONT, WM_NCDESTROY, WM_NOTIFY, WM_SETFONT, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE,
	WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// What a scroll bar shows, in pixels: the height of the whole, how much of it is
/// in sight and how much lies above that.
pub struct Scroll {
	pub whole: i32,
	pub visible: i32,
	pub position: i32,
}

/// The resolution all sizes in the code are written for.
const DESIGN_DPI: i32 = 96;
/// The identifier of the controls that send no commands.
pub const ID_NONE: u16 = 0;
/// The identifier of the labels drawn in the muted text colour; none of those
/// that Enter and Escape stand for in a dialog.
pub const MUTED_LABEL_ID: u16 = 80;
/// The item a drop-down list means by -1: its box, which shows the choice picked.
const SELECTION_FIELD: usize = usize::MAX;
/// The item a list view means by -1: every row.
const ALL_ROWS: usize = usize::MAX;
/// The side of the box of a check box, at the design resolution.
pub const CHECK_BOX_SIZE: i32 = 16;
/// Between the box of a check box and its label, at the design resolution.
pub const CHECK_BOX_GAP: i32 = 4;
/// The side of the mark after the label of a control that has a tip, at the
/// design resolution.
pub const TIP_MARK_SIZE: i32 = 14;
/// Between a label and the mark of its tip, at the design resolution.
pub const TIP_MARK_GAP: i32 = 5;
/// Width at which a tip wraps, at the design resolution.
const TIP_WIDTH: i32 = 320;
/// The height of the small font, in percent of that of the text.
const SMALL_TEXT_PERCENT: i32 = 90;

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

impl Column {
	/// A left-aligned column without a title; `width` is at the design resolution.
	pub fn untitled(width: i32) -> Self {
		Column {
			title: String::new(),
			width,
			is_right_aligned: false,
		}
	}
}

/// Tells the subclass that passes column changes on from the others of a list
/// view.
const COLUMN_CHANGES_SUBCLASS: usize = 2;

/// Passes a changed column of a list view on to its parent, after the list
/// view took the change in.
unsafe extern "system" fn pass_column_changes(
	list: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
	_subclass: usize,
	_data: usize,
) -> LRESULT {
	// SAFETY: the message goes on to the list view as it came.
	let answer = unsafe { DefSubclassProc(list, message, wparam, lparam) };
	// SAFETY: the list view is live until WM_NCDESTROY is handled; the parameter
	// of WM_NOTIFY points to a notification header, which lives through the call.
	unsafe {
		if message == WM_NCDESTROY {
			let _removed =
				RemoveWindowSubclass(list, Some(pass_column_changes), COLUMN_CHANGES_SUBCLASS);
		}
		if message == WM_NOTIFY
			&& (*(lparam.0 as *const NMHDR)).code == HDN_ITEMCHANGEDW
			&& let Ok(parent) = GetParent(list)
		{
			SendMessageW(parent, WM_NOTIFY, Some(wparam), Some(lparam));
		}
	}
	answer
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

	/// The size at the design resolution that takes so many pixels, to the
	/// nearest.
	pub fn design_size(self, pixels: i32) -> i32 {
		(pixels * DESIGN_DPI + self.dpi / 2) / self.dpi
	}

	fn dpi(self) -> u32 {
		self.dpi as u32
	}
}

/// The fonts of a window, deleted when dropped: the window keeps them until its
/// controls are gone.
pub struct Fonts {
	pub text: HFONT,
	/// For headings.
	pub strong: HFONT,
	/// For the notes of pictures, such as the speeds of the chart.
	pub small: HFONT,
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
		let small = LOGFONTW {
			lfHeight: text.lfHeight * SMALL_TEXT_PERCENT / 100,
			..text
		};
		// SAFETY: the descriptions are live variables.
		unsafe {
			Fonts {
				text: CreateFontIndirectW(&text),
				strong: CreateFontIndirectW(&strong),
				small: CreateFontIndirectW(&small),
			}
		}
	}
}

impl Drop for Fonts {
	fn drop(&mut self) {
		// SAFETY: the fonts were created by `new`, and the controls that showed
		// them are destroyed.
		unsafe {
			let _deleted = DeleteObject(self.text.into());
			let _deleted = DeleteObject(self.strong.into());
			let _deleted = DeleteObject(self.small.into());
		}
	}
}

/// A child window of a top-level window.
#[derive(Clone, Copy, PartialEq, Eq)]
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

impl<'a> Recipe<'a> {
	/// A control of `class` showing `text`, with no other styles, that sends no
	/// commands.
	fn new(class: PCWSTR, text: &'a str) -> Self {
		Recipe {
			class,
			text,
			style: 0,
			ex_style: WINDOW_EX_STYLE::default(),
			id: ID_NONE,
		}
	}

	/// A button of `kind`, one of the `BS_` styles, that Tab stops at.
	fn button(text: &'a str, kind: i32, id: u16) -> Self {
		Recipe {
			style: WS_TABSTOP.0 | kind as u32,
			id,
			..Recipe::new(w!("BUTTON"), text)
		}
	}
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
		Self::create(parent, &Recipe::new(w!("STATIC"), text))
	}

	/// A label in the muted text colour, for what matters less.
	pub fn muted_label(parent: HWND, text: &str) -> Self {
		let recipe = Recipe {
			id: MUTED_LABEL_ID,
			..Recipe::new(w!("STATIC"), text)
		};
		Self::create(parent, &recipe)
	}

	pub fn button(parent: HWND, text: &str, id: u16) -> Self {
		Self::create(parent, &Recipe::button(text, BS_PUSHBUTTON, id))
	}

	/// The button that Enter presses.
	pub fn default_button(parent: HWND, text: &str, id: u16) -> Self {
		Self::create(parent, &Recipe::button(text, BS_DEFPUSHBUTTON, id))
	}

	/// A check box the user ticks and clears, with a tip that tells what ticking it
	/// does; the theme draws it, marked as having a tip.
	pub fn check_box(parent: HWND, text: &str, tip: &str, id: u16) -> Self {
		let check_box = Self::create(parent, &Recipe::button(text, BS_AUTOCHECKBOX, id));
		check_box.add_tip(parent, tip);
		check_box
	}

	/// Shows `tip` while the mouse rests on the control.
	fn add_tip(self, parent: HWND, tip: &str) {
		let style = WINDOW_STYLE(WS_POPUP.0 | TTS_ALWAYSTIP | TTS_NOPREFIX);
		// SAFETY: the class name is static; the parent, which owns the tip window
		// and destroys it with itself, is a live window of this thread.
		let tips = unsafe {
			CreateWindowExW(
				WS_EX_TOPMOST,
				TOOLTIPS_CLASSW,
				PCWSTR::null(),
				style,
				CW_USEDEFAULT,
				CW_USEDEFAULT,
				CW_USEDEFAULT,
				CW_USEDEFAULT,
				Some(parent),
				None,
				None,
				None,
			)
		};
		let tips = Control(tips.expect("a tip window can always be created"));
		let text = HSTRING::from(tip);
		let tool = TTTOOLINFOW {
			cbSize: size_of::<TTTOOLINFOW>() as u32,
			uFlags: TTF_IDISHWND | TTF_SUBCLASS,
			hwnd: parent,
			uId: self.0.0 as usize,
			lpszText: PWSTR(text.as_ptr().cast_mut()),
			..Default::default()
		};
		// The tip window keeps a copy of the text.
		tips.send(TTM_ADDTOOLW, 0, &raw const tool as isize);
		let width = Scale::of(parent).pixels(TIP_WIDTH) as isize;
		tips.send(TTM_SETMAXTIPWIDTH, 0, width);
	}

	pub fn is_checked(self) -> bool {
		self.send(BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize
	}

	pub fn set_checked(self, is_checked: bool) {
		let state = match is_checked {
			true => BST_CHECKED,
			false => BST_UNCHECKED,
		};
		self.send(BM_SETCHECK, state.0 as usize, 0);
	}

	pub fn edit(parent: HWND, text: &str, id: u16) -> Self {
		let recipe = Recipe {
			id,
			..Recipe::new(w!("EDIT"), text)
		};
		Self::edit_box(parent, recipe)
	}

	/// An empty edit box that does not show what the user types.
	pub fn password(parent: HWND) -> Self {
		let recipe = Recipe {
			style: ES_PASSWORD as u32,
			..Recipe::new(w!("EDIT"), "")
		};
		Self::edit_box(parent, recipe)
	}

	fn edit_box(parent: HWND, recipe: Recipe) -> Self {
		let recipe = Recipe {
			style: WS_TABSTOP.0 | ES_AUTOHSCROLL as u32 | recipe.style,
			ex_style: WS_EX_CLIENTEDGE,
			..recipe
		};
		let edit = Self::create(parent, &recipe);
		// An edit control deletes a word on Ctrl+Backspace only once the shell
		// completes what is typed in it, even when it is told to suggest nothing.
		let no_suggestions = SHACF_AUTOAPPEND_FORCE_OFF | SHACF_AUTOSUGGEST_FORCE_OFF;
		// SAFETY: the control is live and the thread has initialised COM.
		// Without the shell's help the control still works, as it did before.
		let _helped = unsafe { SHAutoComplete(edit.0, no_suggestions) };
		edit
	}

	/// An empty edit box that shows `cue` until the user types.
	pub fn search_box(parent: HWND, cue: &str, id: u16) -> Self {
		let search = Self::edit(parent, "", id);
		let cue = HSTRING::from(cue);
		search.send(EM_SETCUEBANNER, 0, cue.as_ptr() as isize);
		search
	}

	/// An empty toolbar of flat buttons with their texts beside their pictures,
	/// which its parent places, and helps draw from the background up. It leaves
	/// alone the controls created before it that lie over it.
	pub fn toolbar(parent: HWND) -> Self {
		let style = TBSTYLE_FLAT | TBSTYLE_LIST | TBSTYLE_CUSTOMERASE;
		let placement = (CCS_NODIVIDER | CCS_NORESIZE | CCS_NOPARENTALIGN) as u32;
		let recipe = Recipe {
			style: WS_CLIPSIBLINGS.0 | style | placement,
			..Recipe::new(TOOLBARCLASSNAMEW, "")
		};
		let toolbar = Self::create(parent, &recipe);
		toolbar.send(TB_BUTTONSTRUCTSIZE, size_of::<TBBUTTON>(), 0);
		toolbar
	}

	/// A picture the window draws when `WM_DRAWITEM` asks it to.
	pub fn owner_drawn(parent: HWND) -> Self {
		let recipe = Recipe {
			style: SS_OWNERDRAW.0,
			..Recipe::new(w!("STATIC"), "")
		};
		Self::create(parent, &recipe)
	}

	/// A vertical scroll bar, which tells the window of its moves with
	/// `WM_VSCROLL`.
	pub fn scroll_bar(parent: HWND) -> Self {
		let recipe = Recipe {
			style: SBS_VERT as u32,
			..Recipe::new(w!("SCROLLBAR"), "")
		};
		Self::create(parent, &recipe)
	}

	/// A drop-down list to pick one of `choices` from, none of them picked yet.
	pub fn choice(parent: HWND, id: u16, choices: &[String]) -> Self {
		let recipe = Recipe {
			style: WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32,
			id,
			..Recipe::new(WC_COMBOBOXW, "")
		};
		let choice = Self::create(parent, &recipe);
		for text in choices {
			choice.add_choice(text);
		}
		choice
	}

	/// Adds `text` as the last choice of a drop-down list.
	pub fn add_choice(self, text: &str) {
		let text = HSTRING::from(text);
		self.send(CB_ADDSTRING, 0, text.as_ptr() as isize);
	}

	/// Removes the choice at `position` from a drop-down list.
	pub fn remove_choice(self, position: usize) {
		self.send(CB_DELETESTRING, position, 0);
	}

	/// The position of the choice picked in a drop-down list.
	pub fn picked(self) -> usize {
		self.send(CB_GETCURSEL, 0, 0) as usize
	}

	/// Picks the choice at `position` in a drop-down list.
	pub fn pick(self, position: usize) {
		self.send(CB_SETCURSEL, position, 0);
	}

	/// A list view that asks its parent for the text of each row it draws.
	pub fn virtual_list(parent: HWND, id: u16, columns: &[Column]) -> Self {
		// The icons of its rows, if it is given any, are those of the system.
		let style = LVS_OWNERDATA | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS;
		Self::list_view(parent, id, style, columns).with_label_tip()
	}

	/// A list view of rows given in advance, under column titles.
	pub fn titled_table(parent: HWND, columns: &[Column]) -> Self {
		Self::list_view(parent, ID_NONE, LVS_SINGLESEL, columns).with_label_tip()
	}

	/// A list view of rows given in advance, without column titles.
	pub fn table(parent: HWND, columns: &[Column]) -> Self {
		let style = LVS_NOCOLUMNHEADER | LVS_SINGLESEL;
		Self::list_view(parent, ID_NONE, style, columns)
	}

	/// The list view, showing the whole of a text it cuts short when the mouse
	/// rests on it. A list that draws its texts itself cannot have the tip: the list
	/// view measures them, and draws the tip, as if it drew them.
	fn with_label_tip(self) -> Self {
		let tip = LVS_EX_LABELTIP as usize;
		self.send(LVM_SETEXTENDEDLISTVIEWSTYLE, tip, tip as isize);
		self
	}

	fn list_view(parent: HWND, id: u16, style: u32, columns: &[Column]) -> Self {
		let recipe = Recipe {
			style: WS_TABSTOP.0 | LVS_REPORT | style,
			id,
			..Recipe::new(WC_LISTVIEWW, "")
		};
		let list = Self::create(parent, &recipe);
		let row_style = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize;
		list.send(LVM_SETEXTENDEDLISTVIEWSTYLE, 0, row_style);
		list.insert_columns(0, columns);
		list
	}

	/// Makes a list view pass on to its parent the notifications of its column
	/// titles that a column changed, such as its width: the titles tell only
	/// the list view.
	pub fn tell_parent_of_column_changes(self) {
		// SAFETY: the list view is a live window of this thread; the subclass
		// removes itself when the list view is destroyed.
		let _subclassed = unsafe {
			SetWindowSubclass(
				self.0,
				Some(pass_column_changes),
				COLUMN_CHANGES_SUBCLASS,
				0,
			)
		};
	}

	/// Shows after the first column of a list view the columns given, in place of
	/// those it showed there.
	pub fn set_columns_after_first(self, columns: &[Column]) {
		while self.send(LVM_DELETECOLUMN, 1, 0) != 0 {}
		self.insert_columns(1, columns);
	}

	/// Adds columns to a list view, the first of them at the place `first`.
	fn insert_columns(self, first: usize, columns: &[Column]) {
		let scale = Scale::of(self.0);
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
			self.send(LVM_INSERTCOLUMNW, first + position, description as isize);
		}
	}

	/// The titles of the columns of a list view.
	fn header(self) -> Control {
		Control(HWND(self.send(LVM_GETHEADER, 0, 0) as *mut c_void))
	}

	/// How many columns a list view shows.
	pub fn column_count(self) -> usize {
		self.header().send(HDM_GETITEMCOUNT, 0, 0).max(0) as usize
	}

	/// Whether a point of the screen is over the titles of the columns of a list
	/// view.
	pub fn has_titles_at(self, point: POINT) -> bool {
		let mut titles = RECT::default();
		// SAFETY: the structure outlives the call.
		let measured = unsafe { GetWindowRect(self.header().0, &mut titles) };
		measured.is_ok()
			&& (titles.left..titles.right).contains(&point.x)
			&& (titles.top..titles.bottom).contains(&point.y)
	}

	/// Shows an arrow in the title of the column a list view is ordered by, if it
	/// shows that column, pointing up for ascending order, and none in the other
	/// titles.
	pub fn mark_sorted_column(self, sorted: Option<usize>, is_descending: bool) {
		let arrow = match is_descending {
			true => HDF_SORTDOWN,
			false => HDF_SORTUP,
		};
		let header = self.header();
		for column in 0..self.column_count() {
			let mut title = HDITEMW {
				mask: HDI_FORMAT,
				..Default::default()
			};
			header.send(HDM_GETITEMW, column, &raw mut title as isize);
			let without_arrow = title.fmt.0 & !(HDF_SORTUP.0 | HDF_SORTDOWN.0);
			title.fmt.0 = match sorted == Some(column) {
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

	/// Makes a row of a list view the one the keyboard acts on, and scrolls the
	/// list to it.
	pub fn focus_row(self, row: usize) {
		let state = LVITEMW {
			stateMask: LVIS_FOCUSED,
			state: LVIS_FOCUSED,
			..Default::default()
		};
		self.send(LVM_SETITEMSTATE, row, &raw const state as isize);
		self.send(LVM_ENSUREVISIBLE, row, 0);
	}

	/// Gives the control the keyboard.
	pub fn focus(self) {
		// SAFETY: the control is a live window of this thread; if it cannot take
		// the keyboard, the keyboard stays where it was.
		let _had_keyboard = unsafe { SetFocus(Some(self.0)) };
	}

	/// Selects every row of a list view.
	pub fn select_all(self) {
		self.select(ALL_ROWS);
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

	/// Width of the text of the control in its font, in pixels.
	pub fn text_width(self) -> i32 {
		self.wide_width_of(&self.wide_text())
	}

	/// Width of `text` in the font of the control, in pixels.
	pub fn width_of(self, text: &str) -> i32 {
		let text: Vec<u16> = text.encode_utf16().collect();
		self.wide_width_of(&text)
	}

	/// Width of the widest choice of a drop-down list in its font, in pixels.
	pub fn widest_choice_width(self) -> i32 {
		let count = self.send(CB_GETCOUNT, 0, 0).max(0) as usize;
		(0..count)
			.map(|position| self.wide_width_of(&self.choice_text(position)))
			.max()
			.unwrap_or(0)
	}

	fn choice_text(self, position: usize) -> Vec<u16> {
		let len = self.send(CB_GETLBTEXTLEN, position, 0).max(0) as usize;
		let mut buffer = vec![0; len + 1];
		// The list copies the text with its NUL into the buffer, which has room for both.
		let copied = self.send(CB_GETLBTEXT, position, buffer.as_mut_ptr() as isize);
		buffer.truncate(copied.max(0) as usize);
		buffer
	}

	fn wide_width_of(self, text: &[u16]) -> i32 {
		let mut size = SIZE::default();
		// SAFETY: the device context is the control's own, released before the
		// function returns; the font is the control's and outlives the call.
		unsafe {
			let hdc = GetDC(Some(self.0));
			let previous_font = SelectObject(hdc, self.font());
			let _measured = GetTextExtentPoint32W(hdc, text, &mut size);
			SelectObject(hdc, previous_font);
			ReleaseDC(Some(self.0), hdc);
		}
		size.cx
	}

	pub fn text(self) -> String {
		String::from_utf16_lossy(&self.wide_text())
	}

	fn wide_text(self) -> Vec<u16> {
		// SAFETY: the buffer is as long as the function is told it is.
		unsafe {
			let mut buffer = vec![0; GetWindowTextLengthW(self.0) as usize + 1];
			let len = GetWindowTextW(self.0, &mut buffer);
			buffer.truncate(len as usize);
			buffer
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

	/// Shows on a scroll bar what part of the whole is in sight.
	pub fn show_scroll(self, scroll: &Scroll) {
		let info = SCROLLINFO {
			cbSize: size_of::<SCROLLINFO>() as u32,
			fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
			nMin: 0,
			nMax: scroll.whole - 1,
			nPage: scroll.visible as u32,
			nPos: scroll.position,
			nTrackPos: 0,
		};
		// The bar reads the structure before the message returns.
		self.send(SBM_SETSCROLLINFO, 1, &raw const info as isize);
	}

	pub fn set_visible(self, is_visible: bool) {
		let command = if is_visible { SW_SHOW } else { SW_HIDE };
		// SAFETY: the function only takes the window handle and a command.
		let _was_visible = unsafe { ShowWindow(self.0, command) };
	}

	/// Has the control drawn again; the background is left for it to paint.
	pub fn redraw(self) {
		// SAFETY: the control is a live window of this thread.
		let _invalidated = unsafe { InvalidateRect(Some(self.0), None, false) };
	}

	/// Width of the inside of the control, without its border and scroll bar.
	pub fn client_width(self) -> i32 {
		self.client_area().right
	}

	/// What the border and a horizontal scroll bar add to the height of the inside
	/// of the control.
	pub fn frame_height(self) -> i32 {
		self.window_height() - self.client_area().bottom
	}

	/// The inside of the control, without its border and scroll bars.
	pub fn client_area(self) -> RECT {
		let mut client = RECT::default();
		// SAFETY: the structure outlives the call.
		let measured = unsafe { GetClientRect(self.0, &mut client) };
		measured.expect("a live control can be measured");
		client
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

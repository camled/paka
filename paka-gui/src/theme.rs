//! The colours of the windows: light or dark, as the system sets for apps, and
//! switched while the windows are open. Besides choosing the system's dark
//! variants of the controls, the windows draw their buttons and progress bars
//! themselves, which the system offers in light colours only.

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
	CreatePen, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER,
	DeleteObject, DrawTextW, FillRect, HBRUSH, HDC, HGDIOBJ, PS_SOLID, RoundRect, SelectObject,
	SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::{
	CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED,
	CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW, CDRF_SKIPDEFAULT, DRAWITEMSTRUCT, LVM_SETBKCOLOR,
	LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR, NM_CUSTOMDRAW, NMCUSTOMDRAW, ODT_STATIC, SetWindowTheme,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
	BS_DEFPUSHBUTTON, BS_TYPEMASK, EnumChildWindows, GWLP_USERDATA, GetClassNameW, GetClientRect,
	GetDlgCtrlID, GetWindowLongPtrW, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX,
	WM_CTLCOLORSTATIC, WM_DRAWITEM, WM_ERASEBKGND, WM_NOTIFY,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::controls::{Control, MUTED_LABEL_ID, PROGRESS_RANGE, Scale};

/// Where the system keeps whether apps should be light.
const PERSONALIZE_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const APPS_USE_LIGHT_THEME: PCWSTR = w!("AppsUseLightTheme");
/// What WM_SETTINGCHANGE carries when the user switches between light and dark.
const COLOR_SET_CHANGE: &str = "ImmersiveColorSet";
const LONGEST_CLASS_NAME: usize = 256;
/// Identifies the subclass that colours the column titles of list views.
const HEADER_TEXT_SUBCLASS: usize = 1;
// Sizes at the design resolution.
const CORNER_DIAMETER: i32 = 8;
const PROGRESS_THICKNESS: i32 = 4;

/// The colours of one variant of the theme.
#[derive(Clone, Copy)]
pub struct Palette {
	is_dark: bool,
	window: COLORREF,
	/// Buttons.
	surface: COLORREF,
	surface_hot: COLORREF,
	surface_pressed: COLORREF,
	/// Boxes the user types in or picks from.
	field: COLORREF,
	border: COLORREF,
	text: COLORREF,
	muted_text: COLORREF,
	accent: COLORREF,
	accent_hot: COLORREF,
	accent_text: COLORREF,
}

const LIGHT: Palette = Palette {
	is_dark: false,
	window: rgb(0xF3, 0xF3, 0xF3),
	surface: rgb(0xFB, 0xFB, 0xFB),
	surface_hot: rgb(0xF6, 0xF6, 0xF6),
	surface_pressed: rgb(0xEE, 0xEE, 0xEE),
	field: rgb(0xFF, 0xFF, 0xFF),
	border: rgb(0xD6, 0xD6, 0xD6),
	text: rgb(0x1B, 0x1B, 0x1B),
	muted_text: rgb(0x61, 0x61, 0x61),
	accent: rgb(0x00, 0x5F, 0xB8),
	accent_hot: rgb(0x19, 0x6E, 0xBF),
	accent_text: rgb(0xFF, 0xFF, 0xFF),
};

const DARK: Palette = Palette {
	is_dark: true,
	window: rgb(0x20, 0x20, 0x20),
	surface: rgb(0x2D, 0x2D, 0x2D),
	surface_hot: rgb(0x32, 0x32, 0x32),
	surface_pressed: rgb(0x27, 0x27, 0x27),
	field: rgb(0x1C, 0x1C, 0x1C),
	border: rgb(0x3B, 0x3B, 0x3B),
	text: rgb(0xFF, 0xFF, 0xFF),
	muted_text: rgb(0xAB, 0xAB, 0xAB),
	accent: rgb(0x4C, 0xC2, 0xFF),
	accent_hot: rgb(0x48, 0xB1, 0xE8),
	accent_text: rgb(0x00, 0x00, 0x00),
};

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
	COLORREF(red as u32 | (green as u32) << 8 | (blue as u32) << 16)
}

impl Palette {
	/// The variant the system sets for apps; light when it says nothing.
	pub fn of_system() -> Self {
		let mut is_light = 1u32;
		let mut size = size_of::<u32>() as u32;
		// SAFETY: the value is a DWORD, and the buffer is a live DWORD of the size
		// the function is told.
		let read = unsafe {
			RegGetValueW(
				HKEY_CURRENT_USER,
				PERSONALIZE_KEY,
				APPS_USE_LIGHT_THEME,
				RRF_RT_REG_DWORD,
				None,
				Some((&raw mut is_light).cast::<c_void>()),
				Some(&raw mut size),
			)
		};
		match read.is_ok() && is_light == 0 {
			true => DARK,
			false => LIGHT,
		}
	}
}

/// Whether a WM_SETTINGCHANGE message tells that the user switched between
/// light and dark.
pub fn is_color_set_change(lparam: LPARAM) -> bool {
	if lparam.0 == 0 {
		return false;
	}
	// SAFETY: a non-null parameter of WM_SETTINGCHANGE is a NUL-terminated string.
	let area = unsafe { PCWSTR(lparam.0 as *const u16).to_string() };
	area.is_ok_and(|area| area == COLOR_SET_CHANGE)
}

/// A palette with the brushes a window paints with.
pub struct Theme {
	palette: Palette,
	scale: Scale,
	window_brush: Brush,
	field_brush: Brush,
}

impl Theme {
	pub fn new(palette: Palette, scale: Scale) -> Self {
		Theme {
			palette,
			scale,
			window_brush: Brush::new(palette.window),
			field_brush: Brush::new(palette.field),
		}
	}

	/// Colours the title bar of a window and lets its controls draw themselves
	/// in the variant of the palette.
	pub fn apply(&self, window: HWND) {
		let is_dark = BOOL::from(self.palette.is_dark);
		// SAFETY: the attribute is a BOOL of the size the function is told. Systems
		// before Windows 10 20H1 keep a light title bar, which does no harm.
		let _dark_title = unsafe {
			DwmSetWindowAttribute(
				window,
				DWMWA_USE_IMMERSIVE_DARK_MODE,
				(&raw const is_dark).cast::<c_void>(),
				size_of::<BOOL>() as u32,
			)
		};
		let this = LPARAM(&raw const *self as isize);
		// SAFETY: the callback gets the theme back while it is borrowed here.
		let _enumerated = unsafe { EnumChildWindows(Some(window), Some(apply_to_control), this) };
	}

	/// Answers the messages by which a window and its controls ask how to paint;
	/// `None` for the other messages.
	pub fn answer(
		&self,
		window: HWND,
		message: u32,
		wparam: WPARAM,
		lparam: LPARAM,
	) -> Option<LRESULT> {
		let hdc = HDC(wparam.0 as *mut c_void);
		match message {
			WM_ERASEBKGND => Some(self.erase(window, hdc)),
			WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
				Some(self.color_label(hdc, HWND(lparam.0 as *mut c_void)))
			}
			WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => Some(self.color_field(hdc)),
			WM_NOTIFY => {
				// SAFETY: the parameter of WM_NOTIFY points to a notification header,
				// and a custom draw notification begins an NMCUSTOMDRAW.
				let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
				(draw.hdr.code == NM_CUSTOMDRAW && is_button(draw.hdr.hwndFrom))
					.then(|| self.draw_button(draw))
			}
			WM_DRAWITEM => {
				// SAFETY: the parameter of WM_DRAWITEM points to this structure.
				let item = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
				(item.CtlType == ODT_STATIC).then(|| self.draw_progress(item))
			}
			_ => None,
		}
	}

	fn erase(&self, window: HWND, hdc: HDC) -> LRESULT {
		let mut client = RECT::default();
		// SAFETY: the window is live, the rectangle a live variable and the device
		// context the one the message carries.
		unsafe {
			let _measured = GetClientRect(window, &mut client);
			FillRect(hdc, &client, self.window_brush.0);
		}
		LRESULT(1)
	}

	fn color_label(&self, hdc: HDC, label: HWND) -> LRESULT {
		// SAFETY: the function only reads the identifier of the control.
		let is_muted = unsafe { GetDlgCtrlID(label) } == i32::from(MUTED_LABEL_ID);
		let text = match is_muted {
			true => self.palette.muted_text,
			false => self.palette.text,
		};
		self.color_text(hdc, text, self.palette.window);
		LRESULT(self.window_brush.0.0 as isize)
	}

	fn color_field(&self, hdc: HDC) -> LRESULT {
		self.color_text(hdc, self.palette.text, self.palette.field);
		LRESULT(self.field_brush.0.0 as isize)
	}

	fn color_text(&self, hdc: HDC, text: COLORREF, background: COLORREF) {
		// SAFETY: the device context is the one the message carries.
		unsafe {
			SetTextColor(hdc, text);
			SetBkColor(hdc, background);
		}
	}

	/// Draws a button as a rounded box: in the accent colour when Enter presses it.
	fn draw_button(&self, draw: &NMCUSTOMDRAW) -> LRESULT {
		if draw.dwDrawStage != CDDS_PREPAINT {
			return LRESULT(CDRF_DODEFAULT as isize);
		}
		let button = Control::from(draw.hdr.hwndFrom);
		let state = draw.uItemState;
		let palette = &self.palette;
		let is_default = button.style() & BS_TYPEMASK == BS_DEFPUSHBUTTON;
		let is_enabled = !state.contains(CDIS_DISABLED);
		let (fill, text) = match (is_default && is_enabled, state.contains(CDIS_HOT)) {
			(true, false) => (palette.accent, palette.accent_text),
			(true, true) => (palette.accent_hot, palette.accent_text),
			(false, _) if state.contains(CDIS_SELECTED) => (palette.surface_pressed, palette.text),
			(false, true) => (palette.surface_hot, palette.text),
			(false, false) => (palette.surface, palette.text),
		};
		let text = if is_enabled { text } else { palette.muted_text };
		let outline = match state.contains(CDIS_FOCUS) {
			true => palette.text,
			false if is_default && is_enabled => fill,
			false => palette.border,
		};
		let painter = Painter {
			hdc: draw.hdc,
			scale: self.scale,
		};
		painter.fill(&draw.rc, &self.window_brush);
		painter.round_box(&draw.rc, fill, outline);
		painter.text(&draw.rc, &button.text(), button.font(), text);
		LRESULT(CDRF_SKIPDEFAULT as isize)
	}

	/// Draws a progress bar: a thin track, filled from the left in the accent colour.
	fn draw_progress(&self, item: &DRAWITEMSTRUCT) -> LRESULT {
		// SAFETY: the function only reads a value of the control.
		let done = unsafe { GetWindowLongPtrW(item.hwndItem, GWLP_USERDATA) };
		let area = item.rcItem;
		let thickness = self.scale.pixels(PROGRESS_THICKNESS);
		let top = area.top + (area.bottom - area.top - thickness) / 2;
		let track = RECT {
			top,
			bottom: top + thickness,
			..area
		};
		let filled_width = (track.right - track.left) as isize * done / PROGRESS_RANGE;
		let filled = RECT {
			right: track.left + filled_width as i32,
			..track
		};
		let painter = Painter {
			hdc: item.hDC,
			scale: self.scale,
		};
		painter.fill(&area, &self.window_brush);
		painter.round_box(&track, self.palette.border, self.palette.border);
		if filled.right > filled.left {
			painter.round_box(&filled, self.palette.accent, self.palette.accent);
		}
		LRESULT(1)
	}
}

/// Lets a control draw itself in the variant of the palette; called for every
/// control of a window.
unsafe extern "system" fn apply_to_control(control: HWND, theme: LPARAM) -> BOOL {
	// SAFETY: `Theme::apply` passes a reference that outlives the enumeration.
	let theme = unsafe { &*(theme.0 as *const Theme) };
	let palette = &theme.palette;
	let dark = palette.is_dark;
	let class = class_name(control);
	let variant = |light: PCWSTR, dark_variant: PCWSTR| if dark { dark_variant } else { light };
	// SAFETY: the control is a live window of this thread; the theme names are
	// static and NUL-terminated.
	unsafe {
		let _themed = match class.as_str() {
			"SysListView32" => {
				let list = Control::from(control);
				list.send(LVM_SETBKCOLOR, 0, palette.field.0 as isize);
				list.send(LVM_SETTEXTBKCOLOR, 0, palette.field.0 as isize);
				list.send(LVM_SETTEXTCOLOR, 0, palette.text.0 as isize);
				// Setting the subclass again only replaces the colour it carries.
				let _subclassed = SetWindowSubclass(
					control,
					Some(color_header_text),
					HEADER_TEXT_SUBCLASS,
					palette.text.0 as usize,
				);
				SetWindowTheme(
					control,
					variant(w!("Explorer"), w!("DarkMode_Explorer")),
					None,
				)
			}
			"SysHeader32" => SetWindowTheme(
				control,
				variant(w!("ItemsView"), w!("DarkMode_ItemsView")),
				None,
			),
			"Edit" | "ComboBox" if dark => SetWindowTheme(control, w!("DarkMode_CFD"), None),
			"Edit" | "ComboBox" => SetWindowTheme(control, None, None),
			_ => Ok(()),
		};
	}
	true.into()
}

/// Gives the column titles of a list view the text colour, which the dark
/// variant of the header leaves black; `text` is the colour.
unsafe extern "system" fn color_header_text(
	list: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
	_subclass: usize,
	text: usize,
) -> LRESULT {
	if message == WM_NOTIFY {
		// SAFETY: the parameter of WM_NOTIFY points to a notification header, and a
		// custom draw notification begins an NMCUSTOMDRAW.
		let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
		if draw.hdr.code == NM_CUSTOMDRAW && class_name(draw.hdr.hwndFrom) == "SysHeader32" {
			if draw.dwDrawStage == CDDS_PREPAINT {
				return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
			}
			if draw.dwDrawStage == CDDS_ITEMPREPAINT {
				// SAFETY: the device context is the one the header draws the title with.
				unsafe { SetTextColor(draw.hdc, COLORREF(text as u32)) };
				return LRESULT(CDRF_DODEFAULT as isize);
			}
		}
	}
	// SAFETY: the message goes on to the list view as it came.
	unsafe { DefSubclassProc(list, message, wparam, lparam) }
}

fn class_name(window: HWND) -> String {
	let mut name = [0; LONGEST_CLASS_NAME];
	// SAFETY: the buffer is as long as the function is told.
	let len = unsafe { GetClassNameW(window, &mut name) };
	String::from_utf16_lossy(&name[..len as usize])
}

fn is_button(window: HWND) -> bool {
	class_name(window) == "Button"
}

/// Draws on a device context of a control.
struct Painter {
	hdc: HDC,
	scale: Scale,
}

impl Painter {
	fn fill(&self, area: &RECT, brush: &Brush) {
		// SAFETY: the device context belongs to the control being drawn.
		unsafe { FillRect(self.hdc, area, brush.0) };
	}

	fn round_box(&self, area: &RECT, fill: COLORREF, outline: COLORREF) {
		let brush = Brush::new(fill);
		let diameter = self.scale.pixels(CORNER_DIAMETER);
		// SAFETY: the device context belongs to the control being drawn; the pen
		// and the brush are deselected before they are deleted.
		unsafe {
			let pen = CreatePen(PS_SOLID, 1, outline);
			let previous_pen = SelectObject(self.hdc, pen.into());
			let previous_brush = SelectObject(self.hdc, brush.0.into());
			let _drawn = RoundRect(
				self.hdc,
				area.left,
				area.top,
				area.right,
				area.bottom,
				diameter,
				diameter,
			);
			SelectObject(self.hdc, previous_brush);
			SelectObject(self.hdc, previous_pen);
			let _deleted = DeleteObject(pen.into());
		}
	}

	fn text(&self, area: &RECT, text: &str, font: HGDIOBJ, color: COLORREF) {
		let mut text: Vec<u16> = text.encode_utf16().collect();
		let mut area = *area;
		// SAFETY: the device context belongs to the control being drawn; the font
		// is the control's own and outlives the call.
		unsafe {
			let previous_font = SelectObject(self.hdc, font);
			SetBkMode(self.hdc, TRANSPARENT);
			SetTextColor(self.hdc, color);
			DrawTextW(
				self.hdc,
				&mut text,
				&mut area,
				DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
			);
			SelectObject(self.hdc, previous_font);
		}
	}
}

/// A brush deleted when dropped.
struct Brush(HBRUSH);

impl Brush {
	fn new(color: COLORREF) -> Self {
		// SAFETY: the function only takes a colour.
		Brush(unsafe { CreateSolidBrush(color) })
	}
}

impl Drop for Brush {
	fn drop(&mut self) {
		// SAFETY: the brush is owned here and selected into no device context.
		let _deleted = unsafe { DeleteObject(self.0.into()) };
	}
}

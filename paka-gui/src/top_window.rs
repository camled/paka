//! The plumbing every top-level window of the program shares: its class, its
//! procedure, its theme and the state the procedure hands the messages to. A
//! window opens where the user asked for it, at the mouse pointer; the program
//! ends when its last top-level window is closed.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
	GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, RDW_ALLCHILDREN,
	RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
	CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, GWLP_USERDATA,
	GetCursorPos, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, LoadIconW, MINMAXINFO,
	PostQuitMessage, RegisterClassExW, SW_SHOW, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
	ShowWindow, WM_GETMINMAXINFO, WM_NCDESTROY, WM_SETTINGCHANGE, WNDCLASSEXW, WS_CLIPCHILDREN,
	WS_EX_CONTROLPARENT, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCWSTR, Result};

use crate::controls::Scale;
use crate::theme::{self, Palette, Theme};

/// The icon in res/paka-gui.rc.
const APPLICATION_ICON: PCWSTR = PCWSTR(1 as _);

thread_local! {
	/// Top-level windows that are open; all of them belong to the thread of the
	/// message loop.
	static OPEN_WINDOWS: Cell<usize> = const { Cell::new(0) };
}

/// The state of a window, which gets the messages of the window.
pub trait Handler {
	/// Handles a message; false leaves it to the default procedure.
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool;
}

/// What a new window is.
pub struct Blueprint<'a> {
	pub class: PCWSTR,
	pub title: &'a str,
	/// Size at the design resolution.
	pub width: i32,
	pub height: i32,
	/// The smallest size the user can make it, at the design resolution.
	pub minimum_width: i32,
	pub minimum_height: i32,
}

/// The handler of a window and the theme it is painted in.
struct Window<H> {
	handler: H,
	theme: RefCell<Theme>,
	scale: Scale,
	/// The smallest size, in pixels.
	minimum: POINT,
}

/// Creates and shows a window whose messages go to the state `make` builds.
pub fn open<H: Handler>(blueprint: &Blueprint, make: impl FnOnce(HWND) -> H) -> Result<HWND> {
	// SAFETY: the class structure and the strings outlive the calls; the window
	// procedure matches the signature the system expects.
	let window = unsafe {
		let instance = GetModuleHandleW(None)?.into();
		let class = WNDCLASSEXW {
			cbSize: size_of::<WNDCLASSEXW>() as u32,
			// The controls move when the size changes, so all of the window is
			// painted again, not only the part the change uncovers.
			style: CS_HREDRAW | CS_VREDRAW,
			lpfnWndProc: Some(window_procedure::<H>),
			hInstance: instance,
			hIcon: LoadIconW(Some(instance), APPLICATION_ICON)?,
			hCursor: LoadCursorW(None, IDC_ARROW)?,
			lpszClassName: blueprint.class,
			..Default::default()
		};
		// Fails harmlessly when the class is already registered.
		RegisterClassExW(&class);
		CreateWindowExW(
			WS_EX_CONTROLPARENT,
			blueprint.class,
			&HSTRING::from(blueprint.title),
			WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			None,
			None,
			Some(instance),
			None,
		)?
	};
	OPEN_WINDOWS.set(OPEN_WINDOWS.get() + 1);
	let scale = Scale::of(window);
	let state = Box::new(Window {
		handler: make(window),
		theme: RefCell::new(Theme::new(Palette::of_system(), scale)),
		scale,
		minimum: POINT {
			x: scale.pixels(blueprint.minimum_width),
			y: scale.pixels(blueprint.minimum_height),
		},
	});
	state.theme.borrow().apply(window);
	// SAFETY: the window is live and owned by this thread. The state is freed by the
	// window procedure when the window is destroyed.
	unsafe {
		SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(state) as isize);
		let (width, height) = (
			scale.pixels(blueprint.width),
			scale.pixels(blueprint.height),
		);
		let (x, y) = position_at_pointer(width, height);
		SetWindowPos(window, None, x, y, width, height, SWP_NOZORDER)?;
		let _was_visible = ShowWindow(window, SW_SHOW);
	}
	Ok(window)
}

impl<H: Handler> Window<H> {
	fn handle(
		&self,
		window: HWND,
		message: u32,
		wparam: WPARAM,
		lparam: LPARAM,
	) -> Option<LRESULT> {
		if message == WM_SETTINGCHANGE && theme::is_color_set_change(lparam) {
			self.follow_system_theme(window);
		}
		if message == WM_GETMINMAXINFO {
			// SAFETY: the parameter of WM_GETMINMAXINFO points to this structure.
			let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
			limits.ptMinTrackSize = self.minimum;
			return Some(LRESULT(0));
		}
		let painted = self.theme.borrow().answer(window, message, wparam, lparam);
		painted.or_else(|| {
			self.handler
				.handle(message, wparam, lparam)
				.then_some(LRESULT(0))
		})
	}

	fn follow_system_theme(&self, window: HWND) {
		let theme = Theme::new(Palette::of_system(), self.scale);
		theme.apply(window);
		self.theme.replace(theme);
		let everything = RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN;
		// SAFETY: the window is live and belongs to this thread.
		let _redrawn = unsafe { RedrawWindow(Some(window), None, None, everything) };
	}
}

unsafe extern "system" fn window_procedure<H: Handler>(
	window: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
) -> LRESULT {
	// SAFETY: the user data is null until `open` stores the state, and afterwards it
	// points to the state until this function frees it below. Messages reach the
	// window on its own thread only, and the state is used through shared references.
	unsafe {
		let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Window<H>;
		if message == WM_NCDESTROY && !state.is_null() {
			SetWindowLongPtrW(window, GWLP_USERDATA, 0);
			drop(Box::from_raw(state));
			close_window();
		} else if let Some(state) = state.as_ref()
			&& let Some(result) = state.handle(window, message, wparam, lparam)
		{
			return result;
		}
		DefWindowProcW(window, message, wparam, lparam)
	}
}

/// Where a window of the size goes: centred on the mouse pointer and inside the
/// work area of the monitor the pointer is on.
fn position_at_pointer(width: i32, height: i32) -> (i32, i32) {
	let mut pointer = POINT::default();
	let mut monitor = MONITORINFO {
		cbSize: size_of::<MONITORINFO>() as u32,
		..Default::default()
	};
	// SAFETY: the structures are live variables and the monitor handle comes from
	// the system. Without a pointer position the window goes to the corner of the
	// main monitor, as it would without this placement.
	unsafe {
		let _pointer_known = GetCursorPos(&mut pointer);
		let _monitor_known = GetMonitorInfoW(
			MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST),
			&mut monitor,
		);
	}
	let area = monitor.rcWork;
	let centred = |pointer: i32, size: i32, start: i32, end: i32| {
		(pointer - size / 2).clamp(start, (end - size).max(start))
	};
	(
		centred(pointer.x, width, area.left, area.right),
		centred(pointer.y, height, area.top, area.bottom),
	)
}

/// Ends the program after its last window.
fn close_window() {
	let open = OPEN_WINDOWS.get() - 1;
	OPEN_WINDOWS.set(open);
	if open == 0 {
		// SAFETY: the function only takes the exit code.
		unsafe { PostQuitMessage(0) };
	}
}

//! The plumbing every top-level window of the program shares: its class, its
//! procedure and the state the procedure hands the messages to.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, GetSysColorBrush};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
	CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetWindowLongPtrW, IDC_ARROW,
	LoadCursorW, LoadIconW, RegisterClassExW, SW_SHOW, SWP_NOMOVE, SWP_NOZORDER, SetWindowLongPtrW,
	SetWindowPos, ShowWindow, WM_NCDESTROY, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT,
	WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCWSTR, Result};

use crate::controls::Scale;

/// The icon in res/paka-gui.rc.
const APPLICATION_ICON: PCWSTR = PCWSTR(1 as _);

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
}

/// Creates and shows a window whose messages go to the state `make` builds.
pub fn open<H: Handler>(blueprint: &Blueprint, make: impl FnOnce(HWND) -> H) -> Result<HWND> {
	// SAFETY: the class structure and the strings outlive the calls; the window
	// procedure matches the signature the system expects.
	let window = unsafe {
		let instance = GetModuleHandleW(None)?.into();
		let class = WNDCLASSEXW {
			cbSize: size_of::<WNDCLASSEXW>() as u32,
			lpfnWndProc: Some(window_procedure::<H>),
			hInstance: instance,
			hIcon: LoadIconW(Some(instance), APPLICATION_ICON)?,
			hCursor: LoadCursorW(None, IDC_ARROW)?,
			hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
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
	let scale = Scale::of(window);
	let state = Box::new(make(window));
	// SAFETY: the window is live and owned by this thread. The state is freed by the
	// window procedure when the window is destroyed.
	unsafe {
		SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(state) as isize);
		let (width, height) = (
			scale.pixels(blueprint.width),
			scale.pixels(blueprint.height),
		);
		SetWindowPos(window, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER)?;
		let _was_visible = ShowWindow(window, SW_SHOW);
	}
	Ok(window)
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
		let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut H;
		if message == WM_NCDESTROY && !state.is_null() {
			SetWindowLongPtrW(window, GWLP_USERDATA, 0);
			drop(Box::from_raw(state));
		} else if let Some(state) = state.as_ref()
			&& state.handle(message, wparam, lparam)
		{
			return LRESULT(0);
		}
		DefWindowProcW(window, message, wparam, lparam)
	}
}

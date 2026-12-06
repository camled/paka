//! The window of the Paka archiver: a thin front end over the library.

#![windows_subsystem = "windows"]

mod controls;
mod dialogs;
mod job;
mod layout;
mod listing;
mod progress_view;
mod strings;
mod top_window;
mod window;

use paka::Priority;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Controls::{
	ICC_LISTVIEW_CLASSES, ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
	InitCommonControlsEx,
};
use windows::Win32::UI::HiDpi::{
	DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
	DispatchMessageW, GetMessageW, IsDialogMessageW, MB_ICONERROR, MSG, MessageBoxW,
	TranslateMessage,
};
use windows::core::{HSTRING, Result, w};

fn main() {
	if let Err(error) = Priority::default().apply() {
		show_error(&error.to_string());
	} else if let Err(error) = run() {
		show_error(&error.message());
	}
}

fn show_error(message: &str) {
	let text = HSTRING::from(message);
	// SAFETY: the strings are NUL-terminated and outlive the call.
	unsafe { MessageBoxW(None, &text, w!("Paka"), MB_ICONERROR) };
}

fn run() -> Result<()> {
	let controls = INITCOMMONCONTROLSEX {
		dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
		dwICC: ICC_LISTVIEW_CLASSES | ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES,
	};
	// SAFETY: process-wide initialization, done once before any window exists.
	unsafe {
		// The layout is computed once for the resolution of the system; on a monitor
		// with another one Windows scales the finished window.
		SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE)?;
		CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
		let _registered = InitCommonControlsEx(&controls);
	}
	let window = window::open()?;
	let mut message = MSG::default();
	// SAFETY: the message structure is a live variable; the loop ends when the
	// window posts the quit message, or on an error (a negative result).
	unsafe {
		while GetMessageW(&mut message, None, 0, 0).0 > 0 {
			// Lets Tab move between the controls.
			if !IsDialogMessageW(window, &message).as_bool() {
				let _translated = TranslateMessage(&message);
				DispatchMessageW(&message);
			}
		}
	}
	Ok(())
}

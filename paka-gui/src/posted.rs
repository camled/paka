//! Values that a thread hands to a window in a message.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Posts the message to the window with the value in its `LPARAM`, to be taken
/// with [`take`]. A window handle is an address that only the system interprets,
/// so it crosses to the posting thread as a number.
pub fn post<T: Send>(window: usize, message: u32, value: T) {
	let value = Box::into_raw(Box::new(value));
	// SAFETY: posting a message is allowed from any thread; the pointer stays valid
	// until the receiver, or the failure branch below, takes it back.
	let posted = unsafe {
		PostMessageW(
			Some(HWND(window as *mut c_void)),
			message,
			WPARAM(0),
			LPARAM(value as isize),
		)
	};
	if posted.is_err() {
		// The window is gone and nobody will read the value.
		// SAFETY: the message was not posted, so this is the only owner.
		drop(unsafe { Box::from_raw(value) });
	}
}

/// Takes the value out of a message that [`post`] sent.
///
/// # Safety
///
/// `lparam` must come from a message posted by [`post`] with a value of the
/// type `T`, and each message may be passed here only once.
pub unsafe fn take<T>(lparam: LPARAM) -> T {
	// SAFETY: guaranteed by the caller; `post` made the pointer from a box.
	*unsafe { Box::from_raw(lparam.0 as *mut T) }
}

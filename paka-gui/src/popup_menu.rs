//! A menu that pops up where the user asks for it.

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
	AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_CHECKED, MF_GRAYED, MF_STRING,
	TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
};
use windows::core::{HSTRING, Result};

/// One line of a menu.
pub struct Choice {
	pub text: String,
	pub is_checked: bool,
	pub is_enabled: bool,
}

/// Shows the choices at a point of the screen and waits for the user; the place
/// among them of the one picked, if any was.
pub fn choose(owner: HWND, at: POINT, choices: &[Choice]) -> Result<Option<usize>> {
	// SAFETY: the menu is live until it is destroyed, after its last use, and the
	// owner is a live window of this thread.
	unsafe {
		let menu = CreatePopupMenu()?;
		let picked = fill(menu, choices).map(|()| {
			let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
			TrackPopupMenu(menu, flags, at.x, at.y, None, owner, None)
		});
		DestroyMenu(menu)?;
		// The menu tells the identifier of the line picked, and zero for none.
		Ok(usize::try_from(picked?.0)
			.ok()
			.and_then(|identifier| identifier.checked_sub(FIRST_IDENTIFIER)))
	}
}

/// The identifier of the first line: zero stands for no line.
const FIRST_IDENTIFIER: usize = 1;

/// Adds the lines to a menu.
///
/// # Safety
///
/// The menu is live.
unsafe fn fill(menu: HMENU, choices: &[Choice]) -> Result<()> {
	for (place, choice) in choices.iter().enumerate() {
		let mut flags = MF_STRING;
		if choice.is_checked {
			flags |= MF_CHECKED;
		}
		if !choice.is_enabled {
			flags |= MF_GRAYED;
		}
		let text = HSTRING::from(&choice.text);
		// SAFETY: the menu is live and the text outlives the call.
		unsafe { AppendMenuW(menu, flags, place + FIRST_IDENTIFIER, &text)? };
	}
	Ok(())
}

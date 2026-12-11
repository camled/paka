//! The numbers of the window, written the way the user's locale writes them.

use std::sync::OnceLock;

use paka::report::NumberFormat;
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL, LOCALE_STHOUSAND};
use windows::core::PCWSTR;

/// The longest separator a locale may define, with its terminator.
const LONGEST_SEPARATOR: usize = 4;

/// The format of the user's locale, read once: the windows do not follow a
/// change of the locale while they are open.
pub fn user_format() -> &'static NumberFormat {
	static USER: OnceLock<NumberFormat> = OnceLock::new();
	USER.get_or_init(|| {
		NumberFormat::new(
			user_locale_info(LOCALE_SDECIMAL).unwrap_or_else(|| ".".to_owned()),
			user_locale_info(LOCALE_STHOUSAND).unwrap_or_else(|| ",".to_owned()),
		)
	})
}

fn user_locale_info(kind: u32) -> Option<String> {
	let mut text = [0; LONGEST_SEPARATOR];
	// SAFETY: a null locale name means the user's locale; the buffer is as long as
	// the function is told.
	let len = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut text)) };
	let len = usize::try_from(len).ok()?.checked_sub(1)?;
	Some(String::from_utf16_lossy(&text[..len]))
}

//! The colours of the menus that pop up. The system draws them light unless the
//! program asks that they follow its setting for apps, and documents no way to
//! ask: this is the one its own programs use, through functions of `uxtheme.dll`
//! that have numbers and no names.

use std::mem;

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::LibraryLoader::{
	GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::core::{PCSTR, w};

/// Windows 10 1809, the first with the functions; earlier systems may have
/// other functions under the numbers.
const FIRST_BUILD_WITH_DARK_MENUS: u32 = 17763;
/// `SetPreferredAppMode`; in the first build `AllowDarkModeForApp`, which takes
/// the same value for the same.
const SET_APP_MODE: usize = 135;
/// `FlushMenuThemes`.
const FLUSH_MENU_THEMES: usize = 136;
/// The mode in which menus are dark when the system sets dark for apps.
const ALLOW_DARK: i32 = 1;

type Function = unsafe extern "system" fn() -> isize;

/// Lets the menus follow the system's setting for apps, as the windows do; on
/// a system that cannot, they stay light.
pub fn follow_system() {
	if let Some(function) = function(SET_APP_MODE) {
		// SAFETY: from this build on the function at the number takes one number
		// and returns one.
		unsafe {
			let set_mode: unsafe extern "system" fn(i32) -> i32 = mem::transmute(function);
			set_mode(ALLOW_DARK);
		}
	}
}

/// Makes the menus take the system's setting anew after it changed.
pub fn refresh() {
	if let Some(function) = function(FLUSH_MENU_THEMES) {
		// SAFETY: from this build on the function at the number takes nothing.
		unsafe {
			let flush: unsafe extern "system" fn() = mem::transmute(function);
			flush();
		}
	}
}

/// The function of `uxtheme.dll` with a number, on a system that has those
/// this module calls.
fn function(number: usize) -> Option<Function> {
	if system_build() < FIRST_BUILD_WITH_DARK_MENUS {
		return None;
	}
	// SAFETY: the library is one of the system, loaded from its folder and never
	// unloaded; a name that is a small number asks for the function by number.
	unsafe {
		let library = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
		GetProcAddress(library, PCSTR(number as *const u8))
	}
}

/// The build number of the system; zero when it cannot be told.
fn system_build() -> u32 {
	let mut version = OSVERSIONINFOW {
		dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
		..Default::default()
	};
	// SAFETY: the structure is a live variable that tells its own size.
	let status = unsafe { RtlGetVersion(&mut version) };
	if status.is_ok() {
		version.dwBuildNumber
	} else {
		0
	}
}

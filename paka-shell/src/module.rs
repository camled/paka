//! The library itself: its handle, its folder and the texts in its resources.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, Ordering};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::UI::WindowsAndMessaging::LoadStringW;
use windows::core::PWSTR;

/// `LoadStringW` returns a pointer to the text in the resources for this length.
const READ_ONLY_POINTER: i32 = 0;
/// The longest path Windows accepts.
pub const MAXIMUM_PATH: usize = 32_768;
/// The place of the argument in a text: `%1`.
const PLACEHOLDER: &[u16] = &[b'%' as u16, b'1' as u16];

/// The handle of this library, stored when it is loaded.
static MODULE: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(core::ptr::null_mut());

/// A text of the menu; the value is its identifier in res/paka-shell.rc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Text {
	Submenu = 1,
	Add = 2,
	Extract = 3,
	ExtractHere = 4,
	/// "%1" stands for the name of the folder.
	ExtractIntoFolders = 5,
	/// "%1" stands for the file name of the archive.
	AddTo = 6,
	/// The name of an archive whose sources give it none.
	DefaultArchiveName = 7,
}

/// Remembers the handle of this library; called when it is loaded.
pub fn remember(module: HMODULE) {
	MODULE.store(module.0, Ordering::Relaxed);
}

/// The handle of this library.
pub fn handle() -> HMODULE {
	HMODULE(MODULE.load(Ordering::Relaxed))
}

impl Text {
	/// The text in the language of the user interface; empty if it is missing.
	pub fn load(self) -> Vec<u16> {
		let mut text: *const u16 = core::ptr::null();
		// SAFETY: with no buffer length the function stores in `text` a pointer to
		// the text in the resources of this library, which stay loaded while it
		// runs, and returns its length.
		unsafe {
			let pointer = PWSTR(&raw mut text as *mut u16);
			let len = LoadStringW(
				Some(handle().into()),
				self as u32,
				pointer,
				READ_ONLY_POINTER,
			);
			match usize::try_from(len) {
				Ok(len) if !text.is_null() => core::slice::from_raw_parts(text, len).to_vec(),
				_ => Vec::new(),
			}
		}
	}

	/// The text with `argument` in place of its `%1`.
	pub fn format(self, argument: &OsStr) -> Vec<u16> {
		let mut text = self.load();
		if let Some(start) = text
			.windows(PLACEHOLDER.len())
			.position(|part| part == PLACEHOLDER)
		{
			let end = start.saturating_add(PLACEHOLDER.len());
			text.splice(start..end, argument.encode_wide());
		}
		text
	}
}

/// The full path of this library.
pub fn path() -> Option<PathBuf> {
	let mut buffer = vec![0; MAXIMUM_PATH];
	// SAFETY: the buffer is as long as the function is told.
	let len = unsafe { GetModuleFileNameW(Some(handle()), &mut buffer) } as usize;
	Some(PathBuf::from(OsString::from_wide(buffer.get(..len)?)))
}

/// The full path of a file in the folder of this library.
pub fn sibling(name: &str) -> Option<PathBuf> {
	Some(path()?.parent()?.join(name))
}

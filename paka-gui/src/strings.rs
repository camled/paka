//! The texts of the window, from the string table of the resources in the user
//! interface language of the system.

use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::LoadStringW;
use windows::core::PWSTR;

/// `LoadStringW` returns a pointer to the text in the resources for this length.
const READ_ONLY_POINTER: i32 = 0;

/// A text of the window; the value is its identifier in res/paka-gui.rc.
#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Text {
	SourcesLabel = 1,
	AddFiles = 2,
	AddFolder = 3,
	Clear = 4,
	Level = 5,
	Threads = 6,
	Pack = 7,
	OpenArchive = 8,
	Search = 9,
	NoArchiveOpen = 10,
	ExtractSelected = 11,
	ExtractAll = 12,
	Cancel = 13,
	Hint = 14,
	NothingToPack = 15,
	OpenArchiveFirst = 16,
	LevelNotNumber = 17,
	ThreadsNotNumber = 18,
	Cancelled = 19,
	PathColumn = 20,
	SizeColumn = 21,
	ModifiedColumn = 22,
	/// `%1` is the number of files shown, `%2` of all the files.
	ShownFiles = 23,
	ArchiveFilter = 24,
	AddTitle = 25,
	ExtractTitle = 26,
	ArchiveLabel = 27,
	DestinationLabel = 28,
	Ok = 29,
	DefaultArchiveName = 30,
	BadCommandLine = 31,
}

impl Text {
	/// The text in the language of the user interface.
	pub fn load(self) -> String {
		let mut text: *const u16 = std::ptr::null();
		// SAFETY: with no buffer length the function stores in `text` a pointer to
		// the text in the resources of this module, which live as long as the
		// process, and returns its length.
		unsafe {
			let module = GetModuleHandleW(None).expect("the module of the process exists");
			let pointer = PWSTR(&raw mut text as *mut u16);
			let len = LoadStringW(Some(module.into()), self as u32, pointer, READ_ONLY_POINTER);
			assert!(len > 0, "every text is in the resources");
			String::from_utf16_lossy(std::slice::from_raw_parts(text, len as usize))
		}
	}

	/// The text with `%1`, `%2`… replaced by the arguments.
	pub fn format(self, arguments: &[&str]) -> String {
		let mut text = self.load();
		for (position, argument) in arguments.iter().enumerate() {
			text = text.replace(&format!("%{}", position + 1), argument);
		}
		text
	}
}

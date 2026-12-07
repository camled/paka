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
	AddFiles = 2,
	AddFolder = 3,
	Codec = 5,
	Threads = 6,
	OpenArchive = 8,
	Search = 9,
	ExtractSelected = 11,
	ExtractAll = 12,
	Cancel = 13,
	Hint = 14,
	NothingToPack = 15,
	OpenArchiveFirst = 16,
	Cancelled = 19,
	PathColumn = 20,
	SizeColumn = 21,
	ModifiedColumn = 22,
	ArchiveFilter = 24,
	AddTitle = 25,
	ExtractTitle = 26,
	ArchiveLabel = 27,
	DestinationLabel = 28,
	Ok = 29,
	DefaultArchiveName = 30,
	BadCommandLine = 31,
	StageLabel = 32,
	ProgressLabel = 33,
	FilesLabel = 34,
	SpeedLabel = 35,
	TimeLabel = 36,
	CompressedLabel = 37,
	TimeSharesLabel = 38,
	CurrentLabel = 39,
	StageScanning = 40,
	StageComparing = 41,
	StagePacking = 42,
	StageIndexing = 43,
	StageExtracting = 44,
	/// `%1` is the stage, `%2` the number of threads.
	StageValue = 45,
	/// `%1` is the percent done, `%2` the bytes done, `%3` all the bytes.
	ProgressValue = 46,
	/// `%1` is the files done, `%2` all the files, `%3` the skipped ones.
	FilesValue = 47,
	/// `%1` is the current speed, `%2` the average one.
	SpeedValue = 48,
	/// `%1` is the time elapsed, `%2` the time left.
	TimeValue = 49,
	/// `%1` is the compressed size, `%2` its percent of the data.
	CompressedValue = 50,
	/// `%1`, `%2` and `%3` are the percents of reading, compressing and writing.
	PackingTimeShares = 51,
	/// `%1`, `%2` and `%3` are the percents of reading, decompressing and writing.
	ExtractionTimeShares = 52,
	ResultLabel = 53,
	Done = 54,
	/// `%1` is the files and folders skipped.
	DoneWithSkipped = 55,
	/// `%1` is the size before, `%2` after, `%3` the compressed percent.
	SizeChange = 57,
	Close = 58,
	PackedColumn = 59,
	NewArchive = 60,
	ArchivePanel = 61,
	DirectoriesLabel = 62,
	PackedLabel = 63,
	/// `%1` is the packed size, `%2` its percent of the data.
	PackedValue = 64,
	BlocksLabel = 65,
	ArchiveFileLabel = 66,
	UnstoredLabel = 67,
	/// `%1` is the files listed, `%2` all the files, `%3` their size, `%4` their
	/// packed size, `%5` its percent of their size.
	StatusLine = 68,
	LowPriority = 69,
	NameColumn = 71,
	FolderColumn = 72,
	SkippedColumn = 73,
	ReasonColumn = 74,
	PathTooLongToDrag = 75,
	DuplicateMark = 76,
	DuplicatesLabel = 77,
	DuplicatesValue = 78,
	BlockSize = 79,
	LongDistance = 81,
	LongDistanceTip = 82,
	LowPriorityTip = 83,
	Preset = 84,
	PresetFast = 85,
	PresetNormal = 86,
	PresetStrong = 87,
	PresetCustom = 88,
	PresetMaximum = 89,
	/// `%1` is the level.
	ZstdSetting = 90,
	/// `%1` is the setting without long distance matching.
	LongDistanceSetting = 91,
	Lzma2Fast = 92,
	Lzma2Normal = 93,
	Lzma2Strong = 94,
	Lzma2Maximum = 95,
	CodecsLabel = 96,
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
			let pointer = PWSTR((&raw mut text).cast());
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

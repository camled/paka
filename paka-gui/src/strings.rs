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
	DefaultArchiveName = 30,
	BadCommandLine = 31,
	StageLabel = 32,
	ProgressLabel = 33,
	FilesLabel = 34,
	SpeedLabel = 35,
	TimeLabel = 36,
	CompressedLabel = 37,
	CurrentLabel = 39,
	StageScanning = 40,
	StageArranging = 41,
	StagePacking = 42,
	StageIndexing = 43,
	StageExtracting = 44,
	/// `%1` is the number of threads.
	ThreadsValue = 45,
	/// `%1` is the part done, `%2` the whole.
	PartOfWhole = 46,
	/// `%1` is the files skipped.
	SkippedValue = 47,
	/// `%1` is the average speed.
	AverageValue = 48,
	/// `%1` is the time left.
	TimeLeftValue = 49,
	/// `%1` is the compressed size, `%2` its percent of the data.
	CompressedValue = 50,
	/// `%1` is the percent of the time spent reading.
	ReadingShare = 51,
	/// `%1` is the percent of the time spent compressing.
	CompressingShare = 52,
	ResultLabel = 53,
	Done = 54,
	/// `%1` is the files and folders skipped.
	DoneWithSkipped = 55,
	/// `%1` is the size before, `%2` after, `%3` the compressed percent.
	SizeChange = 57,
	Close = 58,
	PackedColumn = 59,
	NewArchive = 60,
	DirectoriesLabel = 62,
	LinksLabel = 63,
	BlocksLabel = 65,
	ArchiveFileLabel = 66,
	UnstoredLabel = 67,
	/// `%1` is the files listed, `%2` all the files, `%3` their size, `%4` their
	/// packed size, `%5` its percent of their size.
	LowPriority = 69,
	SkippedColumn = 73,
	ReasonColumn = 74,
	PathTooLongToDrag = 75,
	DuplicateMark = 76,
	DuplicatesLabel = 77,
	BlockSize = 79,
	LowPriorityTip = 83,
	Preset = 84,
	PresetFast = 85,
	PresetNormal = 86,
	PresetStrong = 87,
	PresetCustom = 88,
	PresetAdaptive = 89,
	PresetFixed = 90,
	Lzma2Fast = 92,
	Lzma2Normal = 93,
	Lzma2Strong = 94,
	Lzma2Maximum = 95,
	CodecsLabel = 96,
	DiskLabel = 97,
	/// `%1` is how fast the disks gave the blocks of every thread reading at once.
	AllThreadsValue = 98,
	ProcessorsLabel = 99,
	/// `%1` is how many processors were busy on average, of the `%2` there are.
	ProcessorsValue = 100,
	IncompressibleLabel = 101,
	TrialsLabel = 102,
	/// `%1` is the trials that packed smaller.
	BetterValue = 103,
	/// `%1` is the percent of the time spent decompressing.
	DecompressingShare = 104,
	/// `%1` is the percent of the time spent writing.
	WritingShare = 105,
	/// `%1` is the times the setting moved to a stronger or weaker one.
	MethodChangesValue = 106,
	/// `%1` is how fast the disks gave a sample read alone.
	OneThreadValue = 107,
	/// `%1` is the percent of the threads' time the codec may take at no cost, as
	/// it hides in waiting for the disks or the archive.
	FreeCodecValue = 108,
	/// The stage of an operation asked to stop, until it stops.
	StageCancelling = 109,
	/// Why a file was skipped: it changed after it was listed.
	ChangedReason = 110,
	/// Why a file was skipped: it ended before the data expected of it.
	ShorterReason = 111,
	/// Why an entry was skipped: its name cannot be stored in an archive.
	UnstorableNameReason = 112,
	/// Why a file was skipped: it could not be read when the archive was made.
	UnstoredReason = 114,
	/// `%1` is the file or folder.
	CannotRead = 115,
	CannotReadArchive = 116,
	CannotExtractBlock = 117,
	CannotStartDecompressor = 118,
	CannotStartCompressor = 119,
	CompressionFailed = 120,
	CannotCompressIndex = 121,
	/// `%1` is the file or folder.
	CannotCreate = 122,
	/// `%1` is the archive.
	CannotOpen = 123,
	/// `%1` is the archive.
	CannotWrite = 124,
	/// `%1` is the archive.
	CannotKeep = 125,
	/// `%1` is the archive that keeps what an adding that failed wrote to it.
	CannotRestore = 126,
	CannotSetPriority = 127,
	CannotLearnMemory = 128,
	/// Why an I/O operation failed: the memory ran out.
	OutOfMemory = 129,
	CorruptArchive = 130,
	NewerVersionNeeded = 131,
	/// `%1` is the path.
	NotInArchive = 132,
	/// `%1` is the path of the file.
	NoData = 133,
	PathsTooLong = 134,
	IndexTooLarge = 135,
	/// `%1` is the added path.
	TakesPlaceInArchive = 136,
	/// `%1` is the path.
	SamePath = 137,
	TooManyFiles = 138,
	/// `%1` is the file or folder.
	NotUnicode = 139,
	/// `%1` is the file or folder.
	UnstorableName = 140,
	/// `%1` is the memory a task takes at most.
	MemoryValue = 141,
	/// `%1` is the threads that fit in the memory, `%2` the threads picked.
	ThreadsFitValue = 142,
	/// The button that starts packing.
	Pack = 144,
	/// The button that starts extracting.
	Extract = 145,
	ExistingFilesLabel = 146,
	SkipExisting = 147,
	ReplaceExisting = 148,
	/// The button that stops the work while it runs.
	Stop = 149,
	/// In place of a setting Paka chooses for the user.
	Automatic = 150,
	FileDatesLabel = 151,
	/// `%1` is the earliest date, `%2` the latest.
	DateRange = 152,
	MemoryLabel = 153,
	/// `%1` is the most something takes.
	UpTo = 154,
	/// `%1` is the number of blocks, `%2` the size of the largest.
	BlocksValue = 155,
	/// `%1` is the size of the archive file, `%2` that of its index.
	ArchiveFileValue = 156,
	FormatLabel = 157,
	/// The archive has parts a later version of Paka wrote.
	NewerFormat = 158,
	/// Over the types of files that take the most bytes.
	LargestTypes = 159,
	/// The types of files not shown by name.
	OtherTypes = 160,
	/// The files whose names have no extension.
	NoExtension = 161,
	/// The heading above the figures about the files selected in the list.
	SelectedFiles = 162,
	/// The part of the archive the selected files are.
	ShareLabel = 163,
	CreatedLabel = 164,
	AttributesLabel = 165,
	ReadOnlyAttribute = 166,
	HiddenAttribute = 167,
	SystemAttribute = 168,
	/// Over the names of the folders and files of the open archive.
	NameColumn = 169,
	/// %1 is what the user typed where the window tells the folder it shows.
	NoSuchFolder = 170,
	/// %1 is the path the user typed where the window tells the folder it shows.
	NoArchiveAtPath = 171,
	/// The name of a link in the list: %1 is its name, %2 where it leads.
	LinkName = 172,
	/// Beside the box for the password of an archive.
	Password = 173,
	/// Beside the box where the user types the password once more.
	RepeatPassword = 174,
	PasswordsDiffer = 175,
	/// The archive opens only with a password; also asks for it.
	PasswordNeeded = 176,
	/// Also asks for another password.
	WrongPassword = 177,
	CannotEncrypt = 178,
	CannotDecrypt = 179,
	/// Why nothing was added: a password was given for an archive without one.
	NotEncrypted = 180,
	/// The button that accepts what the user typed.
	Ok = 181,
	CannotAskPassword = 182,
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
		filled(&self.load(), arguments)
	}
}

/// The text with `%1`, `%2`… replaced by the arguments, whose own `%1` or `%2`
/// stay as they are.
fn filled(text: &str, arguments: &[&str]) -> String {
	let mut parts = text.split('%');
	let mut filled = parts.next().unwrap_or_default().to_owned();
	for part in parts {
		let place: Option<usize> = part.get(..1).and_then(|digit| digit.parse().ok());
		let argument = place.and_then(|place| arguments.get(place.checked_sub(1)?));
		match argument {
			Some(argument) => filled.extend([argument, &part[1..]]),
			None => filled.extend(["%", part]),
		}
	}
	filled
}

#[cfg(test)]
mod tests {
	use super::filled;

	#[test]
	fn the_arguments_take_their_places_in_the_text() {
		assert_eq!(filled("%2 of %1", &["ten", "one"]), "one of ten");
	}

	#[test]
	fn an_argument_that_looks_like_a_place_stays_as_it_is() {
		assert_eq!(filled("%1 → %2", &["a%2", "b"]), "a%2 → b");
	}

	#[test]
	fn a_percent_sign_that_is_no_place_stays_as_it_is() {
		assert_eq!(filled("50% of %1", &["ten"]), "50% of ten");
	}
}

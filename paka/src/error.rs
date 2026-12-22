use std::fmt;
use std::io;
use std::path::PathBuf;

/// An error that aborts the whole operation.
#[derive(Debug)]
pub enum Error {
	/// An I/O error together with what was being done when it happened.
	Io {
		/// What was being done.
		action: IoAction,
		/// What went wrong.
		source: io::Error,
	},
	/// The file is not a Paka archive or its contents are damaged.
	Corrupt(String),
	/// The archive needs a version of Paka other than this one.
	Unsupported(String),
	/// The archive is encrypted, and no password was given.
	PasswordNeeded,
	/// The archive is encrypted with another password than the one given.
	WrongPassword,
	/// Invalid input supplied by the caller.
	Invalid(InvalidInput),
	/// The operation was stopped through [`Progress::cancel`](crate::Progress::cancel).
	Cancelled,
}

impl Error {
	pub(crate) fn io(action: IoAction, source: io::Error) -> Self {
		Error::Io { action, source }
	}

	pub(crate) fn argument(message: impl Into<String>) -> Self {
		Error::Invalid(InvalidInput::Argument(message.into()))
	}
}

impl fmt::Display for Error {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Error::Io { action, source } => write!(formatter, "{action}: {source}"),
			Error::Corrupt(detail) => write!(formatter, "Corrupt archive: {detail}"),
			Error::Unsupported(detail) => write!(formatter, "Unsupported archive: {detail}"),
			Error::PasswordNeeded => {
				formatter.write_str("The archive is encrypted: a password is needed")
			}
			Error::WrongPassword => formatter.write_str("Wrong password"),
			Error::Invalid(input) => input.fmt(formatter),
			Error::Cancelled => formatter.write_str("Cancelled"),
		}
	}
}

/// What was being done when an I/O error happened.
#[derive(Debug)]
pub enum IoAction {
	/// Reading this file or folder.
	Read(PathBuf),
	/// Reading the blocks of an open archive.
	ReadArchive,
	/// Making room for a block to extract.
	ExtractBlock,
	/// Starting the decompressor.
	StartDecompressor,
	/// Starting the compressor.
	StartCompressor,
	/// Compressing a block.
	Compress,
	/// Compressing the index of the archive.
	CompressIndex,
	/// Encrypting the archive.
	Encrypt,
	/// Decrypting the archive.
	Decrypt,
	/// Creating this file or folder.
	Create(PathBuf),
	/// Opening this archive for writing.
	Open(PathBuf),
	/// Writing this archive.
	Write(PathBuf),
	/// Keeping this archive once it was written.
	Keep(PathBuf),
	/// Cutting this archive back to what it held before an adding that failed.
	Restore {
		/// Why adding failed.
		cause: Box<Error>,
		/// The archive.
		archive: PathBuf,
	},
	/// Setting the priority of the process.
	SetPriority,
	/// Learning how much memory is available.
	LearnMemory,
	/// Writing the list of files.
	WriteList,
	/// Asking for the password of an archive.
	AskPassword,
}

impl fmt::Display for IoAction {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			IoAction::Read(path) => write!(formatter, "Cannot read {}", path.display()),
			IoAction::ReadArchive => formatter.write_str("Cannot read the archive"),
			IoAction::ExtractBlock => formatter.write_str("Cannot extract a block"),
			IoAction::StartDecompressor => formatter.write_str("Cannot start the decompressor"),
			IoAction::StartCompressor => formatter.write_str("Cannot start the compressor"),
			IoAction::Compress => formatter.write_str("Compression failed"),
			IoAction::CompressIndex => formatter.write_str("Cannot compress the index"),
			IoAction::Encrypt => formatter.write_str("Cannot encrypt the archive"),
			IoAction::Decrypt => formatter.write_str("Cannot decrypt the archive"),
			IoAction::Create(path) => write!(formatter, "Cannot create {}", path.display()),
			IoAction::Open(path) => write!(formatter, "Cannot open {}", path.display()),
			IoAction::Write(path) => write!(formatter, "Cannot write {}", path.display()),
			IoAction::Keep(path) => write!(formatter, "Cannot keep {}", path.display()),
			IoAction::Restore { cause, archive } => {
				write!(
					formatter,
					"{cause}; then cannot restore {}",
					archive.display()
				)
			}
			IoAction::SetPriority => formatter.write_str("Cannot set the process priority"),
			IoAction::LearnMemory => formatter.write_str("Cannot learn the available memory"),
			IoAction::WriteList => formatter.write_str("Cannot write the list"),
			IoAction::AskPassword => formatter.write_str("Cannot ask for the password"),
		}
	}
}

/// Why the input supplied by the caller is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidInput {
	/// This path is not in the archive.
	NotInArchive(String),
	/// The archive holds no data of this file: it could not be read when the
	/// archive was made.
	NoData(String),
	/// The paths of the archive would exceed 4 GiB.
	PathsTooLong,
	/// The index of the archive would exceed 4 GiB.
	IndexTooLarge,
	/// A password was given for an archive that is not encrypted.
	NotEncrypted,
	/// This added path would take the place of a path in the archive.
	TakesPlaceInArchive(String),
	/// Two added entries would be stored under this path.
	SamePath(String),
	/// More files than one archive can hold.
	TooManyFiles,
	/// The name of this source is not valid Unicode.
	NotUnicode(PathBuf),
	/// The name of this source cannot be stored in an archive.
	UnstorableName(PathBuf),
	/// An invalid argument or option, with its message.
	Argument(String),
}

impl fmt::Display for InvalidInput {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			InvalidInput::NotInArchive(path) => write!(formatter, "{path} is not in the archive"),
			InvalidInput::NoData(path) => write!(formatter, "The archive holds no data of {path}"),
			InvalidInput::PathsTooLong => {
				formatter.write_str("The paths of the archive exceed 4 GiB")
			}
			InvalidInput::IndexTooLarge => {
				formatter.write_str("The index of the archive exceeds 4 GiB")
			}
			InvalidInput::NotEncrypted => {
				formatter.write_str("The archive is not encrypted; it takes no password")
			}
			InvalidInput::TakesPlaceInArchive(path) => {
				write!(
					formatter,
					"{path} would take the place of a path in the archive"
				)
			}
			InvalidInput::SamePath(path) => {
				write!(
					formatter,
					"Two entries would be stored under the same path: {path}"
				)
			}
			InvalidInput::TooManyFiles => formatter.write_str("Too many files for one archive"),
			InvalidInput::NotUnicode(source) => {
				write!(formatter, "{} is not valid Unicode", source.display())
			}
			InvalidInput::UnstorableName(source) => write!(
				formatter,
				"The name of {} cannot be stored in an archive",
				source.display()
			),
			InvalidInput::Argument(message) => formatter.write_str(message),
		}
	}
}

impl std::error::Error for Error {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Error::Io { source, .. } => Some(source),
			_ => None,
		}
	}
}

/// A file or directory skipped by an operation that was completed regardless.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
	/// Path of the skipped entry.
	pub path: String,
	/// Why it was skipped.
	pub reason: SkipReason,
}

impl fmt::Display for Failure {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(formatter, "Skipped {}: {}", self.path, self.reason)
	}
}

/// Why a file or directory was skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
	/// The system refused, with this error code.
	System(i32),
	/// The file changed after it was listed.
	Changed,
	/// The file ended before the data expected of it.
	Shorter,
	/// The name cannot be stored in an archive.
	UnstorableName,
	/// The file could not be read when the archive was made.
	Unstored,
	/// Another error, with its message.
	Other(String),
}

impl SkipReason {
	/// The reason an I/O error gives.
	pub(crate) fn of(error: &io::Error) -> Self {
		if let Some(code) = error.raw_os_error() {
			return SkipReason::System(code);
		}
		if error
			.get_ref()
			.is_some_and(|inner| inner.is::<FileChanged>())
		{
			return SkipReason::Changed;
		}
		match error.kind() {
			io::ErrorKind::UnexpectedEof => SkipReason::Shorter,
			_ => SkipReason::Other(error.to_string()),
		}
	}
}

impl fmt::Display for SkipReason {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			SkipReason::System(code) => io::Error::from_raw_os_error(*code).fmt(formatter),
			SkipReason::Changed => formatter.write_str(FileChanged::MESSAGE),
			SkipReason::Shorter => formatter.write_str("the file is shorter than expected"),
			SkipReason::UnstorableName => {
				formatter.write_str("the name cannot be stored in an archive")
			}
			SkipReason::Unstored => {
				formatter.write_str("it could not be read when the archive was made")
			}
			SkipReason::Other(message) => formatter.write_str(message),
		}
	}
}

/// The error of a file that changed after it was listed.
#[derive(Debug)]
pub(crate) struct FileChanged;

impl FileChanged {
	const MESSAGE: &str = "the file has changed since it was listed";
}

impl fmt::Display for FileChanged {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str(Self::MESSAGE)
	}
}

impl std::error::Error for FileChanged {}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_system_error_gives_its_code() {
		let error = io::Error::from_raw_os_error(5);
		assert_eq!(SkipReason::of(&error), SkipReason::System(5));
	}

	#[test]
	fn a_file_changed_after_listing_is_told_apart() {
		let error = io::Error::other(FileChanged);
		assert_eq!(SkipReason::of(&error), SkipReason::Changed);
	}

	#[test]
	fn a_file_ending_early_is_shorter() {
		let error = io::Error::from(io::ErrorKind::UnexpectedEof);
		assert_eq!(SkipReason::of(&error), SkipReason::Shorter);
	}
}

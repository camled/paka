//! The errors of the library in the language of the user interface; the system
//! tells its own errors in that language too.

use std::io;
use std::path::Path;

use paka::{Error, InvalidInput, IoAction, SkipReason};
use windows::Win32::Foundation::WIN32_ERROR;

use crate::strings::Text;

/// Why an operation failed.
pub fn error(error: &Error) -> String {
	match error {
		Error::Io { action, source } => format!("{}: {}", io_action(action), io_error(source)),
		Error::Corrupt(_) => Text::CorruptArchive.load(),
		Error::Unsupported(_) => Text::NewerVersionNeeded.load(),
		Error::PasswordNeeded => Text::PasswordNeeded.load(),
		Error::WrongPassword => Text::WrongPassword.load(),
		Error::Invalid(input) => invalid_input(input),
		Error::Cancelled => Text::Cancelled.load(),
	}
}

/// Why a file or folder was skipped.
pub fn skip_reason(reason: &SkipReason) -> String {
	let text = match reason {
		SkipReason::System(code) => return system_error(*code),
		SkipReason::Other(message) => return message.clone(),
		SkipReason::Changed => Text::ChangedReason,
		SkipReason::Shorter => Text::ShorterReason,
		SkipReason::UnstorableName => Text::UnstorableNameReason,
		SkipReason::Unstored => Text::UnstoredReason,
	};
	text.load()
}

fn io_action(action: &IoAction) -> String {
	let with_path = |text: Text, path: &Path| text.format(&[&path.display().to_string()]);
	let text = match action {
		IoAction::Read(path) => return with_path(Text::CannotRead, path),
		IoAction::Create(path) => return with_path(Text::CannotCreate, path),
		IoAction::Open(path) => return with_path(Text::CannotOpen, path),
		IoAction::Write(path) => return with_path(Text::CannotWrite, path),
		IoAction::Keep(path) => return with_path(Text::CannotKeep, path),
		IoAction::Restore { cause, archive } => {
			return format!(
				"{}\n{}",
				error(cause),
				with_path(Text::CannotRestore, archive)
			);
		}
		// Only the command line lists files.
		IoAction::WriteList => return action.to_string(),
		IoAction::AskPassword => Text::CannotAskPassword,
		IoAction::Encrypt => Text::CannotEncrypt,
		IoAction::Decrypt => Text::CannotDecrypt,
		IoAction::ReadArchive => Text::CannotReadArchive,
		IoAction::ExtractBlock => Text::CannotExtractBlock,
		IoAction::StartDecompressor => Text::CannotStartDecompressor,
		IoAction::StartCompressor => Text::CannotStartCompressor,
		IoAction::Compress => Text::CompressionFailed,
		IoAction::CompressIndex => Text::CannotCompressIndex,
		IoAction::SetPriority => Text::CannotSetPriority,
		IoAction::LearnMemory => Text::CannotLearnMemory,
	};
	text.load()
}

fn io_error(error: &io::Error) -> String {
	if let Some(code) = error.raw_os_error() {
		return system_error(code);
	}
	match error.kind() {
		io::ErrorKind::OutOfMemory => Text::OutOfMemory.load(),
		io::ErrorKind::UnexpectedEof => Text::ShorterReason.load(),
		_ => error.to_string(),
	}
}

fn invalid_input(input: &InvalidInput) -> String {
	let with_path = |text: Text, path: &str| text.format(&[path]);
	let with_source = |text: Text, source: &Path| text.format(&[&source.display().to_string()]);
	match input {
		InvalidInput::NotInArchive(path) => with_path(Text::NotInArchive, path),
		InvalidInput::NoData(path) => with_path(Text::NoData, path),
		InvalidInput::TakesPlaceInArchive(path) => with_path(Text::TakesPlaceInArchive, path),
		InvalidInput::SamePath(path) => with_path(Text::SamePath, path),
		InvalidInput::NotUnicode(source) => with_source(Text::NotUnicode, source),
		InvalidInput::UnstorableName(source) => with_source(Text::UnstorableName, source),
		InvalidInput::NotEncrypted => Text::NotEncrypted.load(),
		InvalidInput::PathsTooLong => Text::PathsTooLong.load(),
		InvalidInput::IndexTooLarge => Text::IndexTooLarge.load(),
		InvalidInput::TooManyFiles => Text::TooManyFiles.load(),
		// The window offers only valid settings: these come from the command line.
		InvalidInput::Argument(message) => message.clone(),
	}
}

fn system_error(code: i32) -> String {
	WIN32_ERROR(code as u32).to_hresult().message()
}

//! The system dialogs for choosing files and folders.

use std::error::Error;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
	FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
	FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
	IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::messages;
use crate::strings::Text;

/// The title of the windows and message boxes.
pub const TITLE: &str = "Paka";

/// What a handler of a user action returns: a failure is shown to the user.
pub type Handled = std::result::Result<(), Box<dyn Error>>;

/// Tells the user why an action failed, unless they gave it up themselves.
pub fn show_failure(owner: HWND, handled: Handled) {
	if let Err(error) = handled {
		let message = match error.downcast_ref::<paka::Error>() {
			Some(paka::Error::Cancelled) => return,
			Some(error) => messages::error(error),
			None => error.to_string(),
		};
		let text = HSTRING::from(message);
		// SAFETY: the strings are NUL-terminated and outlive the call.
		unsafe { MessageBoxW(Some(owner), &text, &HSTRING::from(TITLE), MB_ICONERROR) };
	}
}

/// Asks for an existing archive; `None` if the user changed their mind.
pub fn choose_archive_to_open(owner: HWND) -> Result<Option<PathBuf>> {
	let dialog = open_dialog(FOS_FORCEFILESYSTEM)?;
	set_archive_type(&dialog)?;
	chosen_path(&dialog, owner)
}

/// Asks where to write a new archive, starting from the suggested one; `None` if
/// the user changed their mind.
pub fn choose_archive_to_create(owner: HWND, suggested: &Path) -> Result<Option<PathBuf>> {
	// SAFETY: plain COM calls on an object this function owns; the strings are
	// static and NUL-terminated.
	let dialog: IFileSaveDialog = unsafe {
		let dialog: IFileSaveDialog =
			CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
		// No overwrite prompt: an existing archive is never replaced, so the
		// question would promise something that will not happen.
		dialog.SetOptions((dialog.GetOptions()? | FOS_FORCEFILESYSTEM) & !FOS_OVERWRITEPROMPT)?;
		dialog.SetDefaultExtension(w!("paka"))?;
		dialog
	};
	set_archive_type(&dialog)?;
	start_at(&dialog, suggested)?;
	chosen_path(&dialog, owner)
}

/// Asks for the folder to extract to, starting from the suggested one; `None` if
/// the user changed their mind.
pub fn choose_destination(owner: HWND, suggested: &Path) -> Result<Option<PathBuf>> {
	let dialog = open_dialog(FOS_FORCEFILESYSTEM | FOS_PICKFOLDERS)?;
	start_at(&dialog, suggested)?;
	chosen_path(&dialog, owner)
}

/// Asks for a folder; `None` if the user changed their mind.
pub fn choose_folder(owner: HWND) -> Result<Option<PathBuf>> {
	let dialog = open_dialog(FOS_FORCEFILESYSTEM | FOS_PICKFOLDERS)?;
	chosen_path(&dialog, owner)
}

/// Asks for any number of files; none if the user changed their mind.
pub fn choose_files(owner: HWND) -> Result<Vec<PathBuf>> {
	let dialog = open_dialog(FOS_FORCEFILESYSTEM | FOS_ALLOWMULTISELECT)?;
	if !is_confirmed(&dialog, owner)? {
		return Ok(Vec::new());
	}
	// SAFETY: plain COM calls on objects this function owns.
	unsafe {
		let items = dialog.GetResults()?;
		(0..items.GetCount()?)
			.map(|position| path(&items.GetItemAt(position)?))
			.collect()
	}
}

/// Lets the dialog show only archives.
fn set_archive_type(dialog: &IFileDialog) -> Result<()> {
	let name = HSTRING::from(Text::ArchiveFilter.load());
	let types = [COMDLG_FILTERSPEC {
		pszName: PCWSTR(name.as_ptr()),
		pszSpec: w!("*.paka"),
	}];
	// SAFETY: the dialog copies the filter, whose strings outlive the call.
	unsafe { dialog.SetFileTypes(&types) }
}

/// Shows the folder of the path, when it exists, with the name of the path typed in.
fn start_at(dialog: &IFileDialog, path: &Path) -> Result<()> {
	let folder = path.parent().map(HSTRING::from);
	// SAFETY: plain COM calls; the strings are NUL-terminated and outlive the calls.
	unsafe {
		let folder: Option<IShellItem> =
			folder.and_then(|folder| SHCreateItemFromParsingName(&folder, None).ok());
		if let Some(folder) = folder {
			dialog.SetFolder(&folder)?;
		}
		if let Some(name) = path.file_name() {
			dialog.SetFileName(&HSTRING::from(name))?;
		}
	}
	Ok(())
}

fn open_dialog(options: FILEOPENDIALOGOPTIONS) -> Result<IFileOpenDialog> {
	// SAFETY: plain COM calls on an object this function owns.
	unsafe {
		let dialog: IFileOpenDialog =
			CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
		dialog.SetOptions(dialog.GetOptions()? | options)?;
		Ok(dialog)
	}
}

fn chosen_path(dialog: &IFileDialog, owner: HWND) -> Result<Option<PathBuf>> {
	if !is_confirmed(dialog, owner)? {
		return Ok(None);
	}
	// SAFETY: a confirmed dialog has a result.
	path(&unsafe { dialog.GetResult()? }).map(Some)
}

/// Shows the dialog; false if the user closed it without choosing.
fn is_confirmed(dialog: &IFileDialog, owner: HWND) -> Result<bool> {
	// SAFETY: the owner is a live window of this thread.
	match unsafe { dialog.Show(Some(owner)) } {
		Ok(()) => Ok(true),
		Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
		Err(error) => Err(error),
	}
}

fn path(item: &IShellItem) -> Result<PathBuf> {
	// SAFETY: the name is a NUL-terminated string allocated by the shell; it is
	// copied and then freed exactly once.
	unsafe {
		let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
		let path = PathBuf::from(OsString::from_wide(name.as_wide()));
		CoTaskMemFree(Some(name.0.cast()));
		Ok(path)
	}
}

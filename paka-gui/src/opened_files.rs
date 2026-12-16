//! Opening files of an archive in the programs of their types, from copies in a
//! temporary folder.

use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::{env, process, thread};

use paka::{Archive, ContentReader, Error, IoAction};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, LPARAM};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNORMAL, WM_APP};
use windows::core::{HSTRING, PCWSTR, w};

use crate::debug_log;
use crate::dialogs::Handled;
use crate::posted;

/// Posted to the window when a copy of a file is there or failed; the `LPARAM`
/// carries which, to be taken with [`take_copied`].
pub const WM_FILE_COPIED: u32 = WM_APP + 1;

/// The bytes of a file copied at once.
const BUFFER_LEN: usize = 1 << 20;
/// The greatest of the values with which `ShellExecuteW` tells of a failure.
const LAST_SHELL_FAILURE: usize = 32;
/// `SE_ERR_NOASSOC`: no program is set to open files of the type.
const NO_PROGRAM_FOR_TYPE: usize = 31;

/// Where the copy of a file is, or why there is none.
pub type Copied = Result<PathBuf, Error>;

/// A copy of a file of an archive.
struct FileCopy {
	/// The number of the folder it lies in.
	number: u32,
	/// Weak, so that the copies do not keep a closed archive in memory.
	archive: Weak<Archive>,
	file: u32,
	/// Where it is; none while it is being made.
	path: Option<PathBuf>,
}

impl FileCopy {
	fn is_of(&self, archive: &Arc<Archive>, file: u32) -> bool {
		self.file == file && Weak::as_ptr(&self.archive) == Arc::as_ptr(archive)
	}
}

/// The copies of archived files that a window made for other programs to open,
/// in a folder of their own, which is removed with this.
pub struct OpenedFiles {
	folder: PathBuf,
	/// How many copies were started; each lies in a folder of that number, so
	/// files of one name are kept apart.
	started: Cell<u32>,
	copies: RefCell<Vec<FileCopy>>,
}

impl OpenedFiles {
	pub fn new() -> Self {
		let folder = env::temp_dir().join("Paka").join(process::id().to_string());
		OpenedFiles {
			folder,
			started: Cell::default(),
			copies: RefCell::default(),
		}
	}

	/// Where the copy of a file of the archive is, if one was made and is still
	/// there.
	pub fn copy_of(&self, archive: &Arc<Archive>, file: u32) -> Option<PathBuf> {
		let copies = self.copies.borrow();
		let copy = copies.iter().find(|copy| copy.is_of(archive, file))?;
		copy.path.clone().filter(|path| path.is_file())
	}

	/// Whether a copy is being made.
	pub fn is_copying(&self) -> bool {
		self.copies.borrow().iter().any(|copy| copy.path.is_none())
	}

	/// Starts copying a file of the archive, unless it is being copied; the
	/// window gets [`WM_FILE_COPIED`] when the copy is there or failed.
	pub fn copy(&self, archive: Arc<Archive>, file: u32, window: HWND) {
		let mut copies = self.copies.borrow_mut();
		if let Some(known) = copies.iter().position(|copy| copy.is_of(&archive, file)) {
			if copies[known].path.is_none() {
				return;
			}
			copies.swap_remove(known);
		}
		let number = self.started.get();
		self.started.set(number + 1);
		copies.push(FileCopy {
			number,
			archive: Arc::downgrade(&archive),
			file,
			path: None,
		});
		let folder = self.folder.join(number.to_string());
		let window = window.0 as usize;
		thread::spawn(move || {
			let copied: (u32, Copied) = (number, copy(&archive, file, &folder));
			posted::post(window, WM_FILE_COPIED, copied);
		});
	}

	/// Takes the path of the copy, or why there is none, out of a
	/// [`WM_FILE_COPIED`] message, and keeps the path for opening the file again.
	///
	/// # Safety
	///
	/// `lparam` must come from a `WM_FILE_COPIED` message, and each message may be
	/// passed here only once.
	pub unsafe fn take_copied(&self, lparam: LPARAM) -> Copied {
		// SAFETY: guaranteed by the caller; the copying thread posted it with `post`.
		let (number, copied): (u32, Copied) = unsafe { posted::take(lparam) };
		let mut copies = self.copies.borrow_mut();
		if let Some(known) = copies.iter().position(|copy| copy.number == number) {
			match &copied {
				Ok(path) => copies[known].path = Some(path.clone()),
				Err(_) => {
					copies.swap_remove(known);
				}
			}
		}
		copied
	}
}

impl Drop for OpenedFiles {
	fn drop(&mut self) {
		match fs::remove_dir_all(&self.folder) {
			Err(error) if error.kind() != io::ErrorKind::NotFound => {
				// A copy that a program still has open stays.
				debug_log::write(&format!("cannot remove the opened files: {error}"));
			}
			_ => {}
		}
	}
}

/// Opens the file in the program of its type, as the Explorer does; where the
/// type has none, lets the user choose one. Refusing the permission a program asks
/// for is no failure.
pub fn open(window: HWND, path: &Path) -> Handled {
	let path = HSTRING::from(path);
	let execute = |verb: PCWSTR| {
		// SAFETY: the texts live through the call.
		let instance = unsafe {
			ShellExecuteW(
				Some(window),
				verb,
				&path,
				PCWSTR::null(),
				PCWSTR::null(),
				SW_SHOWNORMAL,
			)
		};
		instance.0 as usize
	};
	let result = match execute(PCWSTR::null()) {
		NO_PROGRAM_FOR_TYPE => execute(w!("openas")),
		result => result,
	};
	if result > LAST_SHELL_FAILURE {
		return Ok(());
	}
	let error = windows::core::Error::from_thread();
	match error.code() == ERROR_CANCELLED.to_hresult() {
		true => Ok(()),
		false => Err(error.into()),
	}
}

/// Copies the file into the folder under its own name, by which programs tell
/// its type; returns where the copy is.
fn copy(archive: &Arc<Archive>, file: u32, folder: &Path) -> Copied {
	let path = folder.join(archive.entry(file).path.name());
	let failed = |action: fn(PathBuf) -> IoAction| {
		let action = action(path.clone());
		move |source| Error::Io { action, source }
	};
	fs::create_dir_all(folder).map_err(failed(IoAction::Create))?;
	let mut reader = ContentReader::new(Arc::clone(archive))?;
	let mut output = File::create(&path).map_err(failed(IoAction::Create))?;
	let mut buffer = vec![0; BUFFER_LEN];
	let mut position = 0;
	loop {
		let read = reader.read(file, position, &mut buffer)?;
		if read == 0 {
			return Ok(path);
		}
		output
			.write_all(&buffer[..read])
			.map_err(failed(IoAction::Write))?;
		position += read as u64;
	}
}

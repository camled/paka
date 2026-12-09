//! The only place in the library that calls Win32 directly.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{self, Component, Path, PathBuf, Prefix};
use std::ptr;
use std::time::Duration;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
	FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_RENAME_IGNORE_READONLY_ATTRIBUTE,
	FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS, FILE_SYNCHRONOUS_IO_NONALERT,
	NtCreateFile,
};
use windows_sys::Win32::Foundation::{
	FILETIME, GENERIC_WRITE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, SYSTEMTIME,
	UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
	DELETE, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
	FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
	FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_NO_BUFFERING,
	FILE_GENERIC_WRITE, FILE_INFO_BY_HANDLE_CLASS, FILE_NAME_NORMALIZED, FILE_RENAME_INFO,
	FILE_RENAME_INFO_0, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
	FileBasicInfo, FileDispositionInfo, FileRenameInfoEx, GetFinalPathNameByHandleW, SYNCHRONIZE,
	SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
	BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetProcessTimes, NORMAL_PRIORITY_CLASS,
	SetPriorityClass,
};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::core::BOOL;
use windows_sys::w;

use crate::Priority;

pub(crate) use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const RESTORED_ATTRIBUTES: u32 = FILE_ATTRIBUTE_READONLY
	| FILE_ATTRIBUTE_HIDDEN
	| FILE_ATTRIBUTE_SYSTEM
	| FILE_ATTRIBUTE_ARCHIVE
	| FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
const DELETE_ON_CLOSE: FILE_DISPOSITION_INFO = FILE_DISPOSITION_INFO { DeleteFile: 1 };
const KEEP_ON_CLOSE: FILE_DISPOSITION_INFO = FILE_DISPOSITION_INFO { DeleteFile: 0 };
/// The longest name NTFS gives a file, in UTF-16 units.
const MAX_NAME_LEN: usize = 255;
/// The longest path Windows accepts, in UTF-16 units.
const MAX_PATH_LEN: usize = 32_768;

/// Creates a new file that the system deletes when its handle is closed — even if
/// the process is killed — until it is committed with [`keep`].
pub(crate) fn create_pending(path: &Path) -> io::Result<File> {
	let file = OpenOptions::new()
		.write(true)
		.create_new(true)
		.access_mode(GENERIC_WRITE | DELETE)
		.open(path)?;
	mark_pending(file)
}

/// The absolute form of a path that Win32 takes literally. Below an ordinary path
/// it would open a device instead of a file named like one (`nul`, `con`).
pub(crate) fn literal_path(path: &Path) -> io::Result<PathBuf> {
	const LITERAL: &str = r"\\?\";
	const LITERAL_SHARE: &str = r"\\?\UNC\";
	let absolute = path::absolute(path)?;
	let mut components = absolute.components();
	let Some(Component::Prefix(prefix)) = components.next() else {
		return Ok(absolute);
	};
	let parts = match prefix.kind() {
		Prefix::Disk(_) => vec![LITERAL.as_ref(), absolute.as_os_str()],
		Prefix::UNC(server, share) => {
			let below_share = components.as_path().as_os_str();
			vec![
				LITERAL_SHARE.as_ref(),
				server,
				r"\".as_ref(),
				share,
				below_share,
			]
		}
		_ => return Ok(absolute),
	};
	Ok(PathBuf::from(parts.into_iter().collect::<OsString>()))
}

/// Commits a file created with [`create_pending`]: it stays on disk.
pub(crate) fn keep(file: &File) -> io::Result<()> {
	set_information(file, FileDispositionInfo, &KEEP_ON_CLOSE)
}

/// Commits a file created with [`create_pending`] in place of the file at `path`,
/// even a read-only one; the file there stays as it was until then. A file that
/// cannot take its place is not kept.
pub(crate) fn keep_in_place_of(file: &File, path: &Path) -> io::Result<()> {
	keep(file)?;
	let Err(error) = rename_over(file, path) else {
		return Ok(());
	};
	match set_information(file, FileDispositionInfo, &DELETE_ON_CLOSE) {
		Ok(()) => Err(error),
		Err(removal) => Err(not_removed_either(&error, &removal)),
	}
}

/// Moves the file to `path`, replacing the file there.
fn rename_over(file: &File, path: &Path) -> io::Result<()> {
	// The system takes the length of the name, but reads it up to its terminator.
	let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
	let terminated_bytes = mem::size_of_val(name.as_slice());
	let name_bytes = terminated_bytes - size_of::<u16>();
	let name_offset = mem::offset_of!(FILE_RENAME_INFO, FileName);
	let len = (name_offset + terminated_bytes).max(size_of::<FILE_RENAME_INFO>());
	// Whole 64-bit units align the structure as its handle needs.
	let mut buffer = vec![0u64; len.div_ceil(size_of::<u64>())];
	let information = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
	// SAFETY: the buffer is aligned for the structure and holds it with the name
	// and its terminator after its fixed part; the function is told the length of
	// both, and the handle is valid for the lifetime of `file`.
	unsafe {
		information.write(FILE_RENAME_INFO {
			Anonymous: FILE_RENAME_INFO_0 {
				Flags: FILE_RENAME_REPLACE_IF_EXISTS
					| FILE_RENAME_POSIX_SEMANTICS
					| FILE_RENAME_IGNORE_READONLY_ATTRIBUTE,
			},
			// With no directory, the name is a path, taken from the current
			// directory unless it is absolute.
			RootDirectory: ptr::null_mut(),
			FileNameLength: name_bytes as u32,
			FileName: [0],
		});
		let name_start = (&raw mut (*information).FileName).cast::<u16>();
		ptr::copy_nonoverlapping(name.as_ptr(), name_start, name.len());
		last_error_unless(SetFileInformationByHandle(
			file.as_raw_handle(),
			FileRenameInfoEx,
			information.cast(),
			len as u32,
		))
	}
}

/// Gives the file its modification time (in FILETIME units) and attributes in one call.
pub(crate) fn stamp(file: &File, modified: u64, attributes: u32) -> io::Result<()> {
	let restored = attributes & RESTORED_ATTRIBUTES;
	let information = FILE_BASIC_INFO {
		CreationTime: 0,
		LastAccessTime: 0,
		LastWriteTime: modified as i64,
		ChangeTime: 0,
		FileAttributes: if restored == 0 {
			FILE_ATTRIBUTE_NORMAL
		} else {
			restored
		},
	};
	set_information(file, FileBasicInfo, &information)
}

/// Gives the current process, all of its threads included, the priority class
/// that stands for `priority`.
pub(crate) fn set_process_priority(priority: Priority) -> io::Result<()> {
	let class = match priority {
		Priority::Normal => NORMAL_PRIORITY_CLASS,
		Priority::Low => BELOW_NORMAL_PRIORITY_CLASS,
	};
	// SAFETY: the pseudo handle of the current process is always valid.
	last_error_unless(unsafe { SetPriorityClass(GetCurrentProcess(), class) })
}

/// The physical memory that programs may take now without the system paging out
/// another, in bytes.
pub(crate) fn available_memory() -> io::Result<u64> {
	let mut status = MEMORYSTATUSEX {
		dwLength: size_of::<MEMORYSTATUSEX>() as u32,
		..Default::default()
	};
	// SAFETY: the structure is as long as its first field says.
	last_error_unless(unsafe { GlobalMemoryStatusEx(&mut status) })?;
	Ok(status.ullAvailPhys)
}

/// The processor time every thread of the process took so far, in the system and
/// in its own code.
pub fn process_cpu_time() -> Duration {
	let mut times = [FILETIME::default(); 4];
	let [creation, exit, kernel, user] = &mut times;
	// SAFETY: every pointer refers to a valid, live structure on the stack.
	let read = unsafe { GetProcessTimes(GetCurrentProcess(), creation, exit, kernel, user) };
	assert_ne!(read, 0, "the process may always read its own times");
	let hundreds_of_nanos =
		|time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
	Duration::from_nanos(100 * (hundreds_of_nanos(kernel) + hundreds_of_nanos(user)))
}

/// Whether the system sets apps dark; light when it says nothing.
pub fn apps_use_dark_theme() -> bool {
	let mut is_light = 1u32;
	let mut size = size_of::<u32>() as u32;
	// SAFETY: the key and the value are NUL-terminated, and the buffer is a live
	// DWORD of the size the function is told.
	let read = unsafe {
		RegGetValueW(
			HKEY_CURRENT_USER,
			w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
			w!("AppsUseLightTheme"),
			RRF_RT_REG_DWORD,
			ptr::null_mut(),
			(&raw mut is_light).cast(),
			&raw mut size,
		)
	};
	read == 0 && is_light == 0
}

/// A FILETIME value as local time, `YYYY-MM-DD hh:mm:ss`.
pub(crate) fn local_timestamp(filetime: u64) -> Option<String> {
	let utc = FILETIME {
		dwLowDateTime: filetime as u32,
		dwHighDateTime: (filetime >> 32) as u32,
	};
	let mut system = SYSTEMTIME::default();
	let mut local = SYSTEMTIME::default();
	// SAFETY: every pointer refers to a valid, live structure on the stack; a null
	// time-zone pointer means the current time zone.
	let converted = unsafe {
		FileTimeToSystemTime(&utc, &mut system) != 0
			&& SystemTimeToTzSpecificLocalTime(ptr::null(), &system, &mut local) != 0
	};
	converted.then(|| {
		format!(
			"{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
			local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
		)
	})
}

/// Opens a file for reading past the system's cache: every read starts and ends
/// on a boundary of the disk's sectors, in the file and in memory.
pub(crate) fn open_unbuffered(path: &Path) -> io::Result<File> {
	OpenOptions::new()
		.read(true)
		.custom_flags(FILE_FLAG_NO_BUFFERING)
		.open(path)
}

/// Opens a directory so that files can be created in it with [`create_pending_in`].
pub(crate) fn open_directory(path: &Path) -> io::Result<File> {
	OpenOptions::new()
		.access_mode(FILE_TRAVERSE | SYNCHRONIZE)
		.custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
		.open(path)
}

/// Creates a new file of the given length in an open directory; like the files of
/// [`create_pending`], it is deleted on closing until it is committed with [`keep`].
/// The name is taken literally, so it must be a single component that Win32 would
/// not rewrite.
pub(crate) fn create_pending_in(directory: &File, name: &str, len: u64) -> io::Result<File> {
	mark_pending(create_in(directory, name, len)?)
}

/// Marks a new file to be deleted on closing. A file that cannot be marked is
/// removed, since it would stay behind.
fn mark_pending(file: File) -> io::Result<File> {
	let Err(error) = set_information(&file, FileDispositionInfo, &DELETE_ON_CLOSE) else {
		return Ok(file);
	};
	match remove(file) {
		Ok(()) => Err(error),
		Err(removal) => Err(not_removed_either(&error, &removal)),
	}
}

/// The error of a new file that failed and could not be removed after it.
fn not_removed_either(error: &io::Error, removal: &io::Error) -> io::Error {
	io::Error::new(
		error.kind(),
		format!("{error}; the new file cannot be removed either: {removal}"),
	)
}

/// Closes the file and deletes it.
fn remove(file: File) -> io::Result<()> {
	let path = final_path(&file)?;
	drop(file);
	fs::remove_file(path)
}

/// The path the system opened the file at.
fn final_path(file: &File) -> io::Result<PathBuf> {
	let mut buffer = vec![0; MAX_PATH_LEN];
	// SAFETY: the handle is valid for the lifetime of `file`, and the buffer is as
	// long as the function is told.
	let len = unsafe {
		GetFinalPathNameByHandleW(
			file.as_raw_handle(),
			buffer.as_mut_ptr(),
			buffer.len() as u32,
			FILE_NAME_NORMALIZED,
		)
	} as usize;
	match buffer.get(..len) {
		Some(path) if len != 0 => Ok(PathBuf::from(OsString::from_wide(path))),
		_ => Err(io::Error::last_os_error()),
	}
}

fn create_in(directory: &File, name: &str, len: u64) -> io::Result<File> {
	let mut wide_name = [0; MAX_NAME_LEN];
	let mut units = 0;
	for unit in name.encode_utf16() {
		*wide_name
			.get_mut(units)
			.ok_or(io::ErrorKind::InvalidFilename)? = unit;
		units += 1;
	}
	let name_bytes = (units * size_of::<u16>()) as u16;
	let name = UNICODE_STRING {
		Length: name_bytes,
		MaximumLength: name_bytes,
		Buffer: wide_name.as_mut_ptr(),
	};
	let object = OBJECT_ATTRIBUTES {
		Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
		RootDirectory: directory.as_raw_handle(),
		ObjectName: &name,
		Attributes: OBJ_CASE_INSENSITIVE,
		SecurityDescriptor: ptr::null(),
		SecurityQualityOfService: ptr::null(),
	};
	let mut handle = ptr::null_mut();
	let mut status_block = IO_STATUS_BLOCK::default();
	// Reserving the space while creating the file saves extending it on the write.
	let allocation = len as i64;
	// SAFETY: every pointer refers to a live structure on the stack, the name
	// structure describes the initialized part of its buffer, and the directory
	// handle is valid for the lifetime of `directory`.
	let status = unsafe {
		NtCreateFile(
			&mut handle,
			FILE_GENERIC_WRITE | DELETE,
			&object,
			&mut status_block,
			&allocation,
			FILE_ATTRIBUTE_NORMAL,
			FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
			FILE_CREATE,
			FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
			ptr::null(),
			0,
		)
	};
	if status < 0 {
		// SAFETY: the function only translates the number.
		let code = unsafe { RtlNtStatusToDosError(status) };
		return Err(io::Error::from_raw_os_error(code as i32));
	}
	// SAFETY: the call succeeded, so the handle is an open file that nothing else owns.
	Ok(unsafe { File::from_raw_handle(handle) })
}

fn set_information<T>(
	file: &File,
	class: FILE_INFO_BY_HANDLE_CLASS,
	information: &T,
) -> io::Result<()> {
	// SAFETY: the handle is valid for the lifetime of `file`, and `information` points
	// to a structure of the size passed in the call; every caller passes the class that
	// matches the structure type.
	last_error_unless(unsafe {
		SetFileInformationByHandle(
			file.as_raw_handle(),
			class,
			ptr::from_ref(information).cast(),
			size_of::<T>() as u32,
		)
	})
}

/// The outcome of a Win32 call that returns zero when it fails.
fn last_error_unless(succeeded: BOOL) -> io::Result<()> {
	match succeeded {
		0 => Err(io::Error::last_os_error()),
		_ => Ok(()),
	}
}

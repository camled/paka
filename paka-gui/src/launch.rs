//! What the command line asks the program to do. Besides a bare archive, which
//! the file type association passes, the commands come from the menus of the
//! Explorer (paka-shell). The paths the user selected there come in a list file,
//! because thousands of them would not fit on a command line.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use paka_naming::{LIST_SEPARATOR, command, is_list_path};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_GENERIC_READ};

/// What the program was started for.
#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
	/// `paka-gui`: the main window.
	Window,
	/// `paka-gui <archive>`: the main window with the archive open.
	Archive(PathBuf),
	/// `paka-gui add <folder> <list>`: the window that packs the listed paths,
	/// suggesting an archive in the folder.
	Add { folder: PathBuf, list: PathBuf },
	/// `paka-gui add-to <archive> <list>`: packing the listed paths into the
	/// archive at once.
	AddTo { archive: PathBuf, list: PathBuf },
	/// `paka-gui extract <list>`: the window that extracts the listed archives.
	Extract { list: PathBuf },
	/// `paka-gui extract-here <folder> <list>`: extracting the listed archives
	/// straight into the folder at once.
	ExtractHere { folder: PathBuf, list: PathBuf },
	/// `paka-gui extract-into-folders <folder> <list>`: extracting each listed
	/// archive into a folder named after it in the folder at once.
	ExtractIntoFolders { folder: PathBuf, list: PathBuf },
}

/// Reads the arguments that follow the name of the program.
pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Option<Launch> {
	let mut arguments = arguments.into_iter().map(PathBuf::from);
	let Some(command) = arguments.next() else {
		return Some(Launch::Window);
	};
	let name = command.to_string_lossy().into_owned();
	let launch = match name.as_str() {
		command::ADD => Launch::Add {
			folder: arguments.next()?,
			list: arguments.next()?,
		},
		command::ADD_TO => Launch::AddTo {
			archive: arguments.next()?,
			list: arguments.next()?,
		},
		command::EXTRACT => Launch::Extract {
			list: arguments.next()?,
		},
		command::EXTRACT_HERE => Launch::ExtractHere {
			folder: arguments.next()?,
			list: arguments.next()?,
		},
		command::EXTRACT_INTO_FOLDERS => Launch::ExtractIntoFolders {
			folder: arguments.next()?,
			list: arguments.next()?,
		},
		_ => Launch::Archive(command),
	};
	arguments.next().is_none().then_some(launch)
}

/// The paths in a list file, which is deleted: UTF-16 in the byte order of the
/// processor, separated by [`LIST_SEPARATOR`]. Any other file is refused.
pub fn take_list(list: &Path) -> io::Result<Vec<PathBuf>> {
	if !is_list_path(list) {
		let message = format!("{} is not a list of paths", list.display());
		return Err(io::Error::new(ErrorKind::InvalidInput, message));
	}
	// The file goes when it is closed, so it is read only if it can be deleted.
	let mut file = OpenOptions::new()
		.access_mode(FILE_GENERIC_READ.0 | DELETE.0)
		.custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
		.open(list)?;
	let mut bytes = Vec::new();
	file.read_to_end(&mut bytes)?;
	let units: Vec<u16> = bytes
		.as_chunks::<2>()
		.0
		.iter()
		.map(|&pair| u16::from_ne_bytes(pair))
		.collect();
	let paths = units
		.split(|&unit| unit == LIST_SEPARATOR)
		.filter(|path| !path.is_empty())
		.map(|path| PathBuf::from(OsString::from_wide(path)))
		.collect();
	Ok(paths)
}

#[cfg(test)]
mod tests {
	use std::fs;
	use std::os::windows::ffi::OsStrExt;
	use std::process;

	use super::*;

	fn launch(arguments: &[&str]) -> Option<Launch> {
		parse(arguments.iter().map(OsString::from))
	}

	#[test]
	fn no_arguments_open_the_main_window() {
		assert_eq!(launch(&[]), Some(Launch::Window));
	}

	#[test]
	fn a_path_opens_the_archive() {
		let expected = Launch::Archive(PathBuf::from(r"C:\a.paka"));
		assert_eq!(launch(&[r"C:\a.paka"]), Some(expected));
	}

	#[test]
	fn add_takes_the_folder_and_the_list() {
		let expected = Launch::Add {
			folder: PathBuf::from(r"C:\out"),
			list: PathBuf::from(r"C:\list"),
		};
		assert_eq!(launch(&["add", r"C:\out", r"C:\list"]), Some(expected));
	}

	#[test]
	fn add_to_takes_the_archive_and_the_list() {
		let expected = Launch::AddTo {
			archive: PathBuf::from(r"C:\out\a.paka"),
			list: PathBuf::from(r"C:\list"),
		};
		assert_eq!(
			launch(&["add-to", r"C:\out\a.paka", r"C:\list"]),
			Some(expected)
		);
	}

	#[test]
	fn extract_here_takes_the_folder_and_the_list() {
		let expected = Launch::ExtractHere {
			folder: PathBuf::from(r"C:\out"),
			list: PathBuf::from(r"C:\list"),
		};
		assert_eq!(
			launch(&["extract-here", r"C:\out", r"C:\list"]),
			Some(expected)
		);
	}

	#[test]
	fn extract_into_folders_takes_the_folder_and_the_list() {
		let expected = Launch::ExtractIntoFolders {
			folder: PathBuf::from(r"C:\out"),
			list: PathBuf::from(r"C:\list"),
		};
		assert_eq!(
			launch(&["extract-into-folders", r"C:\out", r"C:\list"]),
			Some(expected)
		);
	}

	#[test]
	fn a_command_without_its_arguments_is_rejected() {
		assert_eq!(launch(&["add", r"C:\out"]), None);
	}

	#[test]
	fn extra_arguments_are_rejected() {
		assert_eq!(launch(&["extract", r"C:\list", "more"]), None);
	}

	#[test]
	fn a_list_file_gives_its_paths_and_is_deleted() {
		let list = paka_naming::list_path(process::id(), u32::MAX);
		let text: Vec<u16> = OsString::from("C:\\zdjęcia\nD:\\a b.txt\n")
			.encode_wide()
			.collect();
		let bytes: Vec<u8> = text.iter().flat_map(|unit| unit.to_ne_bytes()).collect();
		fs::write(&list, bytes).unwrap();
		let paths = take_list(&list).unwrap();
		assert_eq!(
			paths,
			[PathBuf::from("C:\\zdjęcia"), PathBuf::from("D:\\a b.txt")]
		);
		assert!(!list.exists());
	}

	#[test]
	fn a_file_that_is_not_a_list_is_refused_and_kept() {
		let file = std::env::temp_dir().join(format!("paka-gui-test-{}.txt", process::id()));
		fs::write(&file, b"contents").unwrap();
		let taken = take_list(&file);
		let is_kept = file.exists();
		fs::remove_file(&file).unwrap();
		assert!(taken.is_err());
		assert!(is_kept);
	}
}

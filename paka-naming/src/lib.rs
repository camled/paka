//! The names Paka gives new archives, shared by its window and its Explorer
//! menus, so that the menu names the archive the window would suggest; and the
//! commands and list files through which the menus pass paths to the window.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The extension of archives, without the dot.
pub const EXTENSION: &str = "paka";
/// The separator of the paths in a list file: a character no path can contain.
pub const LIST_SEPARATOR: u16 = b'\n' as u16;
const LIST_PREFIX: &str = "paka-";
const LIST_EXTENSION: &str = "list";

/// The first argument the menus start the window with: what to do with the paths
/// that follow.
pub mod command {
	pub const ADD: &str = "add";
	pub const ADD_TO: &str = "add-to";
	pub const EXTRACT: &str = "extract";
	pub const EXTRACT_HERE: &str = "extract-here";
	pub const EXTRACT_INTO_FOLDERS: &str = "extract-into-folders";
}

/// The file name of the archive for packing the sources: named after the only
/// source (a file without its extension), or after the folder the sources are
/// in. `None` when that is the root of a drive, which has no name.
pub fn archive_name(sources: &[PathBuf], is_directory: impl Fn(&Path) -> bool) -> Option<OsString> {
	let name = match sources {
		[source] if is_directory(source) => source.file_name(),
		[source] => source.file_stem(),
		_ => sources.first()?.parent()?.file_name(),
	}?;
	Some(archive_file_name(name))
}

/// `name` with the extension of archives.
pub fn archive_file_name(name: &OsStr) -> OsString {
	let mut file_name = name.to_owned();
	file_name.push(".");
	file_name.push(EXTENSION);
	file_name
}

/// Whether the path names an archive, by its extension in any letter case.
pub fn is_archive(path: &Path) -> bool {
	path.extension()
		.is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
}

/// A list file, through which the Explorer menus pass the selected paths to the
/// window: in the temporary folder, told apart by the process that writes it and
/// a number.
pub fn list_path(process: u32, number: u32) -> PathBuf {
	env::temp_dir().join(format!("{LIST_PREFIX}{process}-{number}.{LIST_EXTENSION}"))
}

/// Whether the path names a list file, as [`list_path`] gives them.
pub fn is_list_path(path: &Path) -> bool {
	let name = path.file_name().and_then(OsStr::to_str);
	path.parent() == Some(env::temp_dir().as_path())
		&& name.is_some_and(|name| name.starts_with(LIST_PREFIX))
		&& path.extension() == Some(OsStr::new(LIST_EXTENSION))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn paths(paths: &[&str]) -> Vec<PathBuf> {
		paths.iter().map(PathBuf::from).collect()
	}

	#[test]
	fn a_single_file_names_the_archive_without_its_extension() {
		let name = archive_name(&paths(&[r"C:\a\report.docx"]), |_| false);
		assert_eq!(name, Some(OsString::from("report.paka")));
	}

	#[test]
	fn a_single_folder_names_the_archive_with_the_whole_name() {
		let name = archive_name(&paths(&[r"C:\a\v1.2"]), |_| true);
		assert_eq!(name, Some(OsString::from("v1.2.paka")));
	}

	#[test]
	fn several_sources_name_the_archive_after_their_folder() {
		let name = archive_name(&paths(&[r"C:\photos\a.jpg", r"C:\photos\b.jpg"]), |_| false);
		assert_eq!(name, Some(OsString::from("photos.paka")));
	}

	#[test]
	fn several_sources_at_the_root_of_a_drive_have_no_name() {
		assert_eq!(
			archive_name(&paths(&[r"C:\a.txt", r"C:\b.txt"]), |_| false),
			None
		);
	}

	#[test]
	fn the_extension_of_archives_is_recognized_in_any_case() {
		assert!(is_archive(Path::new(r"C:\a.PAKA")));
	}

	#[test]
	fn other_files_are_not_archives() {
		assert!(!is_archive(Path::new(r"C:\a.paka.txt")));
	}

	#[test]
	fn a_list_path_is_recognized() {
		assert!(is_list_path(&list_path(12, 3)));
	}

	#[test]
	fn a_file_outside_the_temporary_folder_is_not_a_list() {
		assert!(!is_list_path(Path::new(r"C:\documents\paka-12-3.list")));
	}

	#[test]
	fn another_file_in_the_temporary_folder_is_not_a_list() {
		assert!(!is_list_path(&env::temp_dir().join("notes.txt")));
	}
}

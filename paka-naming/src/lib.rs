//! The names Paka gives new archives, shared by its window and its Explorer
//! menus, so that the menu names the archive the window would suggest.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The extension of archives, without the dot.
pub const EXTENSION: &str = "paka";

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
}

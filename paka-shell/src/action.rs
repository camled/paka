//! What the Paka menu offers for the items the user selected or dragged.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use paka_naming::{archive_file_name, archive_name, command, is_archive};

use crate::module::Text;

/// Stands for the name of each archive in the menu, as in 7-Zip.
const EVERY_ARCHIVE: &str = "*";

/// The command of the Paka menu, which runs paka-gui.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
	/// Pack the items into an archive suggested in the folder.
	Add { folder: PathBuf },
	/// Pack the items into the archive at once.
	AddTo { archive: PathBuf },
	/// Extract the archives into a folder the user chooses.
	Extract,
	/// Extract the archives straight into the folder at once.
	ExtractHere { folder: PathBuf },
	/// Extract each archive into a folder named after it in the folder at once.
	ExtractIntoFolders { folder: PathBuf },
}

impl Action {
	/// For the menu of the items the user selected: extracting when all of
	/// them are archives, packing next to them otherwise.
	pub fn for_selection(items: &[PathBuf], is_directory: impl Fn(&Path) -> bool) -> Vec<Self> {
		let Some(folder) = items.first().and_then(|first| first.parent()) else {
			return Vec::new();
		};
		match are_archives(items) {
			true => vec![Action::Extract],
			false => packing(folder, items, is_directory),
		}
	}

	/// For the menu of the items the user dragged with the right mouse button
	/// into `folder`: extracting there when all of them are archives, packing
	/// there otherwise.
	pub fn for_drop(
		items: &[PathBuf],
		folder: &Path,
		is_directory: impl Fn(&Path) -> bool,
	) -> Vec<Self> {
		match (items.is_empty(), are_archives(items)) {
			(true, _) => Vec::new(),
			(false, true) => vec![
				Action::ExtractHere {
					folder: folder.to_owned(),
				},
				Action::ExtractIntoFolders {
					folder: folder.to_owned(),
				},
			],
			(false, false) => packing(folder, items, is_directory),
		}
	}

	/// The text of the menu item for the items.
	pub fn label(&self, items: &[PathBuf]) -> Vec<u16> {
		match self {
			Action::Add { .. } => Text::Add.load(),
			Action::AddTo { archive } => {
				Text::AddTo.format(&menu_text(archive.file_name().unwrap_or_default()))
			}
			Action::Extract => Text::Extract.load(),
			Action::ExtractHere { .. } => Text::ExtractHere.load(),
			Action::ExtractIntoFolders { .. } => {
				Text::ExtractIntoFolders.format(&menu_text(extraction_folder_name(items)))
			}
		}
	}

	/// The arguments of paka-gui before the list of the items.
	pub fn arguments(&self) -> Vec<OsString> {
		match self {
			Action::Add { folder } => vec![command::ADD.into(), folder.into()],
			Action::AddTo { archive } => vec![command::ADD_TO.into(), archive.into()],
			Action::Extract => vec![command::EXTRACT.into()],
			Action::ExtractHere { folder } => vec![command::EXTRACT_HERE.into(), folder.into()],
			Action::ExtractIntoFolders { folder } => {
				vec![command::EXTRACT_INTO_FOLDERS.into(), folder.into()]
			}
		}
	}
}

/// Packing the items into `folder`: in the window, or at once into the archive
/// the window would suggest.
fn packing(folder: &Path, items: &[PathBuf], is_directory: impl Fn(&Path) -> bool) -> Vec<Action> {
	let name = archive_name(items, is_directory).unwrap_or_else(default_archive_name);
	vec![
		Action::Add {
			folder: folder.to_owned(),
		},
		Action::AddTo {
			archive: folder.join(name),
		},
	]
}

/// The file name of an archive whose sources give it no name.
fn default_archive_name() -> OsString {
	archive_file_name(&OsString::from_wide(&Text::DefaultArchiveName.load()))
}

/// The name of the folder an archive is extracted into, as the menu shows it:
/// the name of the only archive without its extension, or `*` for several.
fn extraction_folder_name(archives: &[PathBuf]) -> &OsStr {
	match archives {
		[archive] => archive.file_stem().unwrap_or_default(),
		_ => OsStr::new(EVERY_ARCHIVE),
	}
}

/// A name as the text of a menu item gives it: an `&` alone would underline the
/// letter after it.
fn menu_text(name: &OsStr) -> OsString {
	name.to_string_lossy().replace('&', "&&").into()
}

fn are_archives(items: &[PathBuf]) -> bool {
	items.iter().all(|item| is_archive(item))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn paths(paths: &[&str]) -> Vec<PathBuf> {
		paths.iter().map(PathBuf::from).collect()
	}

	/// Packing into `folder` in the window or at once into `archive`.
	fn packing_into(folder: &str, archive: &str) -> [Action; 2] {
		[
			Action::Add {
				folder: PathBuf::from(folder),
			},
			Action::AddTo {
				archive: PathBuf::from(archive),
			},
		]
	}

	#[test]
	fn selected_archives_are_extracted() {
		let items = paths(&[r"C:\a.paka", r"C:\b.PAKA"]);
		assert_eq!(Action::for_selection(&items, |_| false), [Action::Extract]);
	}

	#[test]
	fn selected_files_are_packed_next_to_them_into_an_archive_named_after_their_folder() {
		let items = paths(&[r"C:\photos\a.jpg", r"C:\photos\b"]);
		let expected = packing_into(r"C:\photos", r"C:\photos\photos.paka");
		assert_eq!(Action::for_selection(&items, |_| false), expected);
	}

	#[test]
	fn a_selected_folder_is_packed_into_an_archive_named_after_it() {
		let items = paths(&[r"C:\x\v1.2"]);
		let expected = packing_into(r"C:\x", r"C:\x\v1.2.paka");
		assert_eq!(Action::for_selection(&items, |_| true), expected);
	}

	#[test]
	fn archives_selected_with_other_files_are_packed() {
		let items = paths(&[r"C:\x\a.paka", r"C:\x\b.txt"]);
		let expected = packing_into(r"C:\x", r"C:\x\x.paka");
		assert_eq!(Action::for_selection(&items, |_| false), expected);
	}

	#[test]
	fn nothing_selected_offers_nothing() {
		assert_eq!(Action::for_selection(&[], |_| false), []);
	}

	#[test]
	fn dropped_archives_are_extracted_here_or_into_folders_named_after_them() {
		let items = paths(&[r"C:\a.paka"]);
		let folder = PathBuf::from(r"D:\target");
		let expected = [
			Action::ExtractHere {
				folder: folder.clone(),
			},
			Action::ExtractIntoFolders { folder },
		];
		assert_eq!(
			Action::for_drop(&items, Path::new(r"D:\target"), |_| false),
			expected
		);
	}

	#[test]
	fn the_folder_of_one_archive_is_named_after_it() {
		let archives = paths(&[r"C:\photos.paka"]);
		assert_eq!(extraction_folder_name(&archives), "photos");
	}

	#[test]
	fn the_folders_of_several_archives_are_shown_as_a_star() {
		let archives = paths(&[r"C:\a.paka", r"C:\b.paka"]);
		assert_eq!(extraction_folder_name(&archives), EVERY_ARCHIVE);
	}

	#[test]
	fn an_ampersand_of_a_name_is_doubled_in_the_menu() {
		assert_eq!(menu_text(OsStr::new("Q&A.paka")), "Q&&A.paka");
	}

	#[test]
	fn dropped_files_are_packed_where_they_were_dropped() {
		let items = paths(&[r"C:\a.txt"]);
		let expected = packing_into(r"D:\target", r"D:\target\a.paka");
		assert_eq!(
			Action::for_drop(&items, Path::new(r"D:\target"), |_| false),
			expected
		);
	}
}

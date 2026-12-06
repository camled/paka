//! What the Paka menu offers for the items the user selected or dragged.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::module::Text;

const ARCHIVE_EXTENSION: &str = "paka";
/// Stands for the name of each archive in the menu, as in 7-Zip.
const EVERY_ARCHIVE: &str = "*";

/// The command of the Paka menu, which runs paka-gui.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
	/// Pack the items into an archive suggested in the folder.
	Add { folder: PathBuf },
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
	pub fn for_selection(items: &[PathBuf]) -> Vec<Self> {
		let Some(folder) = items.first().and_then(|first| first.parent()) else {
			return Vec::new();
		};
		match are_archives(items) {
			true => vec![Action::Extract],
			false => vec![Action::Add {
				folder: folder.to_owned(),
			}],
		}
	}

	/// For the menu of the items the user dragged with the right mouse button
	/// into `folder`: extracting there when all of them are archives, packing
	/// there otherwise.
	pub fn for_drop(items: &[PathBuf], folder: &Path) -> Vec<Self> {
		let folder = folder.to_owned();
		match (items.is_empty(), are_archives(items)) {
			(true, _) => Vec::new(),
			(false, true) => vec![
				Action::ExtractHere {
					folder: folder.clone(),
				},
				Action::ExtractIntoFolders { folder },
			],
			(false, false) => vec![Action::Add { folder }],
		}
	}

	/// The text of the menu item for the items.
	pub fn label(&self, items: &[PathBuf]) -> Vec<u16> {
		match self {
			Action::Add { .. } => Text::Add.load(),
			Action::Extract => Text::Extract.load(),
			Action::ExtractHere { .. } => Text::ExtractHere.load(),
			Action::ExtractIntoFolders { .. } => {
				Text::ExtractIntoFolders.format(&extraction_folder_name(items))
			}
		}
	}

	/// The arguments of paka-gui before the list of the items.
	pub fn arguments(&self) -> Vec<OsString> {
		match self {
			Action::Add { folder } => vec!["add".into(), folder.into()],
			Action::Extract => vec!["extract".into()],
			Action::ExtractHere { folder } => vec!["extract-here".into(), folder.into()],
			Action::ExtractIntoFolders { folder } => {
				vec!["extract-into-folders".into(), folder.into()]
			}
		}
	}
}

/// The name of the folder an archive is extracted into, as the menu shows it:
/// the name of the only archive without its extension, or `*` for several.
fn extraction_folder_name(archives: &[PathBuf]) -> OsString {
	match archives {
		[archive] => archive.file_stem().unwrap_or_default().to_owned(),
		_ => OsString::from(EVERY_ARCHIVE),
	}
}

fn are_archives(items: &[PathBuf]) -> bool {
	items.iter().all(|item| {
		item.extension()
			.is_some_and(|extension| extension.eq_ignore_ascii_case(ARCHIVE_EXTENSION))
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn paths(paths: &[&str]) -> Vec<PathBuf> {
		paths.iter().map(PathBuf::from).collect()
	}

	#[test]
	fn selected_archives_are_extracted() {
		let items = paths(&[r"C:\a.paka", r"C:\b.PAKA"]);
		assert_eq!(Action::for_selection(&items), [Action::Extract]);
	}

	#[test]
	fn selected_files_are_packed_next_to_them() {
		let items = paths(&[r"C:\photos\a.jpg", r"C:\photos\b"]);
		let expected = Action::Add {
			folder: PathBuf::from(r"C:\photos"),
		};
		assert_eq!(Action::for_selection(&items), [expected]);
	}

	#[test]
	fn archives_selected_with_other_files_are_packed() {
		let items = paths(&[r"C:\x\a.paka", r"C:\x\b.txt"]);
		let expected = Action::Add {
			folder: PathBuf::from(r"C:\x"),
		};
		assert_eq!(Action::for_selection(&items), [expected]);
	}

	#[test]
	fn nothing_selected_offers_nothing() {
		assert_eq!(Action::for_selection(&[]), []);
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
		assert_eq!(Action::for_drop(&items, Path::new(r"D:\target")), expected);
	}

	#[test]
	fn the_folder_of_one_archive_is_named_after_it() {
		let name = extraction_folder_name(&paths(&[r"C:\photos.paka"]));
		assert_eq!(name, "photos");
	}

	#[test]
	fn the_folders_of_several_archives_are_shown_as_a_star() {
		let name = extraction_folder_name(&paths(&[r"C:\a.paka", r"C:\b.paka"]));
		assert_eq!(name, EVERY_ARCHIVE);
	}

	#[test]
	fn dropped_files_are_packed_where_they_were_dropped() {
		let items = paths(&[r"C:\a.txt"]);
		let expected = Action::Add {
			folder: PathBuf::from(r"D:\target"),
		};
		assert_eq!(
			Action::for_drop(&items, Path::new(r"D:\target")),
			[expected]
		);
	}
}

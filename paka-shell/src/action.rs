//! What the Paka menu offers for the items the user selected or dragged.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::module::Text;

const ARCHIVE_EXTENSION: &str = "paka";

/// The command of the Paka menu, which runs paka-gui.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
	/// Pack the items into an archive suggested in the folder.
	Add { folder: PathBuf },
	/// Extract the archives into a folder the user chooses.
	Extract,
	/// Extract the archives into the folder at once.
	ExtractHere { folder: PathBuf },
}

impl Action {
	/// For the menu of the items the user selected: extracting when all of
	/// them are archives, packing next to them otherwise.
	pub fn for_selection(items: &[PathBuf]) -> Option<Self> {
		let first = items.first()?;
		match are_archives(items) {
			true => Some(Action::Extract),
			false => Some(Action::Add {
				folder: first.parent()?.to_owned(),
			}),
		}
	}

	/// For the menu of the items the user dragged with the right mouse button
	/// into `folder`: extracting there when all of them are archives, packing
	/// there otherwise.
	pub fn for_drop(items: &[PathBuf], folder: &Path) -> Option<Self> {
		let folder = folder.to_owned();
		match (items.is_empty(), are_archives(items)) {
			(true, _) => None,
			(false, true) => Some(Action::ExtractHere { folder }),
			(false, false) => Some(Action::Add { folder }),
		}
	}

	/// The text of the menu item.
	pub fn text(&self) -> Text {
		match self {
			Action::Add { .. } => Text::Add,
			Action::Extract => Text::Extract,
			Action::ExtractHere { .. } => Text::ExtractHere,
		}
	}

	/// The arguments of paka-gui before the list of the items.
	pub fn arguments(&self) -> Vec<OsString> {
		match self {
			Action::Add { folder } => vec!["add".into(), folder.into()],
			Action::Extract => vec!["extract".into()],
			Action::ExtractHere { folder } => vec!["extract-here".into(), folder.into()],
		}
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
		assert_eq!(Action::for_selection(&items), Some(Action::Extract));
	}

	#[test]
	fn selected_files_are_packed_next_to_them() {
		let items = paths(&[r"C:\photos\a.jpg", r"C:\photos\b"]);
		let expected = Action::Add {
			folder: PathBuf::from(r"C:\photos"),
		};
		assert_eq!(Action::for_selection(&items), Some(expected));
	}

	#[test]
	fn archives_selected_with_other_files_are_packed() {
		let items = paths(&[r"C:\x\a.paka", r"C:\x\b.txt"]);
		let expected = Action::Add {
			folder: PathBuf::from(r"C:\x"),
		};
		assert_eq!(Action::for_selection(&items), Some(expected));
	}

	#[test]
	fn nothing_selected_offers_nothing() {
		assert_eq!(Action::for_selection(&[]), None);
	}

	#[test]
	fn dropped_archives_are_extracted_where_they_were_dropped() {
		let items = paths(&[r"C:\a.paka"]);
		let expected = Action::ExtractHere {
			folder: PathBuf::from(r"D:\target"),
		};
		assert_eq!(
			Action::for_drop(&items, Path::new(r"D:\target")),
			Some(expected)
		);
	}

	#[test]
	fn dropped_files_are_packed_where_they_were_dropped() {
		let items = paths(&[r"C:\a.txt"]);
		let expected = Action::Add {
			folder: PathBuf::from(r"D:\target"),
		};
		assert_eq!(
			Action::for_drop(&items, Path::new(r"D:\target")),
			Some(expected)
		);
	}
}

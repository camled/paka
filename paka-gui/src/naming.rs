//! The names the windows suggest for new archives and for extraction folders.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::iter;
use std::path::{Path, PathBuf};

use paka_naming::{archive_file_name, archive_name};

use crate::strings::Text;

/// The archive suggested for packing the sources into `folder`, with a general
/// name when the sources give none.
pub fn archive_suggestion(folder: &Path, sources: &[PathBuf]) -> PathBuf {
	let name = archive_name(sources, Path::is_dir)
		.unwrap_or_else(|| archive_file_name(&OsString::from(Text::DefaultArchiveName.load())));
	folder.join(name)
}

/// The folder suggested for extracting archives: the [`named_destination`] in
/// the folder the first one is in.
pub fn suggested_destination(archives: &[PathBuf]) -> PathBuf {
	let folder = archives
		.first()
		.and_then(|first| first.parent())
		.unwrap_or(Path::new(""));
	named_destination(folder, archives)
}

/// The destination in `folder` that [`extraction_targets`] turns into a folder
/// named after each archive: for one archive, a folder named after it; for
/// several, `folder` itself.
pub fn named_destination(folder: &Path, archives: &[PathBuf]) -> PathBuf {
	match archives {
		[archive] => folder.join(archive.file_stem().unwrap_or_default()),
		_ => folder.to_owned(),
	}
}

/// Where each archive is extracted to when the user chose `destination`: one
/// archive straight into it, several each into a folder of its own named after
/// it.
pub fn extraction_targets(destination: &Path, archives: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
	if let [archive] = archives {
		return vec![(archive.clone(), destination.to_owned())];
	}
	let mut taken = HashSet::new();
	let mut target = |archive: &PathBuf| match archive.file_stem() {
		Some(stem) => {
			let name = untaken_name(stem, &taken);
			taken.insert(folded(&name));
			destination.join(name)
		}
		None => destination.to_owned(),
	};
	archives
		.iter()
		.map(|archive| (archive.clone(), target(archive)))
		.collect()
}

/// The name, or the first of `name (2)`, `name (3)`... whose [`folded`] form is
/// not taken.
fn untaken_name(name: &OsStr, taken: &HashSet<String>) -> OsString {
	let numbered = (2..).map(|number: u32| {
		let mut numbered = name.to_owned();
		numbered.push(format!(" ({number})"));
		numbered
	});
	iter::once(name.to_owned())
		.chain(numbered)
		.find(|candidate| !taken.contains(&folded(candidate)))
		.expect("fewer names are taken than there are numbers")
}

/// A name ignoring case, as Windows compares names.
fn folded(name: &OsStr) -> String {
	name.to_string_lossy().to_lowercase()
}

/// Where each archive is extracted to when all go straight into `destination`.
pub fn shared_targets(destination: &Path, archives: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
	archives
		.iter()
		.map(|archive| (archive.clone(), destination.to_owned()))
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn paths(paths: &[&str]) -> Vec<PathBuf> {
		paths.iter().map(PathBuf::from).collect()
	}

	#[test]
	fn one_archive_is_suggested_a_folder_named_after_it() {
		let destination = suggested_destination(&paths(&[r"C:\down\photos.paka"]));
		assert_eq!(destination, PathBuf::from(r"C:\down\photos"));
	}

	#[test]
	fn several_archives_are_suggested_their_folder() {
		let destination = suggested_destination(&paths(&[r"C:\down\a.paka", r"C:\down\b.paka"]));
		assert_eq!(destination, PathBuf::from(r"C:\down"));
	}

	#[test]
	fn one_archive_is_extracted_straight_into_the_destination() {
		let targets = extraction_targets(Path::new(r"E:\x"), &paths(&[r"C:\a.paka"]));
		assert_eq!(
			targets,
			[(PathBuf::from(r"C:\a.paka"), PathBuf::from(r"E:\x"))]
		);
	}

	#[test]
	fn several_archives_are_extracted_each_into_a_folder_named_after_it() {
		let targets = extraction_targets(Path::new(r"E:\x"), &paths(&[r"C:\a.paka", r"C:\b.paka"]));
		let expected = [
			(PathBuf::from(r"C:\a.paka"), PathBuf::from(r"E:\x\a")),
			(PathBuf::from(r"C:\b.paka"), PathBuf::from(r"E:\x\b")),
		];
		assert_eq!(targets, expected);
	}

	#[test]
	fn archives_of_the_same_name_are_extracted_into_folders_of_their_own() {
		let archives = paths(&[r"C:\a\x.paka", r"C:\b\X.paka", r"C:\c\x.paka"]);
		let targets = extraction_targets(Path::new(r"E:\d"), &archives);
		let folders: Vec<PathBuf> = targets.into_iter().map(|(_, folder)| folder).collect();
		assert_eq!(folders, paths(&[r"E:\d\x", r"E:\d\X (2)", r"E:\d\x (3)"]));
	}

	#[test]
	fn one_archive_is_named_a_destination_after_it() {
		let destination = named_destination(Path::new(r"E:\x"), &paths(&[r"C:\down\a.paka"]));
		assert_eq!(destination, PathBuf::from(r"E:\x\a"));
	}

	#[test]
	fn several_archives_are_named_the_folder_itself() {
		let archives = paths(&[r"C:\a.paka", r"C:\b.paka"]);
		let destination = named_destination(Path::new(r"E:\x"), &archives);
		assert_eq!(destination, PathBuf::from(r"E:\x"));
	}

	#[test]
	fn shared_targets_put_every_archive_straight_into_the_destination() {
		let targets = shared_targets(Path::new(r"E:\x"), &paths(&[r"C:\a.paka", r"C:\b.paka"]));
		let expected = [
			(PathBuf::from(r"C:\a.paka"), PathBuf::from(r"E:\x")),
			(PathBuf::from(r"C:\b.paka"), PathBuf::from(r"E:\x")),
		];
		assert_eq!(targets, expected);
	}
}

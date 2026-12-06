//! The names the windows suggest for new archives and for extraction folders.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::strings::Text;

const EXTENSION: &str = ".paka";

/// The archive suggested for packing the sources into `folder`, with a general
/// name when the sources give none.
pub fn archive_suggestion(folder: &Path, sources: &[PathBuf]) -> PathBuf {
	suggested_archive(folder, sources, Path::is_dir).unwrap_or_else(|| {
		let name = OsString::from(Text::DefaultArchiveName.load());
		folder.join(archive_file_name(&name))
	})
}

/// The archive suggested for packing the sources into `folder`: named after the
/// only source (a file without its extension), or after the folder the sources
/// are in. `None` when that is the root of a drive, which has no name.
fn suggested_archive(
	folder: &Path,
	sources: &[PathBuf],
	is_directory: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
	let name = match sources {
		[source] if is_directory(source) => source.file_name(),
		[source] => source.file_stem(),
		_ => sources.first()?.parent()?.file_name(),
	}?;
	Some(folder.join(archive_file_name(name)))
}

/// `name` with the extension of archives.
fn archive_file_name(name: &OsStr) -> OsString {
	let mut file_name = name.to_owned();
	file_name.push(EXTENSION);
	file_name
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
/// archive straight into it, several each into a folder named after it.
pub fn extraction_targets(destination: &Path, archives: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
	let target = |archive: &PathBuf| match (archives.len(), archive.file_stem()) {
		(1, _) | (_, None) => destination.to_owned(),
		(_, Some(stem)) => destination.join(stem),
	};
	archives
		.iter()
		.map(|archive| (archive.clone(), target(archive)))
		.collect()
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
	fn a_single_file_names_the_archive_without_its_extension() {
		let archive =
			suggested_archive(Path::new(r"D:\out"), &paths(&[r"C:\a\report.docx"]), |_| {
				false
			});
		assert_eq!(archive, Some(PathBuf::from(r"D:\out\report.paka")));
	}

	#[test]
	fn a_single_folder_names_the_archive_with_the_whole_name() {
		let archive = suggested_archive(Path::new(r"D:\out"), &paths(&[r"C:\a\v1.2"]), |_| true);
		assert_eq!(archive, Some(PathBuf::from(r"D:\out\v1.2.paka")));
	}

	#[test]
	fn several_sources_name_the_archive_after_their_folder() {
		let sources = paths(&[r"C:\photos\a.jpg", r"C:\photos\b.jpg"]);
		let archive = suggested_archive(Path::new(r"C:\photos"), &sources, |_| false);
		assert_eq!(archive, Some(PathBuf::from(r"C:\photos\photos.paka")));
	}

	#[test]
	fn several_sources_at_the_root_of_a_drive_have_no_suggested_name() {
		let sources = paths(&[r"C:\a.txt", r"C:\b.txt"]);
		assert_eq!(
			suggested_archive(Path::new(r"C:\"), &sources, |_| false),
			None
		);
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

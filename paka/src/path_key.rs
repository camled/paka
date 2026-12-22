//! Archive paths as Windows compares them, and paths that would clash when they
//! are extracted.

use crate::archive_path::{ArchivePath, SEPARATOR};

/// Ends a component of a [`PathKey`]: it sorts before every character of a name,
/// so a path sorts right before the paths below it.
const COMPONENT_END: char = '\0';

/// An archive path as NTFS compares it: every character in upper case, as NTFS
/// upper-cases each UTF-16 unit on its own and to one unit.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct PathKey(String);

impl PathKey {
	pub(crate) fn of<'a>(path: impl Into<ArchivePath<'a>>) -> Self {
		let path = path.into();
		if !path.is_ascii() {
			return PathKey(key_characters(path).collect());
		}
		// Most paths are ASCII, and folding them whole takes a fraction of the time.
		let mut key = path
			.to_string()
			.replace(SEPARATOR, COMPONENT_END.encode_utf8(&mut [0]));
		key.make_ascii_uppercase();
		PathKey(key)
	}

	/// Whether the path lies here or below.
	fn holds(&self, path: ArchivePath) -> bool {
		let mut rest = key_characters(path);
		let is_prefix = self
			.0
			.chars()
			.all(|character| rest.next() == Some(character));
		is_prefix && matches!(rest.next(), None | Some(COMPONENT_END))
	}

	/// Whether the other path lies below this one.
	fn contains(&self, other: &PathKey) -> bool {
		other
			.0
			.strip_prefix(self.0.as_str())
			.is_some_and(|rest| rest.starts_with(COMPONENT_END))
	}
}

/// The characters of the key of the path.
fn key_characters<'a>(path: ArchivePath<'a>) -> impl Iterator<Item = char> + 'a {
	path.chars().map(|character| match character {
		'\\' => COMPONENT_END,
		character => upper_case(character),
	})
}

/// The character in upper case, unless that takes more than one UTF-16 unit or
/// is more than one character, which NTFS leaves as it is.
fn upper_case(character: char) -> char {
	let mut upper = character.to_uppercase();
	match (upper.next(), upper.next()) {
		(Some(single), None) if character.len_utf16() == 1 && single.len_utf16() == 1 => single,
		_ => character,
	}
}

/// An entry to be extracted: its path, its key and whether it is a file.
pub(crate) struct Entry<'a> {
	pub key: PathKey,
	pub path: ArchivePath<'a>,
	pub is_file: bool,
}

impl<'a> Entry<'a> {
	pub(crate) fn file(path: impl Into<ArchivePath<'a>>) -> Self {
		let path = path.into();
		Entry {
			key: PathKey::of(path),
			path,
			is_file: true,
		}
	}

	pub(crate) fn directory(path: impl Into<ArchivePath<'a>>) -> Self {
		let path = path.into();
		Entry {
			key: PathKey::of(path),
			path,
			is_file: false,
		}
	}
}

/// A path that two of the entries would take on extraction: a file that is
/// another file, a folder or the folder of another entry. Two folders that are
/// the same are no clash.
pub(crate) fn first_clash<'a>(entries: impl Iterator<Item = Entry<'a>>) -> Option<ArchivePath<'a>> {
	let mut entries: Vec<Entry> = entries.collect();
	entries.sort_unstable_by(|first, second| first.key.cmp(&second.key));
	let clashes = |pair: &&[Entry]| {
		let [first, second] = pair else {
			unreachable!("windows of two")
		};
		match first.key == second.key {
			true => first.is_file || second.is_file,
			false => first.is_file && first.key.contains(&second.key),
		}
	};
	entries.windows(2).find(clashes).map(|pair| pair[0].path)
}

/// Paths that are taken as files take theirs: nothing else can lie at them or
/// below them.
pub(crate) struct TakenPaths(Vec<PathKey>);

impl TakenPaths {
	/// The paths, unless one of them lies at another or below it.
	pub(crate) fn apart<'a>(paths: impl Iterator<Item = &'a str>) -> Option<Self> {
		let mut keys: Vec<PathKey> = paths.map(PathKey::of).collect();
		keys.sort_unstable();
		let are_apart = keys
			.windows(2)
			.all(|pair| pair[0] != pair[1] && !pair[0].contains(&pair[1]));
		are_apart.then_some(TakenPaths(keys))
	}

	/// Whether the path lies at one of the taken paths or below it. Only the last
	/// key that sorts no later than the path can hold it, as none holds another;
	/// the path is compared as it is read, since building its key would cost more
	/// than the search.
	pub(crate) fn holds<'a>(&self, path: impl Into<ArchivePath<'a>>) -> bool {
		let path = path.into();
		let later = self
			.0
			.partition_point(|key| key.0.chars().cmp(key_characters(path)).is_le());
		later
			.checked_sub(1)
			.is_some_and(|nearest| self.0[nearest].holds(path))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn clash(files: &[&'static str], directories: &[&'static str]) -> Option<String> {
		let files = files.iter().map(|&path| Entry::file(path));
		let directories = directories.iter().map(|&path| Entry::directory(path));
		first_clash(files.chain(directories)).map(|path| path.to_string())
	}

	#[test]
	fn names_differing_in_case_are_the_same() {
		assert_eq!(PathKey::of(r"Dir\File.TXT"), PathKey::of(r"dir\file.txt"));
	}

	#[test]
	fn an_ascii_path_has_the_key_of_its_characters() {
		let path = r"Dir\sub dir\File_1.txt";
		let by_character: String = key_characters(path.into()).collect();

		assert_eq!(PathKey::of(path).0, by_character);
	}

	#[test]
	fn a_final_sigma_is_the_same_as_another_sigma() {
		assert_eq!(PathKey::of("ΑΣ"), PathKey::of("ας"));
		assert_eq!(PathKey::of("ΑΣ"), PathKey::of("ασ"));
	}

	#[test]
	fn the_kelvin_sign_is_not_the_letter_k() {
		assert_ne!(PathKey::of("\u{212A}"), PathKey::of("k"));
	}

	#[test]
	fn a_letter_whose_upper_case_is_two_letters_stays_as_it_is() {
		assert_ne!(PathKey::of("ß"), PathKey::of("SS"));
	}

	#[test]
	fn two_files_with_the_same_path_clash() {
		assert!(clash(&["a.txt", "A.TXT"], &[]).is_some());
	}

	#[test]
	fn a_file_where_a_folder_is_clashes() {
		assert!(clash(&["x", r"X\y.txt"], &[]).is_some());
	}

	#[test]
	fn a_file_where_an_empty_folder_is_clashes() {
		assert!(clash(&["x"], &["X"]).is_some());
	}

	#[test]
	fn two_empty_folders_with_the_same_path_do_not_clash() {
		assert_eq!(clash(&[], &["same", "SAME"]), None);
	}

	#[test]
	fn a_file_beside_a_longer_name_does_not_clash() {
		assert_eq!(clash(&["x", r"x.txt", r"x y\z"], &[]), None);
	}

	fn taken(paths: &[&'static str]) -> Option<TakenPaths> {
		TakenPaths::apart(paths.iter().copied())
	}

	#[test]
	fn a_taken_path_holds_itself_and_the_paths_below_it_in_any_case() {
		let taken = taken(&["a", r"b\link", "c"]).unwrap();
		assert!(taken.holds(r"B\LINK"));
		assert!(taken.holds(r"b\Link\below\file.txt"));
	}

	#[test]
	fn a_taken_path_does_not_hold_the_paths_beside_it() {
		let taken = taken(&["a", r"b\link", "c"]).unwrap();
		assert!(!taken.holds(r"b\link2"));
		assert!(!taken.holds(r"b\lin"));
		assert!(!taken.holds("b"));
		assert!(!taken.holds(r"0\link"));
	}

	#[test]
	fn paths_of_which_one_lies_at_another_or_below_it_cannot_all_be_taken() {
		assert!(taken(&["link", "LINK"]).is_none());
		assert!(taken(&["link", "other", r"Link\below"]).is_none());
	}
}

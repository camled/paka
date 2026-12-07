//! Archive paths as Windows compares them, and paths that would clash when they
//! are extracted.

/// Ends a component of a [`PathKey`]: it sorts before every character of a name,
/// so a path sorts right before the paths below it.
const COMPONENT_END: char = '\0';

/// An archive path as NTFS compares it: every character in upper case, as NTFS
/// upper-cases each UTF-16 unit on its own and to one unit.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct PathKey(String);

impl PathKey {
	pub(crate) fn of(path: &str) -> Self {
		PathKey(
			path.chars()
				.map(|character| match character {
					'\\' => COMPONENT_END,
					character => upper_case(character),
				})
				.collect(),
		)
	}

	/// Whether the other path lies below this one.
	fn contains(&self, other: &PathKey) -> bool {
		other
			.0
			.strip_prefix(self.0.as_str())
			.is_some_and(|rest| rest.starts_with(COMPONENT_END))
	}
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
	pub path: &'a str,
	pub is_file: bool,
}

impl<'a> Entry<'a> {
	pub(crate) fn file(path: &'a str) -> Self {
		Entry {
			key: PathKey::of(path),
			path,
			is_file: true,
		}
	}

	pub(crate) fn directory(path: &'a str) -> Self {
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
pub(crate) fn first_clash<'a>(entries: impl Iterator<Item = Entry<'a>>) -> Option<&'a str> {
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

#[cfg(test)]
mod tests {
	use super::*;

	fn clash(files: &[&'static str], directories: &[&'static str]) -> Option<&'static str> {
		let files = files.iter().map(|path| Entry::file(path));
		first_clash(files.chain(directories.iter().map(|path| Entry::directory(path))))
	}

	#[test]
	fn names_differing_in_case_are_the_same() {
		assert_eq!(PathKey::of(r"Dir\File.TXT"), PathKey::of(r"dir\file.txt"));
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
}

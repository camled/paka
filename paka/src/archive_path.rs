//! A path in an archive as the directory and the name it is made of.

use std::cmp::Ordering;
use std::fmt::{self, Display, Formatter};

/// Separates the components of an archive path.
pub(crate) const SEPARATOR: char = '\\';

/// A path in an archive, as the archive keeps it: the directory it lies in and
/// its name, since whole paths would repeat the path of a directory for every
/// file in it. It is shown and compared as the whole path, with `\` separators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArchivePath<'a> {
	directory: &'a str,
	name: &'a str,
}

impl<'a> ArchivePath<'a> {
	/// The path of a name, which has no separator, in a directory.
	pub(crate) fn below(directory: &'a str, name: &'a str) -> Self {
		ArchivePath { directory, name }
	}

	/// The path of the directory it lies in; empty for a path at the top.
	pub fn directory(self) -> &'a str {
		self.directory
	}

	/// The last component.
	pub fn name(self) -> &'a str {
		self.name
	}

	/// Whether the whole path begins with the text.
	pub fn starts_with(self, start: &str) -> bool {
		if start.len() < self.name_start() {
			return self.directory.starts_with(start);
		}
		let of_name = match self.directory {
			"" => Some(start),
			directory => start
				.strip_prefix(directory)
				.and_then(|rest| rest.strip_prefix(SEPARATOR)),
		};
		of_name.is_some_and(|rest| self.name.starts_with(rest))
	}

	/// How the whole path compares to another given as text.
	pub fn compared_to(self, other: &str) -> Ordering {
		self.bytes().cmp(other.bytes())
	}

	/// The path from where a component of it starts in the whole path, in bytes:
	/// the path below one of the directories it lies in.
	pub fn part_from(self, start: usize) -> ArchivePath<'a> {
		ArchivePath {
			directory: self.directory.get(start..).unwrap_or_default(),
			name: self.name,
		}
	}

	/// The length of the whole path in bytes up to its name.
	fn name_start(self) -> usize {
		match self.directory.len() {
			0 => 0,
			len => len + SEPARATOR.len_utf8(),
		}
	}

	pub(crate) fn is_ascii(self) -> bool {
		self.directory.is_ascii() && self.name.is_ascii()
	}

	pub(crate) fn chars(self) -> impl Iterator<Item = char> + 'a {
		let separator = (!self.directory.is_empty()).then_some(SEPARATOR);
		let directory = self.directory.chars().chain(separator);
		directory.chain(self.name.chars())
	}

	fn bytes(self) -> impl Iterator<Item = u8> + 'a {
		let separator = (!self.directory.is_empty()).then_some(SEPARATOR as u8);
		let directory = self.directory.bytes().chain(separator);
		directory.chain(self.name.bytes())
	}
}

impl<'a> From<&'a str> for ArchivePath<'a> {
	fn from(path: &'a str) -> Self {
		let (directory, name) = path.rsplit_once(SEPARATOR).unwrap_or(("", path));
		ArchivePath { directory, name }
	}
}

impl Display for ArchivePath<'_> {
	fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
		if !self.directory.is_empty() {
			write!(formatter, "{}{SEPARATOR}", self.directory)?;
		}
		formatter.write_str(self.name)
	}
}

impl PartialEq<&str> for ArchivePath<'_> {
	fn eq(&self, other: &&str) -> bool {
		*self == ArchivePath::from(*other)
	}
}

/// Paths are ordered as their whole texts are.
impl Ord for ArchivePath<'_> {
	fn cmp(&self, other: &Self) -> Ordering {
		match self.directory == other.directory {
			true => self.name.cmp(other.name),
			false => self.bytes().cmp(other.bytes()),
		}
	}
}

impl PartialOrd for ArchivePath<'_> {
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
		Some(self.cmp(other))
	}
}

#[cfg(test)]
mod tests {
	use super::ArchivePath;

	#[test]
	fn a_path_is_shown_whole() {
		assert_eq!(
			ArchivePath::below(r"a\b", "c.txt").to_string(),
			r"a\b\c.txt"
		);
		assert_eq!(ArchivePath::below("", "c.txt").to_string(), "c.txt");
	}

	#[test]
	fn a_path_given_as_text_parts_at_its_last_separator() {
		let path = ArchivePath::from(r"a\b\c.txt");
		assert_eq!((path.directory(), path.name()), (r"a\b", "c.txt"));
		let top = ArchivePath::from("c.txt");
		assert_eq!((top.directory(), top.name()), ("", "c.txt"));
	}

	#[test]
	fn paths_are_ordered_as_their_whole_texts() {
		let paths = [r"a.b\y", r"a\x", r"a\x.txt", r"ab", r"b"];
		for pair in paths.windows(2) {
			assert!(ArchivePath::from(pair[0]) < ArchivePath::from(pair[1]));
			assert!(ArchivePath::from(pair[0]).compared_to(pair[1]).is_lt());
			assert!(ArchivePath::from(pair[1]).compared_to(pair[0]).is_gt());
		}
		assert!(ArchivePath::from(r"a\x").compared_to(r"a\x").is_eq());
	}

	#[test]
	fn a_path_starts_with_any_leading_part_of_its_whole_text() {
		let path = ArchivePath::from(r"src\main\lib.rs");
		for start in [
			"",
			"sr",
			r"src\",
			r"src\main",
			r"src\main\",
			r"src\main\lib.rs",
		] {
			assert!(path.starts_with(start), "{start}");
		}
		for start in ["main", r"src\lib", r"src\main\lib.rs.", r"src\main/"] {
			assert!(!path.starts_with(start), "{start}");
		}
		assert!(ArchivePath::from("lib.rs").starts_with("lib"));
	}

	#[test]
	fn a_part_of_a_path_is_the_path_below_one_of_its_directories() {
		let path = ArchivePath::from(r"src\main\lib.rs");
		assert_eq!(path.part_from(0), r"src\main\lib.rs");
		assert_eq!(path.part_from(4), r"main\lib.rs");
		assert_eq!(path.part_from(9), "lib.rs");
	}

	#[test]
	fn a_path_equals_its_whole_text() {
		assert_eq!(ArchivePath::below("a", "b"), r"a\b");
		assert_ne!(ArchivePath::below("a", "b"), r"a\c");
	}
}

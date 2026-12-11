use std::iter;

use memchr::memmem::Finder;

use crate::archive_path::SEPARATOR;
use crate::format::{Index, PathPool};

/// The names of the files of an archive and the paths of its directories in
/// lower case, for case-insensitive search in the whole paths, which are not
/// made for it: a file is found by its name, by its directory, or by both where
/// what is sought runs from the one into the other.
pub(crate) struct FoldedPaths {
	/// For every file its name, or all of its path if it lies in no listed
	/// directory.
	names: FoldedPool,
	directories: FoldedPool,
}

impl FoldedPaths {
	pub fn new(index: &Index) -> Self {
		FoldedPaths {
			names: FoldedPool::of(index.files.names()),
			directories: FoldedPool::of(&index.directories.paths),
		}
	}

	/// Numbers of the files whose paths contain the fragment, ascending. `parents`
	/// names for every file the listed directory it lies in, counted from one.
	pub fn find<'a>(
		&'a self,
		parents: &'a [u32],
		fragment: &str,
	) -> impl Iterator<Item = u32> + 'a {
		let needle = Needle::new(fragment);
		let mut holds = vec![false; self.directories.ends.len() + 1];
		for directory in self.directories.containing(&needle.text) {
			holds[directory + 1] = true;
		}
		let ends_before_name = self.directories_ending_before(&needle);
		let mut named = self.names.containing(&needle.text).peekable();
		(0..).zip(parents).filter_map(move |(file, &parent)| {
			let is_named = named.next_if_eq(&file).is_some();
			let parent = parent as usize;
			let runs_into_name =
				|| ends_before_name[parent] && self.names.get(file).starts_with(needle.name_part());
			(is_named || holds[parent] || runs_into_name()).then_some(file as u32)
		})
	}

	/// Numbers of the files whose paths end with `ending`, ascending.
	pub fn find_ending<'a>(
		&'a self,
		parents: &'a [u32],
		ending: &str,
	) -> impl Iterator<Item = u32> + 'a {
		let needle = Needle::new(ending);
		let ends_before_name = self.directories_ending_before(&needle);
		(0..).zip(parents).filter_map(move |(file, &parent)| {
			let name = self.names.get(file);
			let is_whole_name = || ends_before_name[parent as usize] && name == needle.name_part();
			(name.ends_with(&needle.text) || is_whole_name()).then_some(file as u32)
		})
	}

	/// For every listed directory, numbered from one, whether its path ends with
	/// what the needle has before its last separator: a file there may have the
	/// rest of the needle for the start of its name. None does for a needle
	/// without a separator.
	fn directories_ending_before(&self, needle: &Needle) -> Vec<bool> {
		let ending = needle.directory_ending();
		self.directories
			.flags(|directory| ending.is_some_and(|ending| directory.ends_with(ending)))
	}
}

/// What is sought, in lower case. A name has no separator, so a needle with one
/// can run from a directory into a name only at its last separator.
struct Needle {
	text: String,
	/// Where the text goes on after its last separator, if it has one.
	name_start: Option<usize>,
}

impl Needle {
	fn new(sought: &str) -> Self {
		let text = folded(sought);
		let name_start = text.rfind(SEPARATOR).map(|at| at + SEPARATOR.len_utf8());
		Needle { text, name_start }
	}

	/// What the text has before its last separator.
	fn directory_ending(&self) -> Option<&str> {
		let start = self.name_start?;
		Some(&self.text[..start - SEPARATOR.len_utf8()])
	}

	/// What the text has after its last separator; all of it without one.
	fn name_part(&self) -> &str {
		&self.text[self.name_start.unwrap_or(0)..]
	}
}

/// Texts in lower case, back to back.
struct FoldedPool {
	text: String,
	ends: Vec<usize>,
}

impl FoldedPool {
	fn of(pool: &PathPool) -> Self {
		let mut folded = FoldedPool {
			text: String::new(),
			ends: Vec::with_capacity(pool.len()),
		};
		for text in pool.iter() {
			fold_into(&mut folded.text, text);
			folded.ends.push(folded.text.len());
		}
		folded
	}

	fn get(&self, at: usize) -> &str {
		let start = match at {
			0 => 0,
			_ => self.ends[at - 1],
		};
		&self.text[start..self.ends[at]]
	}

	/// Whether `is_flagged` holds for each text, after an entry that stands for
	/// no text and is not flagged: the texts are then numbered from one.
	fn flags(&self, is_flagged: impl Fn(&str) -> bool) -> Vec<bool> {
		let texts = (0..self.ends.len()).map(|at| is_flagged(self.get(at)));
		iter::once(false).chain(texts).collect()
	}

	/// Numbers of the texts containing the needle, ascending: one pass over all
	/// the text.
	fn containing(&self, needle: &str) -> impl Iterator<Item = usize> + use<'_> {
		let finder = Finder::new(needle).into_owned();
		let mut from = 0;
		iter::from_fn(move || {
			while from < self.text.len() {
				let start = from + finder.find(&self.text.as_bytes()[from..])?;
				let found = self.ends.partition_point(|&end| end <= start);
				from = self.ends[found];
				// A match running past the end of its text spans two texts.
				if start + finder.needle().len() <= from {
					return Some(found);
				}
			}
			None
		})
	}
}

fn folded(text: &str) -> String {
	let mut folded = String::new();
	fold_into(&mut folded, text);
	folded
}

/// Appends `text` in lower case. Folding per character keeps the result independent
/// of context, so a folded fragment always matches inside a folded path.
fn fold_into(folded: &mut String, text: &str) {
	if text.is_ascii() {
		let start = folded.len();
		folded.push_str(text);
		folded[start..].make_ascii_lowercase();
	} else {
		folded.extend(text.chars().flat_map(char::to_lowercase));
	}
}

use std::iter;

use memchr::memmem::Finder;

use crate::format::PathPool;

/// All paths of an archive in lower case, back to back, for case-insensitive
/// substring search in one pass.
pub(crate) struct FoldedPaths {
	text: String,
	ends: Vec<usize>,
}

impl FoldedPaths {
	pub fn new(paths: &PathPool) -> Self {
		let mut folded = FoldedPaths {
			text: String::new(),
			ends: Vec::with_capacity(paths.len()),
		};
		for path in paths.iter() {
			fold_into(&mut folded.text, path);
			folded.ends.push(folded.text.len());
		}
		folded
	}

	/// Numbers of the paths containing the fragment, ascending.
	pub fn find(&self, fragment: &str) -> impl Iterator<Item = u32> {
		let mut needle = String::new();
		fold_into(&mut needle, fragment);
		let finder = Finder::new(&needle).into_owned();
		let mut from = 0;
		iter::from_fn(move || {
			while from < self.text.len() {
				let start = from + finder.find(&self.text.as_bytes()[from..])?;
				let path = self.ends.partition_point(|&end| end <= start);
				from = self.ends[path];
				// A match running past the end of its path spans two paths.
				if start + finder.needle().len() <= from {
					return Some(path as u32);
				}
			}
			None
		})
	}

	/// Numbers of the paths that end with `ending`, ascending.
	pub fn find_ending(&self, ending: &str) -> impl Iterator<Item = u32> {
		let mut needle = String::new();
		fold_into(&mut needle, ending);
		let mut start = 0;
		(0u32..).zip(&self.ends).filter_map(move |(path, &end)| {
			let folded = &self.text[start..end];
			start = end;
			folded.ends_with(&needle).then_some(path)
		})
	}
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

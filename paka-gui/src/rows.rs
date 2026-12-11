//! What the rows of the list of the main window show: the folders and files of
//! the folder shown, or the files a search found.

use std::iter;
use std::ops::Range;

pub const SEPARATOR: char = '\\';

/// What a row of the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
	/// The way to the folder that holds the one shown.
	Parent,
	/// A folder of the one shown, with every file below it: files are numbered
	/// in path order, so they follow one another.
	Folder {
		first: u32,
		end: u32,
	},
	File(u32),
	/// A folder of the one shown that no file lies below, by its number among
	/// such folders.
	EmptyFolder(u32),
	/// A link in the folder shown, by its number among the links there.
	Link(u32),
}

impl Row {
	/// The archive's numbers of the files the row stands for.
	pub fn files(self) -> Range<u32> {
		match self {
			Row::Parent | Row::EmptyFolder(_) | Row::Link(_) => 0..0,
			Row::Folder { first, end } => first..end,
			Row::File(file) => file..file + 1,
		}
	}

	/// Where the row goes among the others, whatever they are ordered by: the way
	/// out first, then the folders, then the files.
	pub fn rank(self) -> u8 {
		match self {
			Row::Parent => 0,
			Row::Folder { .. } | Row::EmptyFolder(_) => 1,
			Row::File(_) | Row::Link(_) => 2,
		}
	}
}

/// The folders and files directly in a folder, in path order. `files` are all
/// the files below the folder, and `folder_of` gives the folder directly in it
/// that one of them lies in or below, or nothing for a file directly in it.
pub fn children<'a>(files: Range<u32>, folder_of: impl Fn(u32) -> Option<&'a str>) -> Vec<Row> {
	let mut rows = Vec::new();
	let mut file = files.start;
	while file < files.end {
		let row = match folder_of(file) {
			Some(folder) => Row::Folder {
				first: file,
				end: end_of_run(file..files.end, |other| folder_of(other) == Some(folder)),
			},
			None => Row::File(file),
		};
		file = row.files().end;
		rows.push(row);
	}
	rows
}

/// The end of the run of files that `is_in_run` holds for, which starts with the
/// first of `files` and is followed only by files it does not hold for.
fn end_of_run(files: Range<u32>, is_in_run: impl Fn(u32) -> bool) -> u32 {
	let (mut inside, mut outside) = (files.start, files.end);
	while outside - inside > 1 {
		let middle = inside + (outside - inside) / 2;
		match is_in_run(middle) {
			true => inside = middle,
			false => outside = middle,
		}
	}
	outside
}

/// The sums of the values before each of them, and of them all: what any run of
/// them comes to is then the difference of two sums.
pub struct RunningSums(Vec<u64>);

impl RunningSums {
	pub fn of(values: impl Iterator<Item = u64>) -> Self {
		let sums = values.scan(0, |sum, value| {
			*sum += value;
			Some(*sum)
		});
		RunningSums(iter::once(0).chain(sums).collect())
	}

	/// The sum of the values at the positions.
	pub fn over(&self, positions: Range<u32>) -> u64 {
		self.0[positions.end as usize] - self.0[positions.start as usize]
	}
}

#[cfg(test)]
mod tests {
	use super::{Row, RunningSums, SEPARATOR, children};

	fn children_of(paths: &[&'static str]) -> Vec<Row> {
		let first_folder =
			|path: &'static str| path.split_once(SEPARATOR).map(|(folder, _)| folder);
		children(0..paths.len() as u32, |file| {
			first_folder(paths[file as usize])
		})
	}

	#[test]
	fn files_directly_in_the_folder_get_a_row_each() {
		assert_eq!(
			children_of(&["a.txt", "b.txt"]),
			[Row::File(0), Row::File(1)]
		);
	}

	#[test]
	fn files_below_a_folder_share_its_row() {
		let rows = children_of(&["a.txt", "src\\lib.rs", "src\\tests\\one.rs", "z.txt"]);
		let folder = Row::Folder { first: 1, end: 3 };
		assert_eq!(rows, [Row::File(0), folder, Row::File(3)]);
	}

	#[test]
	fn a_folder_whose_name_starts_like_another_gets_its_own_row() {
		let rows = children_of(&["src-old\\a.rs", "src\\a.rs", "src\\b.rs"]);
		let (old, new) = (
			Row::Folder { first: 0, end: 1 },
			Row::Folder { first: 1, end: 3 },
		);
		assert_eq!(rows, [old, new]);
	}

	#[test]
	fn a_folder_stands_for_every_file_below_it() {
		assert_eq!(Row::Folder { first: 2, end: 5 }.files(), 2..5);
		assert_eq!(Row::File(7).files(), 7..8);
		assert!(Row::Parent.files().is_empty());
	}

	#[test]
	fn running_sums_give_what_a_run_of_values_comes_to() {
		let sums = RunningSums::of([5, 7, 11].into_iter());
		assert_eq!(sums.over(0..3), 23);
		assert_eq!(sums.over(1..2), 7);
		assert_eq!(sums.over(2..2), 0);
	}
}

//! Which columns of the list of files are shown, as the user left them.

use std::fmt;

use windows::core::Result;

use crate::registry;

/// The column that cannot be hidden: without it a row tells nothing.
pub const ALWAYS_SHOWN: usize = 0;

/// The name of the value that keeps the shown columns.
const VALUE: &str = "Columns";
/// Stands between the numbers of the columns as they are kept.
const SEPARATOR: &str = ",";

/// The columns of a list that are shown, by their numbers among all its columns,
/// ascending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownColumns(Vec<usize>);

impl ShownColumns {
	/// The first `count` columns.
	pub fn all(count: usize) -> Self {
		ShownColumns((0..count).collect())
	}

	/// Those of `count` columns that were kept last; all of them before the
	/// first time.
	pub fn remembered(count: usize) -> Result<Self> {
		let kept = registry::text(VALUE)?;
		Ok(kept.map_or(Self::all(count), |kept| Self::parse(&kept, count)))
	}

	/// Keeps the columns for the next time.
	pub fn remember(&self) -> Result<()> {
		registry::set_text(VALUE, &self.to_string())
	}

	/// Those of `count` columns whose numbers the text lists, as it is kept.
	fn parse(kept: &str, count: usize) -> Self {
		let kept: Vec<usize> = kept
			.split(SEPARATOR)
			.filter_map(|number| number.parse().ok())
			.collect();
		let is_shown = |column: &usize| *column == ALWAYS_SHOWN || kept.contains(column);
		ShownColumns((0..count).filter(is_shown).collect())
	}

	pub fn is_shown(&self, column: usize) -> bool {
		self.0.contains(&column)
	}

	/// Hides a shown column and shows a hidden one; the one that cannot be
	/// hidden stays.
	pub fn toggle(&mut self, column: usize) {
		match self.0.binary_search(&column) {
			Ok(_) if column == ALWAYS_SHOWN => {}
			Ok(place) => _ = self.0.remove(place),
			Err(place) => self.0.insert(place, column),
		}
	}

	/// The column shown at a place among the shown ones.
	pub fn column_at(&self, place: usize) -> Option<usize> {
		self.0.get(place).copied()
	}

	/// The place of a column among the shown ones; none for a hidden one.
	pub fn place_of(&self, column: usize) -> Option<usize> {
		self.0.binary_search(&column).ok()
	}
}

impl fmt::Display for ShownColumns {
	/// As they are kept: the numbers of the columns, such as `0,1,3`.
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		let numbers: Vec<String> = self.0.iter().map(usize::to_string).collect();
		formatter.write_str(&numbers.join(SEPARATOR))
	}
}

#[cfg(test)]
mod tests {
	use super::{ALWAYS_SHOWN, ShownColumns};

	#[test]
	fn kept_columns_read_back_as_they_were() {
		let mut shown = ShownColumns::all(5);
		shown.toggle(2);

		assert_eq!(ShownColumns::parse(&shown.to_string(), 5), shown);
	}

	#[test]
	fn a_column_toggled_twice_is_shown_at_its_place_again() {
		let mut shown = ShownColumns::all(4);

		shown.toggle(1);
		assert_eq!(shown.place_of(1), None);
		assert_eq!(shown.column_at(1), Some(2));

		shown.toggle(1);
		assert_eq!(shown, ShownColumns::all(4));
	}

	#[test]
	fn the_first_column_cannot_be_hidden() {
		let mut shown = ShownColumns::all(3);

		shown.toggle(ALWAYS_SHOWN);

		assert!(shown.is_shown(ALWAYS_SHOWN));
		assert!(ShownColumns::parse("2", 3).is_shown(ALWAYS_SHOWN));
	}

	#[test]
	fn kept_numbers_of_columns_that_are_no_more_are_left_out() {
		assert_eq!(ShownColumns::parse("0,1,7,x", 2), ShownColumns::all(2));
	}
}

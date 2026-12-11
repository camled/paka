//! How wide the columns of the list of files are, as the user left them.

use std::fmt;

use windows::core::Result;

use crate::registry;

/// The name of the value that keeps the widths.
const VALUE: &str = "ColumnWidths";
/// Stands between the widths as they are kept.
const SEPARATOR: &str = ",";

/// The widths of all the columns of a list, shown or hidden, at the design
/// resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnWidths(Vec<i32>);

impl ColumnWidths {
	pub fn new(widths: Vec<i32>) -> Self {
		ColumnWidths(widths)
	}

	/// The widths kept last; the given ones before the first time.
	pub fn remembered(defaults: Vec<i32>) -> Result<Self> {
		let kept = registry::text(VALUE)?;
		Ok(Self::parse(kept.as_deref().unwrap_or_default(), defaults))
	}

	/// Keeps the widths for the next time.
	pub fn remember(&self) -> Result<()> {
		registry::set_text(VALUE, &self.to_string())
	}

	/// The given widths, with those the text lists, as it is kept, in their
	/// places.
	fn parse(kept: &str, defaults: Vec<i32>) -> Self {
		let mut widths = Self::new(defaults);
		for (column, width) in kept.split(SEPARATOR).enumerate() {
			widths.set(column, width.parse().unwrap_or_default());
		}
		widths
	}

	pub fn of(&self, column: usize) -> i32 {
		self.0[column]
	}

	/// Sets the width of a column; one that would hide the column is left out,
	/// since a column without width cannot be found to widen it again.
	pub fn set(&mut self, column: usize, width: i32) {
		if let Some(kept) = self.0.get_mut(column).filter(|_| width > 0) {
			*kept = width;
		}
	}
}

impl fmt::Display for ColumnWidths {
	/// As they are kept, such as `300,70,80`.
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		let widths: Vec<String> = self.0.iter().map(i32::to_string).collect();
		formatter.write_str(&widths.join(SEPARATOR))
	}
}

#[cfg(test)]
mod tests {
	use super::ColumnWidths;

	#[test]
	fn kept_widths_read_back_as_they_were() {
		let mut widths = ColumnWidths(vec![300, 70, 80]);
		widths.set(1, 125);

		assert_eq!(
			ColumnWidths::parse(&widths.to_string(), vec![300, 70, 80]),
			widths
		);
	}

	#[test]
	fn a_width_that_would_hide_a_column_is_not_taken() {
		let mut widths = ColumnWidths(vec![300, 70]);

		widths.set(1, 0);

		assert_eq!(widths.of(1), 70);
	}

	#[test]
	fn kept_widths_that_are_no_numbers_or_of_no_column_are_left_out() {
		let widths = ColumnWidths::parse("x,90,0,55", vec![300, 70, 80]);

		assert_eq!(widths, ColumnWidths(vec![300, 90, 80]));
	}
}

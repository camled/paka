//! How much processor time the process claims next to other programs.

use std::str::FromStr;

use crate::{Error, win32};

/// The priority of the whole process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Priority {
	/// The priority of ordinary programs.
	Normal,
	/// Below ordinary programs: they get the processor as soon as they need it,
	/// and the process takes the rest. On an otherwise idle computer the work
	/// goes as fast as at the normal priority.
	#[default]
	Low,
}

impl Priority {
	/// Gives the priority to the current process, all of its threads included.
	pub fn apply(self) -> Result<(), Error> {
		win32::set_process_priority(self)
			.map_err(|error| Error::io("Cannot set the process priority", error))
	}
}

impl FromStr for Priority {
	type Err = Error;

	/// Reads `normal` or `low`.
	fn from_str(text: &str) -> Result<Self, Error> {
		match text {
			"normal" => Ok(Priority::Normal),
			"low" => Ok(Priority::Low),
			_ => Err(Error::Invalid(format!(
				"Unknown priority: {text}; expected normal or low"
			))),
		}
	}
}

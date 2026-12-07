use std::fmt;
use std::io;

/// An error that aborts the whole operation.
#[derive(Debug)]
pub enum Error {
	/// An I/O error together with what was being done when it happened.
	Io {
		/// What was being done.
		context: String,
		/// What went wrong.
		source: io::Error,
	},
	/// The file is not a Paka archive or its contents are damaged.
	Corrupt(String),
	/// The archive needs a version of Paka other than this one.
	Unsupported(String),
	/// Invalid input supplied by the caller.
	Invalid(String),
	/// The operation was stopped through [`Progress::cancel`](crate::Progress::cancel).
	Cancelled,
}

impl Error {
	pub(crate) fn io(context: impl Into<String>, source: io::Error) -> Self {
		Error::Io {
			context: context.into(),
			source,
		}
	}
}

impl fmt::Display for Error {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Error::Io { context, source } => write!(formatter, "{context}: {source}"),
			Error::Corrupt(detail) => write!(formatter, "Corrupt archive: {detail}"),
			Error::Unsupported(detail) => write!(formatter, "Unsupported archive: {detail}"),
			Error::Invalid(detail) => formatter.write_str(detail),
			Error::Cancelled => formatter.write_str("Cancelled"),
		}
	}
}

impl std::error::Error for Error {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Error::Io { source, .. } => Some(source),
			_ => None,
		}
	}
}

/// A file or directory skipped by an operation that was completed regardless.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
	/// Path of the skipped entry.
	pub path: String,
	/// Why it was skipped.
	pub reason: String,
}

impl fmt::Display for Failure {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(formatter, "Skipped {}: {}", self.path, self.reason)
	}
}

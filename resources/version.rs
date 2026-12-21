//! The version for the resources of the programs, shared by their build scripts.

/// The version of the package, as the numbers and the text that version.rc takes.
pub const VERSION_MACROS: [&str; 2] = [
	concat!(
		"VERSION_NUMBERS=",
		env!("CARGO_PKG_VERSION_MAJOR"),
		",",
		env!("CARGO_PKG_VERSION_MINOR"),
		",",
		env!("CARGO_PKG_VERSION_PATCH"),
		",0"
	),
	concat!("VERSION_TEXT=\"", env!("CARGO_PKG_VERSION"), "\""),
];

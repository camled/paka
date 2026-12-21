//! Embeds the application manifest and compiles the resources: the texts in the
//! languages of the window, and the version of the program. Without the dependency
//! on version 6 of the common controls the window would get the unthemed controls
//! of Windows 2000. Gives the program the time it is built, which the windows show.

#[path = "../resources/version.rs"]
mod version;

use std::time::{SystemTime, UNIX_EPOCH};

const COMMON_CONTROLS: &str = "type='win32' name='Microsoft.Windows.Common-Controls' \
	version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'";
/// The code the program is built of: the time of the build changes with it.
const SOURCES: [&str; 10] = [
	"src",
	"res",
	"Cargo.toml",
	"../resources",
	"../paka/src",
	"../paka/Cargo.toml",
	"../paka-naming/src",
	"../paka-naming/Cargo.toml",
	"../Cargo.toml",
	"../Cargo.lock",
];
/// The seconds from 1601, where FILETIME counts from, to 1970.
const FILETIME_TO_UNIX_SECONDS: u64 = 11_644_473_600;
const FILETIME_UNITS_A_SECOND: u64 = 10_000_000;

fn main() {
	println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
	println!("cargo::rustc-link-arg-bins=/MANIFESTDEPENDENCY:{COMMON_CONTROLS}");
	for source in SOURCES {
		println!("cargo::rerun-if-changed={source}");
	}
	println!("cargo::rustc-env=PAKA_BUILT={}", now_as_filetime());
	embed_resource::compile("res/paka-gui.rc", version::VERSION_MACROS)
		.manifest_optional()
		.expect("the resources of the window compile");
}

fn now_as_filetime() -> u64 {
	let since_1970 = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.expect("the clock is past 1970");
	(since_1970.as_secs() + FILETIME_TO_UNIX_SECONDS) * FILETIME_UNITS_A_SECOND
		+ u64::from(since_1970.subsec_nanos()) / 100
}

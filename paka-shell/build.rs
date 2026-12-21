//! Compiles the resources of the library, the texts of the menu, the icon and the
//! version, and sets how it is linked.

// A failing build script only stops the build; the lints guard the library.
#![allow(clippy::expect_used)]

#[path = "../resources/version.rs"]
mod version;

fn main() {
	println!("cargo::rerun-if-changed=res");
	println!("cargo::rerun-if-changed=../paka-gui/res/paka.ico");
	println!("cargo::rerun-if-changed=../resources");
	// The linker wants the COM entry points out of the import library, which the
	// exports rustc lists cannot say; that library is never linked against.
	println!("cargo::rustc-cdylib-link-arg=/IGNORE:4104");
	embed_resource::compile("res/paka-shell.rc", version::VERSION_MACROS)
		.manifest_optional()
		.expect("the resources of the library compile");
}

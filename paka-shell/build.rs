//! Compiles the resources of the library, the texts of the menu and the icon, and
//! sets how it is linked.

// A failing build script only stops the build; the lints guard the library.
#![allow(clippy::expect_used)]

fn main() {
	println!("cargo::rerun-if-changed=res");
	println!("cargo::rerun-if-changed=../paka-gui/res/paka.ico");
	// The linker wants the COM entry points out of the import library, which the
	// exports rustc lists cannot say; that library is never linked against.
	println!("cargo::rustc-cdylib-link-arg=/IGNORE:4104");
	embed_resource::compile("res/paka-shell.rc", embed_resource::NONE)
		.manifest_optional()
		.expect("the resources of the library compile");
}

//! Compiles the resources of the library: the texts of the menu and the icon.

// A failing build script only stops the build; the lints guard the library.
#![allow(clippy::expect_used)]

fn main() {
	println!("cargo::rerun-if-changed=res");
	println!("cargo::rerun-if-changed=../paka-gui/res/paka.ico");
	embed_resource::compile("res/paka-shell.rc", embed_resource::NONE)
		.manifest_optional()
		.expect("the resources of the library compile");
}

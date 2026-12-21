//! Compiles the resources of the command line: the version of the program.

#[path = "../resources/version.rs"]
mod version;

fn main() {
	println!("cargo::rerun-if-changed=res");
	println!("cargo::rerun-if-changed=../resources");
	embed_resource::compile("res/paka.rc", version::VERSION_MACROS)
		.manifest_optional()
		.expect("the resources of the command line compile");
}

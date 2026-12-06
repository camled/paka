//! Embeds the application manifest and compiles the resources: the texts in the
//! languages of the window. Without the dependency on version 6 of the common
//! controls the window would get the unthemed controls of Windows 2000.

const COMMON_CONTROLS: &str = "type='win32' name='Microsoft.Windows.Common-Controls' \
	version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'";

fn main() {
	println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
	println!("cargo::rustc-link-arg-bins=/MANIFESTDEPENDENCY:{COMMON_CONTROLS}");
	println!("cargo::rerun-if-changed=res");
	embed_resource::compile("res/paka-gui.rc", embed_resource::NONE)
		.manifest_optional()
		.expect("the resources of the window compile");
}

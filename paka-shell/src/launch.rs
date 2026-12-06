//! Runs paka-gui for the items of the menu.

use std::env;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::action::Action;
use crate::module;

/// The program that does the work of the menus, next to this library.
pub const GUI: &str = "paka-gui.exe";
/// The separator of the paths in a list file, which paka-gui expects: a
/// character no path can contain.
const LIST_SEPARATOR: u16 = b'\n' as u16;

/// Tells list files written by one Explorer apart.
static LIST_NUMBER: AtomicU32 = AtomicU32::new(0);

/// Starts paka-gui, which lives next to this library, to do the action on the
/// items. The items go in a list file that paka-gui reads and deletes.
pub fn run(action: &Action, items: &[PathBuf]) -> io::Result<()> {
	let gui = module::sibling(GUI)
		.ok_or_else(|| io::Error::other("the folder of the library is unknown"))?;
	let list = write_list(items)?;
	let started = Command::new(gui)
		.args(action.arguments())
		.arg(&list)
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn();
	if started.is_err() {
		// Nobody else will read the list.
		let _ignored = fs::remove_file(&list);
	}
	started.map(drop)
}

/// Writes the paths as UTF-16 in the byte order of the processor, each followed
/// by [`LIST_SEPARATOR`], into a new file in the temporary folder.
fn write_list(items: &[PathBuf]) -> io::Result<PathBuf> {
	let number = LIST_NUMBER.fetch_add(1, Ordering::Relaxed);
	let list = env::temp_dir().join(format!("paka-{}-{number}.list", process::id()));
	let bytes: Vec<u8> = items
		.iter()
		.flat_map(|item| encode(item))
		.flat_map(u16::to_ne_bytes)
		.collect();
	fs::write(&list, bytes)?;
	Ok(list)
}

fn encode(item: &Path) -> impl Iterator<Item = u16> {
	item.as_os_str().encode_wide().chain([LIST_SEPARATOR])
}

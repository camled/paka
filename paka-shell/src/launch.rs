//! Runs paka-gui for the items of the menu.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use paka_naming::{LIST_SEPARATOR, list_path};

use crate::action::Action;
use crate::module;

/// The program that does the work of the menus, next to this library.
pub const GUI: &str = "paka-gui.exe";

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
	match started {
		Ok(_) => Ok(()),
		// Nobody else will read the list.
		Err(error) => Err(with_list_removed(error, &list)),
	}
}

/// The error, after deleting the list that nobody will read; it tells also
/// that the list stays when it cannot be deleted.
fn with_list_removed(error: io::Error, list: &Path) -> io::Error {
	match fs::remove_file(list) {
		Ok(()) => error,
		Err(removal) => io::Error::other(format!(
			"{error}; then cannot delete {}: {removal}",
			list.display()
		)),
	}
}

/// Writes the paths as UTF-16 in the byte order of the processor, each followed
/// by [`LIST_SEPARATOR`], into a new list file.
fn write_list(items: &[PathBuf]) -> io::Result<PathBuf> {
	let bytes: Vec<u8> = items
		.iter()
		.flat_map(|item| encode(item))
		.flat_map(u16::to_ne_bytes)
		.collect();
	loop {
		// The numbers start again when the Explorer loads this library again, while
		// paka-gui may not have read a list of the numbers given before.
		let number = LIST_NUMBER.fetch_add(1, Ordering::Relaxed);
		let list = list_path(process::id(), number);
		match OpenOptions::new().write(true).create_new(true).open(&list) {
			Ok(mut file) => {
				let written = file.write_all(&bytes);
				drop(file);
				return match written {
					Ok(()) => Ok(list),
					Err(error) => Err(with_list_removed(error, &list)),
				};
			}
			Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
			Err(error) => return Err(error),
		}
	}
}

fn encode(item: &Path) -> impl Iterator<Item = u16> {
	item.as_os_str().encode_wide().chain([LIST_SEPARATOR])
}

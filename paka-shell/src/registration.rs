//! The registry entries that make the Explorer use this library and open
//! archives with paka-gui, for the current user only: `regsvr32` needs no
//! administrator rights for them.

use std::mem;
use std::path::Path;

use windows::Win32::Foundation::{
	E_FAIL, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE,
	WIN32_ERROR,
};
use windows::Win32::System::Registry::{
	HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW,
	RegSetKeyValueW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::{GUID, HSTRING, PCWSTR, Result};

use paka_naming::EXTENSION;

use crate::{launch, module};

/// The class of the menu of selected items.
pub const SELECTION_MENU: GUID = GUID::from_u128(0x428a727b_125b_4c9a_bacc_d7e70544cd05);
/// The class of the menu after dragging with the right mouse button.
pub const DROP_MENU: GUID = GUID::from_u128(0x4574bfc0_0cf8_43b6_80ea_84c69d1ed9ed);

const CLASSES: &str = r"Software\Classes";
const HANDLER_NAME: &str = "Paka";
const PROGRAM_ID: &str = "Paka.Archive";
const ARCHIVE_TYPE: &str = "Paka archive";
/// The file types whose menu of selected items gets the submenu.
const SELECTION_TYPES: [&str; 2] = ["*", "Directory"];
/// The folders that get the submenu when items are dragged into them.
const DROP_TYPES: [&str; 2] = ["Directory", "Drive"];

/// Writes the entries.
pub fn register() -> Result<()> {
	let library = module::path().ok_or(E_FAIL)?;
	let gui = module::sibling(launch::GUI).ok_or(E_FAIL)?;
	for (class, name) in [(SELECTION_MENU, "Paka menu"), (DROP_MENU, "Paka drop menu")] {
		let key = class_key(class);
		let server = format!(r"{key}\InprocServer32");
		set(&key, None, name)?;
		set(&server, None, &library.to_string_lossy())?;
		set(&server, Some("ThreadingModel"), "Apartment")?;
	}
	for (key, class) in handler_keys() {
		set(&key, None, &braced(class))?;
	}
	register_archive_type(&gui)?;
	notify_explorer();
	Ok(())
}

/// Removes the entries.
pub fn unregister() -> Result<()> {
	let keys = handler_keys().map(|(key, _)| key).chain([
		class_key(SELECTION_MENU),
		class_key(DROP_MENU),
		PROGRAM_ID.to_owned(),
	]);
	for key in keys {
		delete_tree(&key)?;
	}
	// The extension may hold entries of other programs, and another program may
	// have taken it since: only its default goes, and only while it names Paka.
	if is_default(&extension_key(), PROGRAM_ID)? {
		let extension = classes_key(&extension_key());
		// SAFETY: the strings are NUL-terminated and outlive the call.
		let deleted = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &extension, PCWSTR::null()) };
		absent_or_done(deleted)?;
	}
	notify_explorer();
	Ok(())
}

fn register_archive_type(gui: &Path) -> Result<()> {
	let gui = gui.to_string_lossy();
	set(&extension_key(), None, PROGRAM_ID)?;
	set(PROGRAM_ID, None, ARCHIVE_TYPE)?;
	set(
		&format!(r"{PROGRAM_ID}\DefaultIcon"),
		None,
		&format!("\"{gui}\",0"),
	)?;
	set(
		&format!(r"{PROGRAM_ID}\shell\open\command"),
		None,
		&format!("\"{gui}\" \"%1\""),
	)
}

/// The keys that name a menu class for a file type, and the class.
fn handler_keys() -> impl Iterator<Item = (String, GUID)> {
	let selection = SELECTION_TYPES.iter().map(|kind| {
		let key = format!(r"{kind}\shellex\ContextMenuHandlers\{HANDLER_NAME}");
		(key, SELECTION_MENU)
	});
	let drop = DROP_TYPES.iter().map(|kind| {
		let key = format!(r"{kind}\shellex\DragDropHandlers\{HANDLER_NAME}");
		(key, DROP_MENU)
	});
	selection.chain(drop)
}

/// The key of the extension of archives.
fn extension_key() -> String {
	format!(".{EXTENSION}")
}

fn class_key(class: GUID) -> String {
	format!(r"CLSID\{}", braced(class))
}

fn braced(class: GUID) -> String {
	format!("{{{class:?}}}")
}

/// Sets a text value of a key under the classes of the current user, creating
/// the key; `None` is the default value.
fn set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
	let key = classes_key(key);
	let name = name.map(HSTRING::from);
	let name = name
		.as_ref()
		.map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
	let value = HSTRING::from(value);
	let bytes = value.len().saturating_add(1).saturating_mul(2);
	// SAFETY: the strings are NUL-terminated and outlive the call; the data is
	// the value with its terminator, as long as the function is told.
	let set = unsafe {
		RegSetKeyValueW(
			HKEY_CURRENT_USER,
			&key,
			name,
			REG_SZ.0,
			Some(value.as_ptr().cast()),
			u32::try_from(bytes).unwrap_or(u32::MAX),
		)
	};
	set.ok()
}

/// Whether the default value of a key under the classes of the current user is
/// the text.
fn is_default(key: &str, value: &str) -> Result<bool> {
	let key = classes_key(key);
	let expected: Vec<u16> = value.encode_utf16().chain([0]).collect();
	// One unit more than the text: a longer value does not fit and is another.
	let mut buffer = vec![0u16; expected.len().saturating_add(1)];
	let mut bytes = u32::try_from(mem::size_of_val(buffer.as_slice())).unwrap_or(u32::MAX);
	// SAFETY: the strings are NUL-terminated and outlive the call; the buffer
	// is as long as the function is told.
	let read = unsafe {
		RegGetValueW(
			HKEY_CURRENT_USER,
			&key,
			PCWSTR::null(),
			RRF_RT_REG_SZ,
			None,
			Some(buffer.as_mut_ptr().cast()),
			Some(&mut bytes),
		)
	};
	match read {
		// The value read ends with its terminator.
		ERROR_SUCCESS => Ok(buffer.get(..expected.len()) == Some(expected.as_slice())),
		// No value, a longer one or one that is not text: another.
		ERROR_FILE_NOT_FOUND | ERROR_MORE_DATA | ERROR_UNSUPPORTED_TYPE => Ok(false),
		error => Err(error.into()),
	}
}

fn delete_tree(key: &str) -> Result<()> {
	let key = classes_key(key);
	// SAFETY: the string is NUL-terminated and outlives the call.
	absent_or_done(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key) })
}

/// The full path of a key under the classes of the current user.
fn classes_key(key: &str) -> HSTRING {
	HSTRING::from(format!(r"{CLASSES}\{key}"))
}

/// Success, also when there was nothing to delete.
fn absent_or_done(result: WIN32_ERROR) -> Result<()> {
	match result {
		ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
		error => error.ok(),
	}
}

fn notify_explorer() {
	// SAFETY: the event needs no items.
	unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

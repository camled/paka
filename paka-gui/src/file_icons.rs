//! The icons the Explorer shows for folders and for files of each type, for the
//! list of the main window.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{
	FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::UI::Controls::{LVM_SETIMAGELIST, LVSIL_SMALL};
use windows::Win32::UI::Shell::{
	SHFILEINFOW, SHGFI_SMALLICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
};
use windows::core::HSTRING;

use crate::controls::Control;

/// The places, in the list of small icons of the system, of the icons of a
/// folder and of the types of files asked for so far.
pub struct FileIcons {
	folder: i32,
	by_extension: RefCell<HashMap<String, i32>>,
}

impl FileIcons {
	/// Gives a list view the small icons of the system to draw its rows with.
	pub fn attach_to(list: Control) -> Self {
		let (icons, folder) = system_icon("folder", FILE_ATTRIBUTE_DIRECTORY);
		list.send(LVM_SETIMAGELIST, LVSIL_SMALL as usize, icons);
		FileIcons {
			folder,
			by_extension: RefCell::default(),
		}
	}

	pub fn folder(&self) -> i32 {
		self.folder
	}

	/// The icon of a link: that of the shortcuts of the Explorer.
	pub fn link(&self) -> i32 {
		self.of_file("link.lnk")
	}

	/// The icon of files with the name, by its extension alone: the file is in
	/// the archive, not on the disk.
	pub fn of_file(&self, name: &str) -> i32 {
		let extension = Path::new(name).extension().unwrap_or_default();
		let extension = extension.to_string_lossy().to_lowercase();
		if let Some(&icon) = self.by_extension.borrow().get(&extension) {
			return icon;
		}
		// Not borrowed meanwhile: the shell may let the list ask for another icon.
		let (_, icon) = system_icon(&format!("file.{extension}"), FILE_ATTRIBUTE_NORMAL);
		self.by_extension.borrow_mut().insert(extension, icon);
		icon
	}
}

/// The list of small icons of the system and the place in it of the icon of what
/// has the name and the attributes, whether or not it exists.
fn system_icon(name: &str, attributes: FILE_FLAGS_AND_ATTRIBUTES) -> (isize, i32) {
	let mut information = SHFILEINFOW::default();
	let asked = SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES;
	// SAFETY: the information is a live variable of the size told.
	let icons = unsafe {
		SHGetFileInfoW(
			&HSTRING::from(name),
			attributes,
			Some(&raw mut information),
			mem::size_of::<SHFILEINFOW>() as u32,
			asked,
		)
	};
	(icons as isize, information.iIcon)
}

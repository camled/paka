//! The Paka submenu the Explorer adds to the menu of selected items and to the
//! menu that dragging with the right mouse button shows.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, HWND};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
use windows::Win32::System::Registry::HKEY;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
	CMF_DEFAULTONLY, CMINVOKECOMMANDINFO, DragQueryFileW, GPFIDL_DEFAULT, HDROP, IContextMenu,
	IContextMenu_Impl, IShellExtInit, IShellExtInit_Impl, SHGetPathFromIDListEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
	CreatePopupMenu, DestroyMenu, HMENU, InsertMenuItemW, MB_ICONERROR, MENUITEMINFOW, MIIM_BITMAP,
	MIIM_ID, MIIM_STRING, MIIM_SUBMENU, MessageBoxW,
};
use windows::core::{HRESULT, HSTRING, PSTR, PWSTR, Ref, Result, implement};

use crate::action::Action;
use crate::launch;
use crate::menu_icon::MenuBitmap;
use crate::module::Text;

/// `DragQueryFileW` returns the number of dropped files for this index.
const ITEM_COUNT: u32 = u32::MAX;
/// The longest path Windows accepts.
const MAXIMUM_PATH: usize = 32_768;

/// The number of objects of this library alive; it may be unloaded at zero.
pub static LIVE_OBJECTS: AtomicUsize = AtomicUsize::new(0);

/// Where the menu shows.
#[derive(Clone, Copy)]
pub enum Gesture {
	/// The menu of the items the user selected.
	Selection,
	/// The menu after dragging items with the right mouse button.
	Drop,
}

/// What the menu offers: the actions, in the order of their items, and the items
/// the user chose the menu for.
struct Choice {
	actions: Vec<Action>,
	items: Vec<PathBuf>,
}

#[implement(IShellExtInit, IContextMenu)]
pub struct PakaMenu {
	gesture: Gesture,
	choice: Mutex<Option<Choice>>,
	/// The icon of the submenu; it must live as long as the menu shows.
	icon: Mutex<Option<MenuBitmap>>,
}

impl PakaMenu {
	pub fn new(gesture: Gesture) -> Self {
		LIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
		PakaMenu {
			gesture,
			choice: Mutex::default(),
			icon: Mutex::default(),
		}
	}
}

impl Drop for PakaMenu {
	fn drop(&mut self) {
		LIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
	}
}

impl IShellExtInit_Impl for PakaMenu_Impl {
	fn Initialize(
		&self,
		folder: *const ITEMIDLIST,
		data: Ref<IDataObject>,
		_class_key: HKEY,
	) -> Result<()> {
		let items = dropped_items(data.ok()?)?;
		let actions = match self.gesture {
			Gesture::Selection => Action::for_selection(&items, Path::is_dir),
			// SAFETY: the Explorer passes the folder the items were dropped in.
			Gesture::Drop => unsafe { folder_path(folder) }
				.map(|folder| Action::for_drop(&items, &folder, Path::is_dir))
				.unwrap_or_default(),
		};
		let choice = (!actions.is_empty()).then_some(Choice { actions, items });
		*self.choice.lock().map_err(|_| E_FAIL)? = choice;
		Ok(())
	}
}

impl IContextMenu_Impl for PakaMenu_Impl {
	fn QueryContextMenu(
		&self,
		menu: HMENU,
		position: u32,
		first_identifier: u32,
		last_identifier: u32,
		flags: u32,
	) -> HRESULT {
		let used = self.add_submenu(menu, position, first_identifier, last_identifier, flags);
		match used {
			Ok(used) => HRESULT(used as i32),
			Err(error) => error.code(),
		}
	}

	fn InvokeCommand(&self, invocation: *const CMINVOKECOMMANDINFO) -> Result<()> {
		// SAFETY: the Explorer passes a valid structure.
		let invocation = unsafe { invocation.as_ref() }.ok_or(E_INVALIDARG)?;
		// A verb given by its offset, the position of the action, has no address,
		// only the low word; a verb given by name matches no action.
		let offset = invocation.lpVerb.0 as usize;
		let choice = self.choice.lock().map_err(|_| E_FAIL)?;
		let choice = choice.as_ref().ok_or(E_FAIL)?;
		let action = choice.actions.get(offset).ok_or(E_INVALIDARG)?;
		if let Err(error) = launch::run(action, &choice.items) {
			report_failure(invocation.hwnd, &error.to_string());
		}
		Ok(())
	}

	fn GetCommandString(
		&self,
		_command: usize,
		_kind: u32,
		_reserved: *const u32,
		_name: PSTR,
		_name_length: u32,
	) -> Result<()> {
		Err(E_NOTIMPL.into())
	}
}

impl PakaMenu_Impl {
	/// Inserts the submenu with an item for each action of the choice; returns
	/// how many identifiers it took. The items take the identifiers from the
	/// first one in the order of the actions, the submenu the one after them.
	fn add_submenu(
		&self,
		menu: HMENU,
		position: u32,
		first_identifier: u32,
		last_identifier: u32,
		flags: u32,
	) -> Result<u32> {
		let choice = self.choice.lock().map_err(|_| E_FAIL)?;
		let Some(choice) = choice.as_ref().filter(|_| flags & CMF_DEFAULTONLY == 0) else {
			return Ok(0);
		};
		let count = u32::try_from(choice.actions.len()).map_err(|_| E_FAIL)?;
		let Some(submenu_identifier) = first_identifier
			.checked_add(count)
			.filter(|&identifier| identifier <= last_identifier)
		else {
			return Ok(0);
		};
		let mut submenu_text = Text::Submenu.load();
		submenu_text.push(0);
		let icon = MenuBitmap::new().ok();
		// SAFETY: the menus are live; the texts outlive the calls, which copy them;
		// the icon is kept in this object, which outlives the menu.
		unsafe {
			let submenu = CreatePopupMenu()?;
			let parent = MENUITEMINFOW {
				cbSize: size_of::<MENUITEMINFOW>() as u32,
				fMask: MIIM_STRING | MIIM_ID | MIIM_SUBMENU | MIIM_BITMAP,
				wID: submenu_identifier,
				hSubMenu: submenu,
				dwTypeData: PWSTR(submenu_text.as_mut_ptr()),
				hbmpItem: icon.as_ref().map(MenuBitmap::handle).unwrap_or_default(),
				..Default::default()
			};
			let inserted = (0..count)
				.zip(&choice.actions)
				.try_for_each(|(offset, action)| {
					// Cannot wrap: the identifier of the submenu, after these, fits.
					let identifier = first_identifier.wrapping_add(offset);
					insert_command(submenu, offset, identifier, action.label(&choice.items))
				})
				.and_then(|()| InsertMenuItemW(menu, position, true, &parent));
			if let Err(error) = inserted {
				let _destroyed = DestroyMenu(submenu);
				return Err(error);
			}
		}
		*self.icon.lock().map_err(|_| E_FAIL)? = icon;
		// The submenu takes one identifier more than its items.
		Ok(count.saturating_add(1))
	}
}

/// Inserts an item with the label and the identifier at the position in the menu.
///
/// # Safety
///
/// `menu` must be live.
unsafe fn insert_command(
	menu: HMENU,
	position: u32,
	identifier: u32,
	mut label: Vec<u16>,
) -> Result<()> {
	label.push(0);
	let command = MENUITEMINFOW {
		cbSize: size_of::<MENUITEMINFOW>() as u32,
		fMask: MIIM_STRING | MIIM_ID,
		wID: identifier,
		dwTypeData: PWSTR(label.as_mut_ptr()),
		..Default::default()
	};
	// SAFETY: guaranteed by the caller; the label outlives the call, which copies it.
	unsafe { InsertMenuItemW(menu, position, true, &command) }
}

/// The paths of the items in the data the Explorer passes.
fn dropped_items(data: &IDataObject) -> Result<Vec<PathBuf>> {
	let format = FORMATETC {
		cfFormat: CF_HDROP.0,
		ptd: core::ptr::null_mut(),
		dwAspect: DVASPECT_CONTENT.0,
		lindex: -1,
		tymed: TYMED_HGLOBAL.0 as u32,
	};
	// SAFETY: the medium holds a drop handle for this format, read before the
	// medium is released; each buffer is as long as the function is told.
	unsafe {
		let mut medium = data.GetData(&format)?;
		let drop = HDROP(medium.u.hGlobal.0);
		let count = DragQueryFileW(drop, ITEM_COUNT, None);
		let items = (0..count)
			.map(|position| {
				let len = DragQueryFileW(drop, position, None) as usize;
				let mut name = vec![0; len.saturating_add(1)];
				DragQueryFileW(drop, position, Some(&mut name));
				PathBuf::from(OsString::from_wide(name.get(..len).unwrap_or_default()))
			})
			.collect();
		ReleaseStgMedium(&mut medium);
		Ok(items)
	}
}

/// The path of a folder in the file system; `None` for a virtual one.
///
/// # Safety
///
/// `folder` must be null or point to a valid item identifier list.
unsafe fn folder_path(folder: *const ITEMIDLIST) -> Option<PathBuf> {
	if folder.is_null() {
		return None;
	}
	let mut buffer = vec![0; MAXIMUM_PATH];
	// SAFETY: guaranteed by the caller; the buffer is as long as the function is told.
	let found = unsafe { SHGetPathFromIDListEx(folder, &mut buffer, GPFIDL_DEFAULT) };
	let len = buffer.iter().position(|&unit| unit == 0)?;
	found
		.as_bool()
		.then(|| PathBuf::from(OsString::from_wide(buffer.get(..len).unwrap_or_default())))
}

/// Tells the user that paka-gui could not be started.
fn report_failure(owner: HWND, text: &str) {
	// SAFETY: the strings are NUL-terminated and outlive the call.
	unsafe {
		MessageBoxW(
			Some(owner),
			&HSTRING::from(text),
			&HSTRING::from("Paka"),
			MB_ICONERROR,
		);
	}
}

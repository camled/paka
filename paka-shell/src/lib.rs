//! The Paka submenu of the Windows Explorer: "Add to archive..." for files and
//! folders, "Extract files..." for archives, and the same after dragging with
//! the right mouse button, where archives get "Extract here". The commands run
//! paka-gui, which lives next to this library.
//!
//! `regsvr32 paka_shell.dll` registers the menus for the current user and
//! `regsvr32 /u paka_shell.dll` removes them.

mod action;
mod dropped;
mod factory;
mod launch;
mod menu;
mod menu_icon;
mod module;
mod registration;

use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, HMODULE, S_FALSE, S_OK};
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::core::{BOOL, GUID, HRESULT, Interface};

use crate::factory::MenuFactory;
use crate::menu::Gesture;

/// The number of objects and locks of this library alive; it may be unloaded at zero.
static LIVE_OBJECTS: AtomicUsize = AtomicUsize::new(0);

/// Keeps the library loaded while the object that owns it is alive.
struct LiveObject;

impl LiveObject {
	fn new() -> Self {
		lock_library();
		LiveObject
	}
}

impl Drop for LiveObject {
	fn drop(&mut self) {
		unlock_library();
	}
}

/// Keeps the library loaded until [`unlock_library`].
fn lock_library() {
	LIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
}

fn unlock_library() {
	LIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
}

/// Called by Windows when the library is loaded and unloaded.
#[unsafe(no_mangle)]
extern "system" fn DllMain(
	module: HMODULE,
	reason: u32,
	_reserved: *mut core::ffi::c_void,
) -> BOOL {
	if reason == DLL_PROCESS_ATTACH {
		module::remember(module);
	}
	true.into()
}

/// Gives COM the factory of the menus of a class.
///
/// # Safety
///
/// The pointers must be valid, as COM guarantees.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
	class: *const GUID,
	interface: *const GUID,
	object: *mut *mut core::ffi::c_void,
) -> HRESULT {
	if object.is_null() {
		return E_POINTER;
	}
	// SAFETY: checked above that the pointer can be written; the other pointers
	// come from COM.
	unsafe {
		object.write(core::ptr::null_mut());
		let Some(gesture) = class.as_ref().and_then(gesture_of) else {
			return CLASS_E_CLASSNOTAVAILABLE;
		};
		let factory: IClassFactory = MenuFactory::new(gesture).into();
		factory.query(interface, object)
	}
}

/// Tells COM whether the library may be unloaded.
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
	match LIVE_OBJECTS.load(Ordering::Relaxed) {
		0 => S_OK,
		_ => S_FALSE,
	}
}

/// Registers the menus for the current user; called by `regsvr32`.
#[unsafe(no_mangle)]
extern "system" fn DllRegisterServer() -> HRESULT {
	registration::register().into()
}

/// Removes the menus of the current user; called by `regsvr32 /u`.
#[unsafe(no_mangle)]
extern "system" fn DllUnregisterServer() -> HRESULT {
	registration::unregister().into()
}

fn gesture_of(class: &GUID) -> Option<Gesture> {
	match *class {
		registration::SELECTION_MENU => Some(Gesture::Selection),
		registration::DROP_MENU => Some(Gesture::Drop),
		_ => None,
	}
}

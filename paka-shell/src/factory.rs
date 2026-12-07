//! The class factory COM asks for menus.

use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::core::{BOOL, GUID, IUnknown, Interface, Ref, Result, implement};

use crate::menu::{Gesture, PakaMenu};
use crate::{LiveObject, lock_library, unlock_library};

/// Makes the menus of one gesture.
#[implement(IClassFactory)]
pub struct MenuFactory {
	gesture: Gesture,
	_live: LiveObject,
}

impl MenuFactory {
	pub fn new(gesture: Gesture) -> Self {
		MenuFactory {
			gesture,
			_live: LiveObject::new(),
		}
	}
}

impl IClassFactory_Impl for MenuFactory_Impl {
	fn CreateInstance(
		&self,
		outer: Ref<IUnknown>,
		interface: *const GUID,
		object: *mut *mut core::ffi::c_void,
	) -> Result<()> {
		if object.is_null() {
			return Err(E_POINTER.into());
		}
		// SAFETY: checked above that the pointer can be written.
		unsafe { object.write(core::ptr::null_mut()) };
		if !outer.is_null() {
			return Err(CLASS_E_NOAGGREGATION.into());
		}
		let menu: IUnknown = PakaMenu::new(self.gesture).into();
		// SAFETY: the pointers come from COM, which guarantees them.
		unsafe { menu.query(interface, object) }.ok()
	}

	fn LockServer(&self, lock: BOOL) -> Result<()> {
		match lock.as_bool() {
			true => lock_library(),
			false => unlock_library(),
		}
		Ok(())
	}
}

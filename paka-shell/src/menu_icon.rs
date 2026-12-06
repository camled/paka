//! The icon of the Paka submenu, as the bitmap a menu item shows.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Gdi::{
	BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
	DeleteDC, DeleteObject, HBITMAP, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
	DI_NORMAL, DestroyIcon, DrawIconEx, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR,
	LoadImageW, SM_CXSMICON, SM_CYSMICON,
};
use windows::core::{PCWSTR, Result};

use crate::module;

/// The icon in res/paka-shell.rc.
const MENU_ICON: PCWSTR = PCWSTR(1 as _);
const BITS_PER_PIXEL: u16 = 32;

/// A bitmap of the size of small icons with the icon of Paka drawn in it, with
/// its transparency. It is deleted when dropped.
pub struct MenuBitmap(isize);

impl MenuBitmap {
	pub fn new() -> Result<Self> {
		// SAFETY: plain GDI calls; every object created here is released below,
		// except the bitmap, which the returned value owns.
		unsafe {
			let (width, height) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
			let icon = LoadImageW(
				Some(module::handle().into()),
				MENU_ICON,
				IMAGE_ICON,
				width,
				height,
				LR_DEFAULTCOLOR,
			)?;
			let icon = HICON(icon.0);
			let drawn = draw(icon, width, height);
			let _destroyed = DestroyIcon(icon);
			drawn
		}
	}

	pub fn handle(&self) -> HBITMAP {
		HBITMAP(self.0 as _)
	}
}

impl Drop for MenuBitmap {
	fn drop(&mut self) {
		// SAFETY: the bitmap was created by `new` and is no longer in any menu.
		let _deleted = unsafe { DeleteObject(HGDIOBJ(self.0 as _)) };
	}
}

/// # Safety
///
/// `icon` must be a live icon.
unsafe fn draw(icon: HICON, width: i32, height: i32) -> Result<MenuBitmap> {
	let header = BITMAPINFOHEADER {
		biSize: size_of::<BITMAPINFOHEADER>() as u32,
		biWidth: width,
		// Negative: the rows go from the top down.
		biHeight: height.saturating_neg(),
		biPlanes: 1,
		biBitCount: BITS_PER_PIXEL,
		biCompression: BI_RGB.0,
		..Default::default()
	};
	let info = BITMAPINFO {
		bmiHeader: header,
		..Default::default()
	};
	// SAFETY: the structures are live variables; the device context is deleted
	// after the bitmap is taken out of it.
	unsafe {
		let mut bits = core::ptr::null_mut();
		let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None::<HANDLE>, 0)?;
		let owned = MenuBitmap(bitmap.0 as isize);
		let context = CreateCompatibleDC(None);
		let previous = SelectObject(context, bitmap.into());
		let drawn = DrawIconEx(context, 0, 0, icon, width, height, 0, None, DI_NORMAL);
		SelectObject(context, previous);
		let _deleted = DeleteDC(context);
		drawn.map(|()| owned)
	}
}

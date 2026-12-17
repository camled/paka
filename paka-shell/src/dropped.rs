//! The items the Explorer passes to the menu.

use std::ffi::OsString;
use std::mem::offset_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::slice;

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
use windows::Win32::UI::Shell::DROPFILES;
use windows::core::Result;

/// The paths of the items in the data the Explorer passes.
pub fn items(data: &IDataObject) -> Result<Vec<PathBuf>> {
	let format = FORMATETC {
		cfFormat: CF_HDROP.0,
		ptd: core::ptr::null_mut(),
		dwAspect: DVASPECT_CONTENT.0,
		lindex: -1,
		tymed: TYMED_HGLOBAL.0 as u32,
	};
	// SAFETY: the medium holds a block of memory for this format, read while it is
	// locked, before the medium is released, and no further than it is long.
	let items = unsafe {
		let mut medium = data.GetData(&format)?;
		let memory = medium.u.hGlobal;
		let block = GlobalLock(memory).cast::<u8>().cast_const();
		let items = (!block.is_null())
			.then(|| slice::from_raw_parts(block, GlobalSize(memory)))
			.and_then(paths_in);
		let _unlocked = GlobalUnlock(memory);
		ReleaseStgMedium(&mut medium);
		items
	};
	items.ok_or_else(|| E_INVALIDARG.into())
}

/// The paths in a block of the format `CF_HDROP`: a `DROPFILES`, then the paths,
/// each ended by a zero, and one more zero. Nothing for a block of another form; the
/// Explorer writes none, nor one of narrow characters.
///
/// `DragQueryFileW` looks for every path from the first one on: reading 20,000 took
/// it six seconds, in which the Explorer stood still.
fn paths_in(block: &[u8]) -> Option<Vec<PathBuf>> {
	let number_at = |offset| block.get(offset..)?.first_chunk().copied();
	let start = u32::from_ne_bytes(number_at(offset_of!(DROPFILES, pFiles))?) as usize;
	let is_wide = u32::from_ne_bytes(number_at(offset_of!(DROPFILES, fWide))?) != 0;
	let list = block.get(start..).filter(|_| is_wide)?;
	let units: Vec<u16> = list
		.as_chunks()
		.0
		.iter()
		.map(|&unit| u16::from_ne_bytes(unit))
		.collect();
	let paths = units
		.split(|&unit| unit == 0)
		.take_while(|path| !path.is_empty());
	Some(paths.map(|path| OsString::from_wide(path).into()).collect())
}

#[cfg(test)]
mod tests {
	use std::env;

	use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
	use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};
	use windows::core::HSTRING;

	use super::*;

	#[test]
	fn the_item_the_explorer_describes_is_read() {
		let program = env::current_exe().expect("the test knows its own path");
		// SAFETY: the thread of the test is set up before its first object is made.
		let data: IDataObject = unsafe {
			CoInitializeEx(None, COINIT_APARTMENTTHREADED)
				.ok()
				.expect("the thread can be set up");
			let item: IShellItem =
				SHCreateItemFromParsingName(&HSTRING::from(program.as_os_str()), None)
					.expect("the program is an item");
			item.BindToHandler(None, &BHID_DataObject)
				.expect("the item describes itself")
		};

		assert_eq!(items(&data).expect("the data lists paths"), [program]);
	}

	/// A block that lists `paths`, of wide characters or said not to be.
	fn block(paths: &[&str], is_wide: bool) -> Vec<u8> {
		let list: String = paths.iter().map(|path| format!("{path}\0")).collect();
		let numbers = [size_of::<DROPFILES>() as u32, 0, 0, 0, u32::from(is_wide)];
		let header = numbers.into_iter().flat_map(u32::to_ne_bytes);
		let units = list.encode_utf16().chain([0]).flat_map(u16::to_ne_bytes);
		header.chain(units).collect()
	}

	#[test]
	fn every_listed_path_is_read() {
		let paths = [r"C:\zażółć\a.txt", r"C:\b c"];

		let read = paths_in(&block(&paths, true));

		assert_eq!(read, Some(paths.map(PathBuf::from).to_vec()));
	}

	#[test]
	fn what_follows_the_end_of_the_list_is_no_path() {
		let mut longer = block(&[r"C:\a"], true);
		longer.extend([b'x', 0, 0, 0]);

		assert_eq!(paths_in(&longer), Some(vec![PathBuf::from(r"C:\a")]));
	}

	#[test]
	fn a_list_of_narrow_characters_is_not_read() {
		assert_eq!(paths_in(&block(&[r"C:\a"], false)), None);
	}

	#[test]
	fn a_block_cut_short_is_not_read() {
		assert_eq!(paths_in(&block(&[], true)[..10]), None);
	}
}

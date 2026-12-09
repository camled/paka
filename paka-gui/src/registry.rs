//! What Paka keeps for the user between runs: text values under its key in the
//! registry of the current user.

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
	HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

const KEY: PCWSTR = w!(r"Software\Paka");
const UNIT_BYTES: u32 = size_of::<u16>() as u32;

/// The text value `name` holds; `None` while there is none.
pub fn text(name: &str) -> Result<Option<String>> {
	let name = HSTRING::from(name);
	let mut bytes = 0;
	// SAFETY: the strings are NUL-terminated and outlive the call; with no buffer
	// the function only tells the size of the value.
	let sized = unsafe {
		RegGetValueW(
			HKEY_CURRENT_USER,
			KEY,
			&name,
			RRF_RT_REG_SZ,
			None,
			None,
			Some(&mut bytes),
		)
	};
	if sized == ERROR_FILE_NOT_FOUND {
		return Ok(None);
	}
	sized.ok()?;
	let mut buffer = vec![0u16; bytes.div_ceil(UNIT_BYTES) as usize];
	// SAFETY: as above; the buffer is as long as the function is told.
	unsafe {
		RegGetValueW(
			HKEY_CURRENT_USER,
			KEY,
			&name,
			RRF_RT_REG_SZ,
			None,
			Some(buffer.as_mut_ptr().cast()),
			Some(&mut bytes),
		)
	}
	.ok()?;
	// The value read ends with its terminator.
	let units = (bytes / UNIT_BYTES).saturating_sub(1) as usize;
	Ok(Some(String::from_utf16_lossy(&buffer[..units])))
}

/// Sets the text value `name`, creating the key.
pub fn set_text(name: &str, value: &str) -> Result<()> {
	let name = HSTRING::from(name);
	let value = HSTRING::from(value);
	let bytes = (value.len() as u32 + 1) * UNIT_BYTES;
	// SAFETY: the strings are NUL-terminated and outlive the call; the data is
	// the value with its terminator, as long as the function is told.
	unsafe {
		RegSetKeyValueW(
			HKEY_CURRENT_USER,
			KEY,
			&name,
			REG_SZ.0,
			Some(value.as_ptr().cast()),
			bytes,
		)
	}
	.ok()
}

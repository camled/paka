//! The debugger log, for what went wrong where the user need not be told.

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::core::HSTRING;

/// Writes a line about Paka to the debugger log.
pub fn write(line: &str) {
	let line = HSTRING::from(format!("Paka: {line}\n"));
	// SAFETY: the string is NUL-terminated and outlives the call.
	unsafe { OutputDebugStringW(&line) };
}

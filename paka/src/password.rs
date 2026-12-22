//! The password of an archive on the command line: from the environment, for
//! scripts, or else asked for. No option takes it, as every program can read the
//! command lines of the others.

use std::env::{self, VarError};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::windows::io::AsRawHandle;
use std::ptr;

use paka::{Error, InvalidInput, IoAction, Password};
use windows_sys::Win32::System::Console::{
	ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, GetConsoleMode, ReadConsoleW, SetConsoleMode,
};
use windows_sys::core::BOOL;

/// The environment variable that gives the password.
pub const PASSWORD_VARIABLE: &str = "PAKA_PASSWORD";
/// The longest line a password is read from, in UTF-16 units.
const LONGEST_LINE: usize = 1024;

/// The password of an encrypted archive.
pub fn existing() -> Result<Password, Error> {
	match from_environment()? {
		Some(password) => Ok(password),
		None => ask("Password: "),
	}
}

/// The password for a new archive, asked for twice.
pub fn new() -> Result<Password, Error> {
	if let Some(password) = from_environment()? {
		return Ok(password);
	}
	let password = ask("New password: ")?;
	match ask("The same password again: ")? == password {
		true => Ok(password),
		false => Err(invalid("The passwords differ")),
	}
}

fn from_environment() -> Result<Option<Password>, Error> {
	match env::var(PASSWORD_VARIABLE) {
		Ok(text) => not_empty(text).map(Some),
		Err(VarError::NotPresent) => Ok(None),
		Err(VarError::NotUnicode(_)) => Err(invalid("The password is not valid Unicode")),
	}
}

fn ask(prompt: &str) -> Result<Password, Error> {
	let line = read_hidden_line(prompt).map_err(|source| Error::Io {
		action: IoAction::AskPassword,
		source,
	})?;
	not_empty(line.ok_or(Error::Cancelled)?)
}

fn not_empty(text: String) -> Result<Password, Error> {
	Password::new(text).ok_or_else(|| invalid("The password is empty"))
}

fn invalid(message: &str) -> Error {
	Error::Invalid(InvalidInput::Argument(message.into()))
}

/// Reads a line typed on the console without showing it; none when Ctrl+C ended it.
fn read_hidden_line(prompt: &str) -> io::Result<Option<String>> {
	// The console itself, wherever the standard input comes from.
	let console = OpenOptions::new()
		.read(true)
		.write(true)
		.open("CONIN$")
		.map_err(|_| no_console())?;
	let mode = console_mode(&console)?;
	eprint!("{prompt}");
	set_console_mode(&console, ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT)?;
	let line = read_line(&console);
	set_console_mode(&console, mode)?;
	eprintln!();
	line
}

fn no_console() -> io::Error {
	let message = format!("there is no console; give the password in {PASSWORD_VARIABLE}");
	io::Error::new(ErrorKind::NotFound, message)
}

fn console_mode(console: &File) -> io::Result<u32> {
	let mut mode = 0;
	// SAFETY: the handle is open, and the mode is a live variable.
	succeeded(unsafe { GetConsoleMode(console.as_raw_handle(), &mut mode) })?;
	Ok(mode)
}

fn set_console_mode(console: &File, mode: u32) -> io::Result<()> {
	// SAFETY: the handle is open; the mode is a plain value.
	succeeded(unsafe { SetConsoleMode(console.as_raw_handle(), mode) })
}

fn read_line(console: &File) -> io::Result<Option<String>> {
	let mut units = [0_u16; LONGEST_LINE];
	let mut read = 0;
	// SAFETY: the handle is open, and the buffer is live and of the length given.
	succeeded(unsafe {
		ReadConsoleW(
			console.as_raw_handle(),
			units.as_mut_ptr().cast(),
			LONGEST_LINE as u32,
			&mut read,
			ptr::null(),
		)
	})?;
	// Even an empty line has its end.
	if read == 0 {
		return Ok(None);
	}
	let line = String::from_utf16(&units[..read as usize]).map_err(io::Error::other)?;
	match line.strip_suffix("\r\n") {
		Some(password) => Ok(Some(password.to_owned())),
		None => Err(io::Error::other("the line is too long")),
	}
}

fn succeeded(result: BOOL) -> io::Result<()> {
	match result {
		0 => Err(io::Error::last_os_error()),
		_ => Ok(()),
	}
}

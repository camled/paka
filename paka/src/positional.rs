use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;

/// The most one read asks for: the system copies longer reads from its cache
/// several times slower while many threads read at once.
const LONGEST_READ: usize = 4 << 20;

/// Fills the whole buffer with file data starting at `position`, without disturbing
/// other reads through the same handle.
pub(crate) fn read_exact_at(file: &File, position: u64, buffer: &mut [u8]) -> io::Result<()> {
	let mut filled = 0;
	while filled < buffer.len() {
		let end = buffer.len().min(filled + LONGEST_READ);
		match file.seek_read(&mut buffer[filled..end], position + filled as u64)? {
			0 => return Err(shorter_than_expected()),
			read => filled += read,
		}
	}
	Ok(())
}

/// The error of a file that ends before the data expected of it.
pub(crate) fn shorter_than_expected() -> io::Error {
	io::Error::new(
		io::ErrorKind::UnexpectedEof,
		"the file is shorter than expected",
	)
}

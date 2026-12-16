//! Dragging files of the open archive out to the Explorer: the Explorer gets them
//! as virtual files and reads each one straight from the archive, with no copy on
//! the disk in between.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use paka::{Archive, ContentReader, DirectoryStamp};
use windows::Win32::Foundation::{
	DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
	DV_E_FORMATETC, E_FAIL, E_NOTIMPL, FILETIME, OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK,
	STG_E_INVALIDFUNCTION, STG_E_INVALIDPOINTER, STG_E_READFAULT,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::System::Com::{
	DATADIR_GET, FORMATETC, IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl, IEnumFORMATETC,
	IEnumSTATDATA, ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG,
	STGC, STGMEDIUM, STGMEDIUM_0, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END,
	STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{
	GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};
use windows::Win32::System::Ole::{
	DROPEFFECT, DROPEFFECT_COPY, DoDragDrop, IDropSource, IDropSource_Impl,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
	CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, FD_ATTRIBUTES, FD_CREATETIME, FD_FILESIZE,
	FD_PROGRESSUI, FD_UNICODE, FD_WRITESTIME, FILEDESCRIPTORW, FILEGROUPDESCRIPTORW,
	IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc,
};
use windows::core::{BOOL, Error, HRESULT, Ref, Result, implement};

use crate::debug_log;
use crate::dialogs::Handled;
use crate::strings::Text;
use crate::top_window::KeptRunning;

/// The longest name a file descriptor holds, in UTF-16 units, without the NUL.
const LONGEST_NAME: usize = 259;
const SEPARATOR: char = '\\';

/// What is dragged out of an archive.
pub struct Dragged {
	/// The archive's numbers of the files.
	pub files: Vec<u32>,
	/// The paths of the directories the archive lists, each after those it lies
	/// below: without them the directories that hold no file would stay behind.
	pub directories: Vec<String>,
	/// Where the paths start to be told to the Explorer; if not given, at the end
	/// of the deepest directory that holds all the files.
	pub path_start: Option<usize>,
}

/// Lets the user drag files and directories out of the window until they drop or
/// cancel them.
pub fn drag(archive: Arc<Archive>, dragged: &Dragged) -> Handled {
	let items = items(&archive, dragged)?;
	if items.is_empty() {
		return Ok(());
	}
	let reader = ContentReader::new(archive)?;
	let data: IDataObject = VirtualFiles::new(items, reader).into();
	let source: IDropSource = DropSource.into();
	let mut effect = DROPEFFECT::default();
	// SAFETY: both objects live through the call, which returns once the drag ends.
	let _ended = unsafe { DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect) };
	Ok(())
}

/// A file or directory as the Explorer is told about it.
struct Item {
	/// The path the Explorer is told.
	name: Vec<u16>,
	/// The archived file; `None` for a directory.
	file: Option<u32>,
	size: u64,
	created: u64,
	modified: u64,
	attributes: u32,
}

/// The dragged directories and files as the Explorer is told about them, each
/// directory before what it holds; a directory the archive does not list is told
/// with the times of the first thing dragged from it. Files without data in the
/// archive are left out: the Explorer would make empty files of them.
fn items(archive: &Archive, dragged: &Dragged) -> std::result::Result<Vec<Item>, String> {
	let entries: Vec<_> = dragged
		.files
		.iter()
		.map(|&file| (file, archive.entry(file)))
		.filter(|(_, entry)| entry.is_stored)
		.collect();
	let path_start = dragged.path_start.unwrap_or_else(|| {
		let directories = entries.iter().map(|(_, entry)| entry.path.directory());
		match common_directory(directories).len() {
			0 => 0,
			len => len + SEPARATOR.len_utf8(),
		}
	});
	let mut items = Vec::new();
	let listed = dragged.directories.iter().filter_map(|directory| {
		let stamp = archive.directory_stamp(directory)?;
		Some((directory.get(path_start..)?, stamp))
	});
	let holding_files = entries.iter().map(|(_, entry)| {
		let stamp = DirectoryStamp {
			created: entry.created,
			modified: entry.modified,
			attributes: 0,
		};
		(entry.path.part_from(path_start).directory(), stamp)
	});
	let mut directories_told = HashSet::new();
	for (directory, stamp) in listed.chain(holding_files) {
		let ends = directory.match_indices(SEPARATOR);
		let ends = ends.map(|(end, _)| end).chain([directory.len()]);
		for directory in ends.map(|end| &directory[..end]) {
			if !directory.is_empty() && directories_told.insert(directory) {
				items.push(Item {
					name: utf16_name(directory)?,
					file: None,
					size: 0,
					created: stamp.created,
					modified: stamp.modified,
					attributes: stamp.attributes | FILE_ATTRIBUTE_DIRECTORY.0,
				});
			}
		}
	}
	for (file, entry) in &entries {
		let relative = entry.path.part_from(path_start);
		items.push(Item {
			name: utf16_name(&relative.to_string())?,
			file: Some(*file),
			size: entry.size,
			created: entry.created,
			modified: entry.modified,
			attributes: entry.attributes,
		});
	}
	Ok(items)
}

/// The deepest directory that all the directories are or lie below; empty when
/// there is none.
fn common_directory<'a>(mut directories: impl Iterator<Item = &'a str>) -> &'a str {
	let mut common = directories.next().unwrap_or_default();
	for directory in directories {
		while !is_at_or_below(directory, common) {
			common = common
				.rsplit_once(SEPARATOR)
				.map_or("", |(parent, _)| parent);
		}
	}
	common
}

/// Whether the directory is the other one or lies below it; the empty one is
/// the top, which holds them all.
fn is_at_or_below(directory: &str, other: &str) -> bool {
	let below = directory.strip_prefix(other);
	other.is_empty() || below.is_some_and(|rest| rest.is_empty() || rest.starts_with(SEPARATOR))
}

fn utf16_name(name: &str) -> std::result::Result<Vec<u16>, String> {
	let units: Vec<u16> = name.encode_utf16().collect();
	match units.len() <= LONGEST_NAME {
		true => Ok(units),
		false => Err(Text::PathTooLongToDrag.format(&[name])),
	}
}

/// The dragged files: their descriptions, and their contents read on demand.
#[implement(IDataObject, IDataObjectAsyncCapability)]
struct VirtualFiles {
	items: Vec<Item>,
	reader: Arc<Mutex<ContentReader>>,
	descriptor_format: u16,
	contents_format: u16,
	/// Whether the drop target copies the files after the drop, on its own thread.
	is_async: AtomicBool,
	/// While the drop target copies the files: the program hands them over even after
	/// its last window is closed. Copying begins and ends on threads of the system.
	operation: Mutex<Option<KeptRunning>>,
}

impl VirtualFiles {
	fn new(items: Vec<Item>, reader: ContentReader) -> Self {
		// SAFETY: the names are NUL-terminated constants.
		let [descriptor_format, contents_format] = [CFSTR_FILEDESCRIPTORW, CFSTR_FILECONTENTS]
			.map(|name| unsafe { RegisterClipboardFormatW(name) } as u16);
		VirtualFiles {
			items,
			reader: Arc::new(Mutex::new(reader)),
			descriptor_format,
			contents_format,
			is_async: AtomicBool::new(true),
			operation: Mutex::default(),
		}
	}

	fn formats(&self) -> [FORMATETC; 2] {
		let format = |format, tymed: i32| FORMATETC {
			cfFormat: format,
			dwAspect: 1,
			lindex: -1,
			tymed: tymed as u32,
			..Default::default()
		};
		[
			format(self.descriptor_format, TYMED_HGLOBAL.0),
			format(self.contents_format, TYMED_ISTREAM.0),
		]
	}

	fn is_offered(&self, format: &FORMATETC) -> bool {
		self.formats()
			.iter()
			.any(|offered| offered.cfFormat == format.cfFormat && offered.tymed & format.tymed != 0)
	}

	/// The descriptions of all the items, in global memory.
	fn descriptors(&self) -> Result<STGMEDIUM> {
		let header = size_of::<FILEGROUPDESCRIPTORW>() - size_of::<FILEDESCRIPTORW>();
		let size = header + self.items.len() * size_of::<FILEDESCRIPTORW>();
		// SAFETY: the memory is allocated with room for the header and every
		// descriptor, and written while locked.
		unsafe {
			let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size)?;
			let group = GlobalLock(memory) as *mut FILEGROUPDESCRIPTORW;
			(*group).cItems = self.items.len() as u32;
			let descriptors = (&raw mut (*group).fgd) as *mut FILEDESCRIPTORW;
			for (position, item) in self.items.iter().enumerate() {
				descriptors.add(position).write(describe(item));
			}
			let _still_locked = GlobalUnlock(memory);
			Ok(STGMEDIUM {
				tymed: TYMED_HGLOBAL.0 as u32,
				u: STGMEDIUM_0 { hGlobal: memory },
				pUnkForRelease: ManuallyDrop::new(None),
			})
		}
	}

	/// A stream of the contents of the item at the position.
	fn contents(&self, position: i32) -> Result<STGMEDIUM> {
		let item = usize::try_from(position)
			.ok()
			.and_then(|position| self.items.get(position));
		let Some(Item {
			file: Some(file),
			size,
			created,
			modified,
			..
		}) = item
		else {
			return Err(DV_E_FORMATETC.into());
		};
		let stream: IStream = FileStream {
			reader: Arc::clone(&self.reader),
			file: *file,
			size: *size,
			created: *created,
			modified: *modified,
			position: AtomicU64::new(0),
		}
		.into();
		Ok(STGMEDIUM {
			tymed: TYMED_ISTREAM.0 as u32,
			u: STGMEDIUM_0 {
				pstm: ManuallyDrop::new(Some(stream)),
			},
			pUnkForRelease: ManuallyDrop::new(None),
		})
	}
}

fn describe(item: &Item) -> FILEDESCRIPTORW {
	let mut name = [0; LONGEST_NAME + 1];
	name[..item.name.len()].copy_from_slice(&item.name);
	FILEDESCRIPTORW {
		dwFlags: [
			FD_ATTRIBUTES,
			FD_FILESIZE,
			FD_CREATETIME,
			FD_WRITESTIME,
			FD_PROGRESSUI,
			FD_UNICODE,
		]
		.iter()
		.fold(0, |flags, flag| flags | flag.0 as u32),
		dwFileAttributes: item.attributes,
		ftCreationTime: filetime(item.created),
		ftLastWriteTime: filetime(item.modified),
		nFileSizeHigh: (item.size >> 32) as u32,
		nFileSizeLow: item.size as u32,
		cFileName: name,
		..Default::default()
	}
}

fn filetime(units: u64) -> FILETIME {
	FILETIME {
		dwLowDateTime: units as u32,
		dwHighDateTime: (units >> 32) as u32,
	}
}

impl IDataObject_Impl for VirtualFiles_Impl {
	fn GetData(&self, format: *const FORMATETC) -> Result<STGMEDIUM> {
		// SAFETY: the caller passes a valid format.
		let format = unsafe { &*format };
		match (format.cfFormat, self.is_offered(format)) {
			(requested, true) if requested == self.descriptor_format => self.descriptors(),
			(requested, true) if requested == self.contents_format => self.contents(format.lindex),
			_ => Err(DV_E_FORMATETC.into()),
		}
	}

	fn GetDataHere(&self, _format: *const FORMATETC, _medium: *mut STGMEDIUM) -> Result<()> {
		Err(E_NOTIMPL.into())
	}

	fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
		// SAFETY: the caller passes a valid format.
		match self.is_offered(unsafe { &*format }) {
			true => S_OK,
			false => DV_E_FORMATETC,
		}
	}

	fn GetCanonicalFormatEtc(
		&self,
		_format: *const FORMATETC,
		canonical: *mut FORMATETC,
	) -> HRESULT {
		// SAFETY: the caller passes a structure to fill.
		unsafe { (*canonical).ptd = std::ptr::null_mut() };
		DATA_S_SAMEFORMATETC
	}

	fn SetData(
		&self,
		_format: *const FORMATETC,
		_medium: *const STGMEDIUM,
		_release: BOOL,
	) -> Result<()> {
		Err(E_NOTIMPL.into())
	}

	fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
		match direction == DATADIR_GET.0 as u32 {
			// SAFETY: the formats are copied by the call.
			true => unsafe { SHCreateStdEnumFmtEtc(&self.formats()) },
			false => Err(E_NOTIMPL.into()),
		}
	}

	fn DAdvise(
		&self,
		_format: *const FORMATETC,
		_flags: u32,
		_sink: Ref<IAdviseSink>,
	) -> Result<u32> {
		Err(OLE_E_ADVISENOTSUPPORTED.into())
	}

	fn DUnadvise(&self, _connection: u32) -> Result<()> {
		Err(OLE_E_ADVISENOTSUPPORTED.into())
	}

	fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
		Err(OLE_E_ADVISENOTSUPPORTED.into())
	}
}

/// Lets the Explorer copy the files after the drop, so this window keeps
/// answering while it does.
impl IDataObjectAsyncCapability_Impl for VirtualFiles_Impl {
	fn SetAsyncMode(&self, is_async: BOOL) -> Result<()> {
		self.is_async.store(is_async.as_bool(), Relaxed);
		Ok(())
	}

	fn GetAsyncMode(&self) -> Result<BOOL> {
		Ok(self.is_async.load(Relaxed).into())
	}

	fn StartOperation(&self, _context: Ref<IBindCtx>) -> Result<()> {
		*self.operation.lock().map_err(|_| E_FAIL)? = Some(KeptRunning::new());
		Ok(())
	}

	fn InOperation(&self) -> Result<BOOL> {
		let operation = self.operation.lock().map_err(|_| E_FAIL)?;
		Ok(operation.is_some().into())
	}

	fn EndOperation(&self, _result: HRESULT, _context: Ref<IBindCtx>, _effects: u32) -> Result<()> {
		*self.operation.lock().map_err(|_| E_FAIL)? = None;
		Ok(())
	}
}

/// Writes why a file could not be read to the debugger log: the Explorer learns
/// only that reading failed.
fn log_read_failure(file: u32, error: &paka::Error) {
	debug_log::write(&format!("cannot read file {file} of the archive: {error}"));
}

/// The contents of one archived file, read from the archive as they are asked for.
#[implement(IStream)]
struct FileStream {
	reader: Arc<Mutex<ContentReader>>,
	file: u32,
	size: u64,
	created: u64,
	modified: u64,
	position: AtomicU64,
}

impl ISequentialStream_Impl for FileStream_Impl {
	fn Read(&self, buffer: *mut c_void, len: u32, read: *mut u32) -> HRESULT {
		let target: &mut [u8] = match (buffer.is_null(), len) {
			// A slice may not start at null, even an empty one.
			(_, 0) => &mut [],
			(true, _) => return STG_E_INVALIDPOINTER,
			// SAFETY: the caller passes a buffer of `len` bytes.
			(false, _) => unsafe {
				std::slice::from_raw_parts_mut(buffer as *mut u8, len as usize)
			},
		};
		let mut filled = 0;
		let Ok(mut reader) = self.reader.lock() else {
			return STG_E_READFAULT;
		};
		while filled < target.len() {
			match reader.read(
				self.file,
				self.position.load(Relaxed),
				&mut target[filled..],
			) {
				Ok(0) => break,
				Ok(copied) => {
					filled += copied;
					self.position.fetch_add(copied as u64, Relaxed);
				}
				Err(error) => {
					log_read_failure(self.file, &error);
					return STG_E_READFAULT;
				}
			}
		}
		if !read.is_null() {
			// SAFETY: the caller passes room for the count or null.
			unsafe { *read = filled as u32 };
		}
		match filled == target.len() {
			true => S_OK,
			false => S_FALSE,
		}
	}

	fn Write(&self, _buffer: *const c_void, _len: u32, _written: *mut u32) -> HRESULT {
		STG_E_INVALIDFUNCTION
	}
}

impl IStream_Impl for FileStream_Impl {
	fn Seek(&self, offset: i64, origin: STREAM_SEEK, new_position: *mut u64) -> Result<()> {
		let base = match origin {
			STREAM_SEEK_SET => 0,
			STREAM_SEEK_CUR => self.position.load(Relaxed),
			STREAM_SEEK_END => self.size,
			_ => return Err(STG_E_INVALIDFUNCTION.into()),
		};
		let position = base
			.checked_add_signed(offset)
			.ok_or_else(|| Error::from(STG_E_INVALIDFUNCTION))?;
		self.position.store(position, Relaxed);
		if !new_position.is_null() {
			// SAFETY: the caller passes room for the position or null.
			unsafe { *new_position = position };
		}
		Ok(())
	}

	fn SetSize(&self, _size: u64) -> Result<()> {
		Err(STG_E_INVALIDFUNCTION.into())
	}

	fn CopyTo(
		&self,
		_target: Ref<IStream>,
		_len: u64,
		_read: *mut u64,
		_written: *mut u64,
	) -> Result<()> {
		Err(E_NOTIMPL.into())
	}

	fn Commit(&self, _flags: &STGC) -> Result<()> {
		Ok(())
	}

	fn Revert(&self) -> Result<()> {
		Ok(())
	}

	fn LockRegion(&self, _offset: u64, _len: u64, _kind: &LOCKTYPE) -> Result<()> {
		Err(STG_E_INVALIDFUNCTION.into())
	}

	fn UnlockRegion(&self, _offset: u64, _len: u64, _kind: u32) -> Result<()> {
		Err(STG_E_INVALIDFUNCTION.into())
	}

	fn Stat(&self, statistics: *mut STATSTG, _flags: &STATFLAG) -> Result<()> {
		// SAFETY: the caller passes a structure to fill.
		unsafe {
			*statistics = STATSTG {
				r#type: STGTY_STREAM.0 as u32,
				cbSize: self.size,
				mtime: filetime(self.modified),
				ctime: filetime(self.created),
				..Default::default()
			};
		}
		Ok(())
	}

	fn Clone(&self) -> Result<IStream> {
		Err(E_NOTIMPL.into())
	}
}

/// Ends the drag when the mouse button is let go, and cancels it on Esc.
#[implement(IDropSource)]
struct DropSource;

impl IDropSource_Impl for DropSource_Impl {
	fn QueryContinueDrag(&self, is_escape_pressed: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
		if is_escape_pressed.as_bool() {
			DRAGDROP_S_CANCEL
		} else if keys & MK_LBUTTON != MK_LBUTTON {
			DRAGDROP_S_DROP
		} else {
			S_OK
		}
	}

	fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
		DRAGDROP_S_USEDEFAULTCURSORS
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_described_file_carries_its_creation_time() {
		let item = Item {
			name: Vec::new(),
			file: Some(0),
			size: 0,
			created: 5 << 32 | 7,
			modified: 0,
			attributes: 0,
		};

		let descriptor = describe(&item);

		let created = descriptor.ftCreationTime;
		assert_ne!(descriptor.dwFlags & FD_CREATETIME.0 as u32, 0);
		assert_eq!((created.dwHighDateTime, created.dwLowDateTime), (5, 7));
	}

	#[test]
	fn common_directory_is_the_deepest_one_holding_all_paths() {
		let directories = [r"a\b\c", r"a\b", r"a\b\d"];
		assert_eq!(common_directory(directories.into_iter()), r"a\b");
	}

	#[test]
	fn common_directory_is_empty_for_paths_in_different_top_directories() {
		let directories = ["first", "second"];
		assert_eq!(common_directory(directories.into_iter()), "");
	}

	#[test]
	fn common_directory_does_not_end_inside_a_name() {
		let directories = ["data", "database"];
		assert_eq!(common_directory(directories.into_iter()), "");
	}
}

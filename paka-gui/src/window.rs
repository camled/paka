//! The main window: the files of the open archive and its figures. Packing and
//! extracting run in the windows of their own.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::iter;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;

use paka::{Archive, Selection};
use paka_naming::is_archive;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
	LVIF_TEXT, LVM_GETNEXTITEM, LVM_SETITEMCOUNT, LVN_BEGINDRAG, LVN_COLUMNCLICK, LVN_GETDISPINFOW,
	LVN_GETINFOTIPW, LVNI_SELECTED, NMHDR, NMLISTVIEW, NMLVDISPINFOW, NMLVGETINFOTIPW,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
	BN_CLICKED, EN_CHANGE, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND, WM_DROPFILES, WM_NOTIFY, WM_SIZE,
};
use windows::core::{PWSTR, w};

use crate::add_window;
use crate::controls::{Control, Fonts, Rectangle, Scale};
use crate::dialogs::{self, Handled};
use crate::drag_out;
use crate::extract_window;
use crate::layout::{Frame, GAP, LABEL_HEIGHT, ROW_HEIGHT, SECTION_GAP};
use crate::listing::{self, Listing, Sorting, columns};
use crate::strings::Text;
use crate::table::Table;
use crate::top_window::{self, Blueprint, Handler};

/// The part of the WM_ACTIVATE parameter that says whether the window is active.
const ACTIVATION_STATE: u32 = 0xFFFF;
/// `DragQueryFileW` returns the number of dropped files for this index.
const DROPPED_FILE_COUNT: u32 = u32::MAX;
/// `LVM_GETNEXTITEM` searches from the first row when it is told to start here.
const BEFORE_FIRST_ROW: isize = -1;

// Identifiers of the controls that send commands. They stay clear of the low numbers
// that the dialog keyboard handling sends for Enter and Escape.
const ID_OPEN: u16 = 100;
const ID_NEW_ARCHIVE: u16 = 101;
const ID_EXTRACT_SELECTED: u16 = 102;
const ID_EXTRACT_ALL: u16 = 103;
const ID_SEARCH: u16 = 104;
const ID_FILES: u16 = 105;

// Sizes at the design resolution.
const INITIAL_WIDTH: i32 = 960;
const INITIAL_HEIGHT: i32 = 600;
const MINIMUM_WIDTH: i32 = 800;
const MINIMUM_HEIGHT: i32 = 420;
const COMMAND_WIDTH: i32 = 140;
const SEARCH_WIDTH: i32 = 200;
const PANEL_WIDTH: i32 = 260;
const PANEL_LABEL_WIDTH: i32 = 150;

/// Creates and shows the main window.
pub fn open() -> windows::core::Result<HWND> {
	open_main(|_| {})
}

/// Creates and shows the main window with an archive open.
pub fn open_with_archive(archive: &Path) -> windows::core::Result<HWND> {
	open_main(|main_window| {
		dialogs::show_failure(main_window.window, main_window.show_archive(archive))
	})
}

fn open_main(prepare: impl FnOnce(&MainWindow)) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaMainWindow"),
		title: dialogs::TITLE,
		width: INITIAL_WIDTH,
		height: INITIAL_HEIGHT,
		minimum_width: MINIMUM_WIDTH,
		minimum_height: MINIMUM_HEIGHT,
	};
	let window = top_window::open(&blueprint, |window| {
		let main_window = MainWindow::new(window);
		prepare(&main_window);
		main_window
	})?;
	// SAFETY: the window is live and owned by this thread.
	unsafe { DragAcceptFiles(window, true) };
	Ok(window)
}

/// The state of the main window. Message handlers can run inside one another —
/// a dialog shown by one handler dispatches messages to the others — so they all
/// share the state, and the parts that change are borrowed only between calls
/// that dispatch messages.
struct MainWindow {
	window: HWND,
	scale: Scale,
	open: Control,
	new_archive: Control,
	extract_selected: Control,
	extract_all: Control,
	search: Control,
	files: Control,
	panel_heading: Control,
	statistics: Table,
	status: Control,
	listing: RefCell<Option<Listing>>,
}

impl Handler for MainWindow {
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
		match message {
			WM_COMMAND => {
				let (id, notification) = (wparam.0 as u16, (wparam.0 >> 16) as u16);
				dialogs::show_failure(self.window, self.run_command(id, u32::from(notification)));
			}
			WM_NOTIFY => self.answer_notification(lparam),
			WM_DROPFILES => {
				let dropped = take_dropped(HDROP(wparam.0 as _));
				dialogs::show_failure(self.window, self.open_dropped(dropped));
			}
			WM_SIZE => self.lay_out(),
			WM_ACTIVATE if wparam.0 as u32 & ACTIVATION_STATE != WA_INACTIVE => {
				dialogs::show_failure(self.window, self.reload_changed_archive());
			}
			_ => return false,
		}
		true
	}
}

impl MainWindow {
	fn new(window: HWND) -> Self {
		let scale = Scale::of(window);
		let main_window = MainWindow {
			window,
			scale,
			open: Control::default_button(window, &Text::OpenArchive.load(), ID_OPEN),
			new_archive: Control::button(window, &Text::NewArchive.load(), ID_NEW_ARCHIVE),
			extract_selected: Control::button(
				window,
				&Text::ExtractSelected.load(),
				ID_EXTRACT_SELECTED,
			),
			extract_all: Control::button(window, &Text::ExtractAll.load(), ID_EXTRACT_ALL),
			search: Control::search_box(window, &Text::Search.load(), ID_SEARCH),
			files: Control::virtual_list(window, ID_FILES, &columns()),
			panel_heading: Control::label(window, &Text::ArchivePanel.load()),
			statistics: Table::new(window, PANEL_LABEL_WIDTH),
			status: Control::muted_label(window, &Text::Hint.load()),
			listing: RefCell::default(),
		};
		main_window.set_fonts(Fonts::new(scale));
		main_window
	}

	fn set_fonts(&self, fonts: Fonts) {
		let with_text_font = [
			self.open,
			self.new_archive,
			self.extract_selected,
			self.extract_all,
			self.search,
			self.files,
			self.status,
		];
		for control in with_text_font {
			control.set_font(fonts.text);
		}
		self.panel_heading.set_font(fonts.strong);
		self.statistics.set_font(fonts.text);
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (id, notification) {
			(ID_OPEN, BN_CLICKED) => return self.open_archive(),
			(ID_NEW_ARCHIVE, BN_CLICKED) => {
				add_window::open_empty()?;
			}
			(ID_SEARCH, EN_CHANGE) => self.search_archive(),
			(ID_EXTRACT_SELECTED, BN_CLICKED) => return self.extract_selected(),
			(ID_EXTRACT_ALL, BN_CLICKED) => return self.extract_all(),
			_ => {}
		}
		Ok(())
	}

	/// Opens a dropped archive here, or packs whatever else was dropped: into the
	/// open archive, or else into a new one.
	fn open_dropped(&self, paths: Vec<PathBuf>) -> Handled {
		let open_archive = self
			.listing
			.borrow()
			.as_ref()
			.map(|listing| listing.path().to_owned());
		match (paths.as_slice(), open_archive) {
			([archive], _) if is_archive(archive) => return self.show_archive(archive),
			([], _) => {}
			(_, Some(archive)) => _ = add_window::add_to(&archive, paths)?,
			([first, ..], None) => {
				let folder = first.parent().unwrap_or(Path::new(""));
				add_window::open(folder, paths.clone())?;
			}
		}
		Ok(())
	}

	/// Lists the open archive again if files were added to it meanwhile.
	fn reload_changed_archive(&self) -> Handled {
		let changed = self
			.listing
			.borrow()
			.as_ref()
			.filter(|listing| listing.is_outdated())
			.map(|listing| listing.path().to_owned());
		match changed {
			Some(path) => self.show_archive(&path),
			None => Ok(()),
		}
	}

	fn open_archive(&self) -> Handled {
		match dialogs::choose_archive_to_open(self.window)? {
			Some(path) => self.show_archive(&path),
			None => Ok(()),
		}
	}

	/// Opens an archive and lists its files, in the order of the archive shown before.
	fn show_archive(&self, path: &Path) -> Handled {
		let sorting = self
			.listing
			.borrow()
			.as_ref()
			.map_or_else(Sorting::default, Listing::sorting);
		let listing = Listing::open(path, sorting)?;
		self.statistics.show(&listing.statistics());
		self.listing.replace(Some(listing));
		self.files
			.mark_sorted_column(sorting.column, sorting.is_descending);
		self.search_archive();
		Ok(())
	}

	/// Orders the list by a column, or the other way round if it already is; the
	/// files selected stay selected.
	fn sort_by_column(&self, column: usize) {
		// The listing is not borrowed while the list is told about the change: it
		// may ask for the text of a row at once.
		let sorted = self.listing.borrow_mut().as_mut().map(|listing| {
			let selected: HashSet<u32> =
				self.selected_rows().map(|row| listing.file(row)).collect();
			let sorting = listing.sorting().clicked(column);
			listing.sort(sorting);
			let selected_rows: Vec<usize> = listing.rows_of(&selected).collect();
			(sorting, selected_rows, listing.row_count())
		});
		let Some((sorting, selected_rows, rows)) = sorted else {
			return;
		};
		self.files
			.mark_sorted_column(sorting.column, sorting.is_descending);
		// The list marks rows as selected, which now show other files.
		self.files.deselect_all();
		for row in selected_rows {
			self.files.select(row);
		}
		self.files.send(LVM_SETITEMCOUNT, rows, 0);
	}

	/// Narrows the list to the files matching the search box.
	fn search_archive(&self) {
		let fragment = self.search.text();
		let shown = self.listing.borrow_mut().as_mut().map(|listing| {
			listing.search(&fragment);
			(listing.row_count(), listing.status())
		});
		if let Some((rows, status)) = shown {
			self.files.send(LVM_SETITEMCOUNT, rows, 0);
			// The scroll bar comes or goes with the rows, which changes the room.
			listing::stretch_path_column(self.files, self.scale);
			self.status.set_text(&status);
		}
	}

	fn extract_selected(&self) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let files = self.selected_rows().map(|row| listing.file(row));
			let selection = listing.archive().select_files(files);
			(
				listing.path().to_owned(),
				Arc::clone(listing.archive()),
				selection,
			)
		});
		self.extract(chosen)
	}

	/// Lets the user drag the selected files out to the Explorer.
	fn drag_selected(&self) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let files: Vec<u32> = self.selected_rows().map(|row| listing.file(row)).collect();
			(Arc::clone(listing.archive()), files)
		});
		// The listing is not borrowed during the drag: the window handles its
		// messages, and may list the archive again, until the files are dropped.
		match chosen {
			Some((archive, files)) => drag_out::drag(archive, &files),
			None => Ok(()),
		}
	}

	fn extract_all(&self) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let selection = listing.archive().select_all();
			(
				listing.path().to_owned(),
				Arc::clone(listing.archive()),
				selection,
			)
		});
		self.extract(chosen)
	}

	fn extract(&self, chosen: Option<(PathBuf, Arc<Archive>, Selection)>) -> Handled {
		let (path, archive, selection) = chosen.ok_or_else(|| Text::OpenArchiveFirst.load())?;
		extract_window::open_selection(&path, archive, selection)?;
		Ok(())
	}

	/// The rows selected in the list, ascending.
	fn selected_rows(&self) -> impl Iterator<Item = usize> {
		let next_after = |row: isize| {
			let next = self
				.files
				.send(LVM_GETNEXTITEM, row as usize, LVNI_SELECTED as isize);
			(next >= 0).then_some(next)
		};
		iter::successors(next_after(BEFORE_FIRST_ROW), move |&row| next_after(row))
			.map(|row| row as usize)
	}

	fn answer_notification(&self, lparam: LPARAM) {
		// SAFETY: the parameter of WM_NOTIFY points to a notification header, which
		// begins a display request for LVN_GETDISPINFOW and a list view
		// notification for LVN_COLUMNCLICK.
		unsafe {
			let header = &*(lparam.0 as *const NMHDR);
			match (header.idFrom == usize::from(ID_FILES), header.code) {
				(true, LVN_GETDISPINFOW) => self.fill_cell(&mut *(lparam.0 as *mut NMLVDISPINFOW)),
				(true, LVN_BEGINDRAG) => dialogs::show_failure(self.window, self.drag_selected()),
				(true, LVN_GETINFOTIPW) => self.fill_tip(&mut *(lparam.0 as *mut NMLVGETINFOTIPW)),
				(true, LVN_COLUMNCLICK) => {
					let click = &*(lparam.0 as *const NMLISTVIEW);
					self.sort_by_column(click.iSubItem as usize);
				}
				_ => {}
			}
		}
	}

	/// Gives the list the text of a cell it is about to draw.
	fn fill_cell(&self, request: &mut NMLVDISPINFOW) {
		let item = &mut request.item;
		if item.mask & LVIF_TEXT != LVIF_TEXT || item.cchTextMax <= 0 {
			return;
		}
		let listing = self.listing.borrow();
		let text = listing.as_ref().map_or_else(String::new, |listing| {
			listing.cell(item.iItem as usize, item.iSubItem as usize)
		});
		// SAFETY: the list view supplies a buffer of `cchTextMax` characters.
		unsafe { write_text(item.pszText, item.cchTextMax, &text) };
	}

	/// Gives the list the tip about the row the mouse rests on; a row without one
	/// keeps what the list put there.
	fn fill_tip(&self, request: &mut NMLVGETINFOTIPW) {
		if request.cchTextMax <= 0 {
			return;
		}
		let listing = self.listing.borrow();
		let tip = listing
			.as_ref()
			.and_then(|listing| listing.tip(request.iItem as usize));
		if let Some(tip) = tip {
			// SAFETY: the list view supplies a buffer of `cchTextMax` characters.
			unsafe { write_text(request.pszText, request.cchTextMax, &tip) };
		}
	}

	fn lay_out(&self) {
		let frame = Frame::of(self.window, self.scale);
		let [gap, section_gap, row, label] =
			[GAP, SECTION_GAP, ROW_HEIGHT, LABEL_HEIGHT].map(|size| frame.pixels(size));
		self.lay_out_command_bar(&frame);
		let top = frame.top + row + section_gap;
		let status_top = frame.bottom - label;
		let bottom = status_top - gap;
		let panel_width = frame.pixels(PANEL_WIDTH);
		let panel_left = frame.right - panel_width;
		self.files.place(Rectangle {
			width: panel_left - section_gap - frame.left,
			..frame.span(top, bottom - top)
		});
		listing::stretch_path_column(self.files, self.scale);
		self.panel_heading
			.place(frame.label(panel_left, top, panel_width));
		let table_top = frame.below_label(top);
		self.statistics.place(Rectangle {
			x: panel_left,
			y: table_top,
			width: panel_width,
			height: bottom - table_top,
		});
		self.status
			.place(frame.label(frame.left, status_top, frame.width()));
	}

	/// Places the commands at the top left and the search box at the top right.
	fn lay_out_command_bar(&self, frame: &Frame) {
		let [gap, command] = [GAP, COMMAND_WIDTH].map(|size| frame.pixels(size));
		let commands = [
			self.open,
			self.new_archive,
			self.extract_selected,
			self.extract_all,
		];
		for (command_number, button) in (0..).zip(commands) {
			let x = frame.left + command_number * (command + gap);
			button.place(frame.cell(x, frame.top, command));
		}
		let search_width = frame.pixels(SEARCH_WIDTH);
		let search = frame.cell(frame.right - search_width, frame.top, search_width);
		self.search.place(search);
	}
}

/// The paths dropped on the window.
/// Copies the text into a buffer of the given number of UTF-16 units, cut to fit,
/// with its terminating NUL.
///
/// # Safety
///
/// The buffer must hold `capacity` units, at least one.
unsafe fn write_text(buffer: PWSTR, capacity: i32, text: &str) {
	// SAFETY: the caller guarantees the size of the buffer.
	let buffer = unsafe { slice::from_raw_parts_mut(buffer.0, capacity as usize) };
	let (terminator, room) = buffer.split_last_mut().expect("the buffer is not empty");
	let mut written = 0;
	for (slot, unit) in room.iter_mut().zip(text.encode_utf16()) {
		*slot = unit;
		written += 1;
	}
	*room.get_mut(written).unwrap_or(terminator) = 0;
}

fn take_dropped(drop: HDROP) -> Vec<PathBuf> {
	// SAFETY: the handle comes from a WM_DROPFILES message and is released once,
	// after its last use; each buffer is as long as the function is told.
	unsafe {
		let count = DragQueryFileW(drop, DROPPED_FILE_COUNT, None);
		let paths = (0..count)
			.map(|position| {
				let len = DragQueryFileW(drop, position, None) as usize;
				let mut name = vec![0; len + 1];
				DragQueryFileW(drop, position, Some(&mut name));
				PathBuf::from(OsString::from_wide(&name[..len]))
			})
			.collect();
		DragFinish(drop);
		paths
	}
}

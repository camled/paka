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

use paka::Selection;
use paka_naming::is_archive;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::{
	DRAWITEMSTRUCT, LVIF_TEXT, LVM_GETNEXTITEM, LVM_GETSELECTEDCOUNT, LVM_SETITEMCOUNT,
	LVN_BEGINDRAG, LVN_COLUMNCLICK, LVN_GETDISPINFOW, LVN_ITEMCHANGED, LVN_ODSTATECHANGED,
	LVNI_SELECTED, NMCUSTOMDRAW, NMHDR, NMLISTVIEW, NMLVDISPINFOW,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
	BN_CLICKED, EN_CHANGE, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND, WM_DROPFILES, WM_NOTIFY, WM_SIZE,
};
use windows::core::{PCWSTR, w};

use crate::add_window;
use crate::command_bar::{COMMAND_BAR_HEIGHT, Command, CommandBar};
use crate::controls::{Control, Fonts, Rectangle, Scale};
use crate::dialogs::{self, Handled};
use crate::drag_out;
use crate::extract_window;
use crate::layout::{Frame, GAP, ROW_HEIGHT, SECTION_GAP};
use crate::listing::{self, Listing, Sorting, columns};
use crate::placement::Memory;
use crate::strings::Text;
use crate::table::{Figure, Table};
use crate::theme::Theme;
use crate::top_window::{self, Blueprint, Handler, SHORTCUT};

/// The part of the WM_ACTIVATE parameter that says whether the window is active.
const ACTIVATION_STATE: u32 = 0xFFFF;
/// `DragQueryFileW` returns the number of dropped files for this index.
const DROPPED_FILE_COUNT: u32 = u32::MAX;
/// The shortcuts of the commands in res/paka-gui.rc.
const SHORTCUTS: PCWSTR = PCWSTR(1 as _);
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

/// The commands of the window that open archives, and the characters of their
/// icons in the icon font.
const ARCHIVE_COMMANDS: &[Command] = &[
	Command {
		id: ID_OPEN,
		text: Text::OpenArchive,
		glyph: '\u{E838}',
	},
	Command {
		id: ID_NEW_ARCHIVE,
		text: Text::NewArchive,
		glyph: '\u{E710}',
	},
];
/// The commands of the window that extract files, and the characters of their
/// icons in the icon font.
const EXTRACT_COMMANDS: &[Command] = &[
	Command {
		id: ID_EXTRACT_SELECTED,
		text: Text::ExtractSelected,
		glyph: '\u{E896}',
	},
	Command {
		id: ID_EXTRACT_ALL,
		text: Text::ExtractAll,
		glyph: '\u{E8B3}',
	},
];

// Sizes at the design resolution.
const INITIAL_WIDTH: i32 = 960;
const INITIAL_HEIGHT: i32 = 600;
const MINIMUM_WIDTH: i32 = 800;
const MINIMUM_HEIGHT: i32 = 420;
const SEARCH_WIDTH: i32 = 200;
const PANEL_WIDTH: i32 = 260;
const STATUS_BAR_HEIGHT: i32 = 28;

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
	let title = top_window::program();
	let blueprint = Blueprint {
		class: w!("PakaMainWindow"),
		title: &title,
		width: INITIAL_WIDTH,
		height: INITIAL_HEIGHT,
		minimum_width: MINIMUM_WIDTH,
		minimum_height: MINIMUM_HEIGHT,
		memory: Memory::Place,
	};
	let window = top_window::open(&blueprint, |window| {
		let main_window = MainWindow::new(window);
		prepare(&main_window);
		main_window
	})?;
	// SAFETY: the window is live and owned by this thread.
	unsafe { DragAcceptFiles(window, true) };
	top_window::add_shortcuts(window, SHORTCUTS)?;
	Ok(window)
}

/// The state of the main window. Message handlers can run inside one another —
/// a dialog shown by one handler dispatches messages to the others — so they all
/// share the state, and the parts that change are borrowed only between calls
/// that dispatch messages.
struct MainWindow {
	window: HWND,
	scale: Scale,
	commands: CommandBar,
	search: Control,
	files: Control,
	panel_heading: Control,
	statistics: Table,
	status: Control,
	listing: RefCell<Option<Listing>>,
	fonts: Fonts,
}

impl Handler for MainWindow {
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
		match message {
			WM_COMMAND => {
				let (id, notification) = top_window::command(wparam);
				// The shortcut of a command whose button is disabled does nothing.
				if notification != SHORTCUT || self.commands.is_enabled(id) {
					dialogs::show_failure(self.window, self.run_command(id, notification));
				}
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

	fn draw(&self, item: &DRAWITEMSTRUCT, theme: &Theme) -> bool {
		let is_status = Control::from(item.hwndItem) == self.status;
		if is_status {
			theme.draw_status_bar(item, &self.status.text());
		}
		is_status
	}

	fn draw_custom(&self, draw: &NMCUSTOMDRAW, theme: &Theme) -> Option<LRESULT> {
		self.commands
			.draw_custom(draw, theme)
			.or_else(|| self.statistics.draw_custom(draw, theme))
	}
}

impl MainWindow {
	fn new(window: HWND) -> Self {
		let scale = Scale::of(window);
		let main_window = MainWindow {
			window,
			scale,
			// The search box lies over the command bar, so it is created first.
			search: Control::search_box(window, &Text::Search.load(), ID_SEARCH),
			commands: CommandBar::new(window, &[ARCHIVE_COMMANDS, EXTRACT_COMMANDS]),
			files: Control::virtual_list(window, ID_FILES, &columns()),
			panel_heading: Control::label(window, &Text::ArchivePanel.load()),
			statistics: Table::new(window, listing::STATISTICS_LABELS),
			status: Control::owner_drawn(window),
			listing: RefCell::default(),
			fonts: Fonts::new(scale),
		};
		main_window.status.set_text(&Text::Hint.load());
		main_window.set_fonts(&main_window.fonts);
		main_window.follow_selection();
		main_window
	}

	fn set_fonts(&self, fonts: &Fonts) {
		for control in [self.search, self.files, self.status] {
			control.set_font(fonts.text);
		}
		self.commands.set_font(fonts.text);
		self.panel_heading.set_font(fonts.strong);
		self.statistics.set_font(fonts.text);
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (id, notification) {
			(ID_OPEN, BN_CLICKED | SHORTCUT) => return self.open_archive(),
			(ID_NEW_ARCHIVE, BN_CLICKED | SHORTCUT) => {
				add_window::open_empty()?;
			}
			(ID_SEARCH, EN_CHANGE) => self.search_archive(),
			(ID_EXTRACT_SELECTED, BN_CLICKED | SHORTCUT) => return self.extract_selected(),
			(ID_EXTRACT_ALL, BN_CLICKED | SHORTCUT) => return self.extract_all(),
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
				let folder = first.parent().unwrap_or(Path::new("")).to_owned();
				add_window::open(&folder, paths)?;
			}
		}
		Ok(())
	}

	/// Lists the open archive again if files were added to it meanwhile.
	fn reload_changed_archive(&self) -> Handled {
		let changed = self
			.listing
			.borrow_mut()
			.as_mut()
			.filter(|listing| listing.is_outdated())
			.map(|listing| {
				// Whether or not the archive can be listed again: closing the message
				// of a failure activates the window, which would tell it over and over.
				listing.note_file();
				listing.path().to_owned()
			});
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
		let statistics: Vec<Figure> = listing.statistics().into_iter().map(Figure::from).collect();
		self.statistics.show(&statistics);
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
			let selected: HashSet<u32> = self.selected_files(listing).collect();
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
			// The list marks rows as selected, which now show other files.
			self.files.deselect_all();
			self.files.send(LVM_SETITEMCOUNT, rows, 0);
			self.follow_selection();
			// The scroll bar comes or goes with the rows, which changes the room.
			listing::stretch_path_column(self.files, self.scale);
			self.status.set_text(&status);
		}
	}

	/// Lets the user extract the selected files only while any are selected.
	fn follow_selection(&self) {
		let selected = self.files.send(LVM_GETSELECTEDCOUNT, 0, 0);
		self.commands.set_enabled(ID_EXTRACT_SELECTED, selected > 0);
	}

	fn extract_selected(&self) -> Handled {
		self.extract(|listing| listing.archive().select_files(self.selected_files(listing)))
	}

	/// Lets the user drag the selected files out to the Explorer.
	fn drag_selected(&self) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let files: Vec<u32> = self.selected_files(listing).collect();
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
		self.extract(|listing| listing.archive().select_all())
	}

	/// Opens the window that extracts the files `select` picks from the listing.
	fn extract(&self, select: impl FnOnce(&Listing) -> Selection) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let path = listing.path().to_owned();
			(path, Arc::clone(listing.archive()), select(listing))
		});
		let (path, archive, selection) = chosen.ok_or_else(|| Text::OpenArchiveFirst.load())?;
		extract_window::open_selection(&path, archive, selection)?;
		Ok(())
	}

	/// The archive's numbers of the files selected in the list, in the order of
	/// the rows.
	fn selected_files<'a>(&'a self, listing: &'a Listing) -> impl Iterator<Item = u32> + 'a {
		self.selected_rows().map(|row| listing.file(row))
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
		// SAFETY: the parameter of WM_NOTIFY points to a notification header.
		let header = unsafe { &*(lparam.0 as *const NMHDR) };
		match (header.idFrom == usize::from(ID_FILES), header.code) {
			(true, LVN_GETDISPINFOW) => {
				// SAFETY: the header begins a display request.
				self.fill_cell(unsafe { &mut *(lparam.0 as *mut NMLVDISPINFOW) });
			}
			(true, LVN_BEGINDRAG) => dialogs::show_failure(self.window, self.drag_selected()),
			// A list of its own data tells of one row changing, or of a range.
			(true, LVN_ITEMCHANGED | LVN_ODSTATECHANGED) => self.follow_selection(),
			(true, LVN_COLUMNCLICK) => {
				// SAFETY: the header begins a list view notification.
				let click = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
				self.sort_by_column(click.iSubItem as usize);
			}
			_ => {}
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
		let buffer = unsafe { slice::from_raw_parts_mut(item.pszText.0, item.cchTextMax as usize) };
		let (terminator, room) = buffer.split_last_mut().expect("the buffer is not empty");
		let mut written = 0;
		for (slot, unit) in room.iter_mut().zip(text.encode_utf16()) {
			*slot = unit;
			written += 1;
		}
		*room.get_mut(written).unwrap_or(terminator) = 0;
	}

	/// Places the lists from the command bar down to the status bar, from edge to
	/// edge of the window.
	fn lay_out(&self) {
		let frame = Frame::of(self.window, self.scale);
		let [gap, section_gap, command_bar, status_bar] =
			[GAP, SECTION_GAP, COMMAND_BAR_HEIGHT, STATUS_BAR_HEIGHT]
				.map(|size| frame.pixels(size));
		self.lay_out_command_bar(&frame);
		let client_width = frame.client_width();
		let bottom = frame.client_height() - status_bar;
		let panel_width = frame.pixels(PANEL_WIDTH);
		let panel_left = client_width - panel_width;
		self.files.place(Rectangle {
			x: 0,
			y: command_bar,
			width: panel_left - section_gap,
			height: bottom - command_bar,
		});
		listing::stretch_path_column(self.files, self.scale);
		let heading_top = command_bar + gap;
		self.panel_heading
			.place(frame.label(panel_left, heading_top, panel_width));
		let table_top = frame.below_label(heading_top);
		self.statistics.place(Rectangle {
			x: panel_left,
			y: table_top,
			width: panel_width,
			height: bottom - table_top,
		});
		self.status.place(Rectangle {
			x: 0,
			y: bottom,
			width: client_width,
			height: status_bar,
		});
	}

	/// Places the command bar across the top of the window, and the search box at
	/// its right, in the middle of its height.
	fn lay_out_command_bar(&self, frame: &Frame) {
		self.commands.place(Rectangle {
			x: 0,
			y: 0,
			width: frame.client_width(),
			height: frame.pixels(COMMAND_BAR_HEIGHT),
		});
		let search_width = frame.pixels(SEARCH_WIDTH);
		let search_top = frame.pixels((COMMAND_BAR_HEIGHT - ROW_HEIGHT) / 2);
		let search = frame.cell(frame.right - search_width, search_top, search_width);
		self.search.place(search);
	}
}

/// The paths dropped on the window.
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

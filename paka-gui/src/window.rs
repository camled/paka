//! The main window: the folders and files of the open archive and its figures.
//! Packing and extracting run in the windows of their own.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::OsString;
use std::iter;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;

use paka::{Password, Selection};
use paka_naming::is_archive;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{HGDIOBJ, ScreenToClient};
use windows::Win32::UI::Controls::{
	DRAWITEMSTRUCT, HDN_ITEMCHANGEDW, LVIF_IMAGE, LVIF_TEXT, LVITEMW, LVM_GETCOLUMNWIDTH,
	LVM_GETNEXTITEM, LVM_SETITEMCOUNT, LVN_BEGINDRAG, LVN_COLUMNCLICK, LVN_GETDISPINFOW,
	LVN_ITEMCHANGED, LVN_KEYDOWN, LVN_ODSTATECHANGED, LVNI_FOCUSED, LVNI_SELECTED, NM_DBLCLK,
	NMCUSTOMDRAW, NMHDR, NMITEMACTIVATE, NMLISTVIEW, NMLVDISPINFOW, NMLVKEYDOWN,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, VK_BACK, VK_CONTROL};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
	BN_CLICKED, EN_CHANGE, GetCursorPos, GetSystemMetrics, IDC_APPSTARTING, IDC_HAND, IDOK,
	KillTimer, LoadCursorW, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP,
	SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SCROLLBAR_COMMAND, SM_CXVSCROLL, SetCursor,
	SetCursorPos, SetTimer, WA_INACTIVE, WHEEL_DELTA, WM_ACTIVATE, WM_COMMAND, WM_CONTEXTMENU,
	WM_DESTROY, WM_DROPFILES, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NOTIFY, WM_SETCURSOR, WM_SIZE,
	WM_TIMER, WM_VSCROLL,
};
use windows::core::{PCWSTR, w};

use crate::add_window;
use crate::archive_chart::ArchiveChart;
use crate::column_widths::ColumnWidths;
use crate::command_bar::{COMMAND_BAR_HEIGHT, Command, CommandBar};
use crate::controls::{Column, Control, Fonts, Rectangle, Scale, Scroll};
use crate::debug_log;
use crate::dialogs::{self, Handled};
use crate::drag_out;
use crate::extract_window;
use crate::file_icons::FileIcons;
use crate::layout::{Frame, GAP, LABEL_GAP, MARGIN, ROW_HEIGHT, SECTION_GAP};
use crate::listing::{self, COLUMN_COUNT, Listing, Place, Sorting, View, columns};
use crate::opened_files::{self, OpenedFiles, WM_FILE_COPIED};
use crate::password_window;
use crate::placement::Memory;
use crate::popup_menu::{self, Choice};
use crate::rows::Row;
use crate::shown_columns::{ALWAYS_SHOWN, ShownColumns};
use crate::strings::Text;
use crate::theme::{ChartView, Theme};
use crate::top_window::{self, Blueprint, Handler, Kind, SHORTCUT};

/// The part of the WM_ACTIVATE parameter that says whether the window is active.
const ACTIVATION_STATE: u32 = 0xFFFF;
/// `DragQueryFileW` returns the number of dropped files for this index.
const DROPPED_FILE_COUNT: u32 = u32::MAX;
/// The key that, with Ctrl, selects every row of the list.
const SELECT_ALL_KEY: u16 = b'A' as u16;
/// The timer that shows what the selected files come to.
const SELECTION_TIMER: usize = 1;
/// How long the selection has to stay as it is before the panel tells of it: a
/// selection changing row by row would otherwise be counted over at every row.
const SELECTION_DELAY_MILLISECONDS: u32 = 100;
/// The rows of figures a notch of the mouse wheel scrolls the panel by.
const WHEEL_ROWS: i32 = 3;
/// The shortcuts of the commands in res/paka-gui.rc.
const SHORTCUTS: PCWSTR = PCWSTR(1 as _);
/// `LVM_GETNEXTITEM` searches from the first row when it is told to start here.
const BEFORE_FIRST_ROW: isize = -1;
/// The command the dialog keyboard handling sends for Enter.
const ID_ENTER: u16 = IDOK.0 as u16;

// Identifiers of the controls that send commands. They stay clear of the low numbers
// that the dialog keyboard handling sends for Enter and Escape.
const ID_OPEN: u16 = 100;
const ID_NEW_ARCHIVE: u16 = 101;
const ID_EXTRACT_SELECTED: u16 = 102;
const ID_EXTRACT_ALL: u16 = 103;
const ID_SEARCH: u16 = 104;
const ID_FILES: u16 = 105;
const ID_LOCATION: u16 = 106;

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
const PANEL_WIDTH: i32 = 240;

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
		kind: Kind::Main(Memory::Place),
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
	/// The archive and the folder of it that the list shows; the user types
	/// another folder here to go to it.
	location: Control,
	files: Control,
	columns: RefCell<ShownColumns>,
	column_widths: RefCell<ColumnWidths>,
	icons: FileIcons,
	chart_picture: Control,
	chart: RefCell<ArchiveChart>,
	panel_scroll_bar: Control,
	/// The pixels of the top of the panel that are out of sight.
	scrolled: Cell<i32>,
	listing: RefCell<Option<Listing>>,
	opened: OpenedFiles,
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
			WM_FILE_COPIED => dialogs::show_failure(self.window, self.open_copied(lparam)),
			WM_SIZE => self.lay_out(),
			WM_DESTROY => {
				self.remember_column_widths();
				return false;
			}
			WM_SETCURSOR => return self.show_copying() || self.point_at_type(),
			WM_TIMER if wparam.0 == SELECTION_TIMER => self.show_selected_part(),
			WM_VSCROLL => self.scroll_panel_to(self.scroll_target(wparam)),
			WM_MOUSEWHEEL => return self.wheel_panel(wparam),
			WM_CONTEXTMENU => {
				dialogs::show_failure(self.window, self.choose_columns(point_of(lparam)));
			}
			WM_LBUTTONDOWN => {
				if let Some(searched) = self.searched_type_at(point_of(lparam)) {
					// The search box tells of its new text as if the user typed it.
					self.search.set_text(&searched);
				}
			}
			WM_ACTIVATE if wparam.0 as u32 & ACTIVATION_STATE != WA_INACTIVE => {
				dialogs::show_failure(self.window, self.reload_changed_archive());
			}
			_ => return false,
		}
		true
	}

	fn draw(&self, item: &DRAWITEMSTRUCT, theme: &Theme) -> bool {
		let is_chart = Control::from(item.hwndItem) == self.chart_picture;
		if is_chart {
			let view = ChartView {
				heading_font: HGDIOBJ(self.fonts.strong.0),
				scrolled: self.scrolled.get(),
			};
			theme.draw_archive_chart(item, &self.chart.borrow(), &view);
		}
		is_chart
	}

	fn draw_custom(&self, draw: &NMCUSTOMDRAW, theme: &Theme) -> Option<LRESULT> {
		self.commands.draw_custom(draw, theme)
	}
}

impl MainWindow {
	fn new(window: HWND) -> Self {
		let scale = Scale::of(window);
		// The search box lies over the command bar, so it is created first.
		let search = Control::search_box(window, &Text::Search.load(), ID_SEARCH);
		let commands = CommandBar::new(window, &[ARCHIVE_COMMANDS, EXTRACT_COMMANDS]);
		let location = Control::edit(window, "", ID_LOCATION);
		let shown = remembered_columns();
		let widths = remembered_column_widths();
		let columns = shown_columns(&shown, &widths);
		let files = Control::virtual_list(window, ID_FILES, &columns);
		files.tell_parent_of_column_changes();
		let main_window = MainWindow {
			window,
			scale,
			search,
			commands,
			location,
			files,
			columns: RefCell::new(shown),
			column_widths: RefCell::new(widths),
			icons: FileIcons::attach_to(files),
			chart_picture: Control::owner_drawn(window),
			chart: RefCell::default(),
			panel_scroll_bar: Control::scroll_bar(window),
			scrolled: Cell::default(),
			listing: RefCell::default(),
			opened: OpenedFiles::new(),
			fonts: Fonts::new(scale),
		};
		main_window.set_fonts(&main_window.fonts);
		main_window.follow_selection();
		main_window
	}

	fn set_fonts(&self, fonts: &Fonts) {
		for control in [self.search, self.location, self.files, self.chart_picture] {
			control.set_font(fonts.text);
		}
		self.commands.set_font(fonts.text);
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (id, notification) {
			(ID_OPEN, BN_CLICKED | SHORTCUT) => return self.open_archive(),
			(ID_NEW_ARCHIVE, BN_CLICKED | SHORTCUT) => {
				add_window::open_empty()?;
			}
			(ID_SEARCH, EN_CHANGE) => self.search_archive(),
			(ID_ENTER, BN_CLICKED) => return self.enter(),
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
			.map(|listing| (listing.path().to_owned(), listing.password().cloned()));
		match (paths.as_slice(), open_archive) {
			([archive], _) if is_archive(archive) => return self.show_archive(archive),
			([], _) => {}
			(_, Some((archive, password))) => {
				add_window::add_to(archive, password, paths)?;
			}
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

	/// Opens an archive and lists it in the order of the archive shown before; the
	/// same archive, opened again, shows the folder it showed. Asks for the password
	/// of an encrypted one.
	fn show_archive(&self, path: &Path) -> Handled {
		let shown = self.listing.borrow().as_ref().map(|shown| {
			let sorting = shown.sorting();
			let (folder, password) = match shown.path() == path {
				true => (shown.folder().to_owned(), shown.password().cloned()),
				false => (String::new(), None),
			};
			(View { sorting, folder }, password)
		});
		let (view, password) = shown.unwrap_or_default();
		let sorting = view.sorting;
		let open = |password: Option<&Password>| Listing::open(path, password, view.clone());
		let (listing, _) = password_window::unlock(Some(self.window), path, password, open)?;
		Control::from(self.window).set_text(&top_window::title_of(&listing.name()));
		self.chart.replace(listing.chart());
		self.listing.replace(Some(listing));
		self.scroll_panel_to(0);
		self.mark_sorting(sorting);
		self.search_archive();
		Ok(())
	}

	/// Shows in the titles of the columns which one the list is ordered by.
	fn mark_sorting(&self, sorting: Sorting) {
		let place = self.columns.borrow().place_of(sorting.column);
		self.files.mark_sorted_column(place, sorting.is_descending);
	}

	/// Lets the user pick, in a menu at a point of the screen that is over the
	/// titles of the columns, a column to hide or to show again, and remembers
	/// which are shown.
	fn choose_columns(&self, at: POINT) -> Handled {
		if !self.files.has_titles_at(at) {
			return Ok(());
		}
		let choices: Vec<Choice> = {
			let shown = self.columns.borrow();
			let choice = |(column, described): (usize, Column)| Choice {
				text: described.title,
				is_checked: shown.is_shown(column),
				is_enabled: column != ALWAYS_SHOWN,
			};
			columns().into_iter().enumerate().map(choice).collect()
		};
		let Some(column) = popup_menu::choose(self.window, at, &choices)? else {
			return Ok(());
		};
		self.note_column_widths();
		// The columns are not borrowed while the list is told about them: it may
		// ask for the text of a row at once.
		let shown = {
			let mut shown = self.columns.borrow_mut();
			shown.toggle(column);
			shown.clone()
		};
		let columns = shown_columns(&shown, &self.column_widths.borrow());
		self.files.set_columns_after_first(&columns[1..]);
		let sorting = self.listing.borrow().as_ref().map(Listing::sorting);
		self.mark_sorting(sorting.unwrap_or_default());
		listing::stretch_name_column(self.files, self.scale);
		shown.remember()?;
		Ok(())
	}

	/// Takes from the list how wide the user left the columns it shows after the
	/// first, which takes the room they leave.
	fn note_column_widths(&self) {
		let shown = self.columns.borrow();
		let mut widths = self.column_widths.borrow_mut();
		for place in 1..self.files.column_count() {
			if let Some(column) = shown.column_at(place) {
				let pixels = self.files.send(LVM_GETCOLUMNWIDTH, place, 0) as i32;
				widths.set(column, self.scale.design_size(pixels));
			}
		}
	}

	/// Keeps the widths of the columns for the next time.
	fn remember_column_widths(&self) {
		self.note_column_widths();
		if let Err(error) = self.column_widths.borrow().remember() {
			debug_log::write(&format!("the widths of the columns were not kept: {error}"));
		}
	}

	/// Orders the list by the column shown at a place among its columns, or the
	/// other way round if it already is; the files selected stay selected.
	fn sort_by_column(&self, place: usize) {
		let Some(column) = self.columns.borrow().column_at(place) else {
			return;
		};
		// The listing is not borrowed while the list is told about the change: it
		// may ask for the text of a row at once.
		let sorted = self.listing.borrow_mut().as_mut().map(|listing| {
			let selected: HashSet<Row> = self.selected(listing).collect();
			let sorting = listing.sorting().clicked(column);
			listing.sort(sorting);
			let selected_rows: Vec<usize> = listing.rows_of(&selected).collect();
			(sorting, selected_rows, listing.row_count())
		});
		let Some((sorting, selected_rows, rows)) = sorted else {
			return;
		};
		self.mark_sorting(sorting);
		// The list marks rows as selected, which now show something else.
		self.files.deselect_all();
		match selected_rows.len() == rows {
			// The list tells of every row selected on its own, which takes long for
			// many of them.
			true => self.files.select_all(),
			false => selected_rows
				.into_iter()
				.for_each(|row| self.files.select(row)),
		}
		self.files.send(LVM_SETITEMCOUNT, rows, 0);
	}

	/// Lists the files of the archive matching the search box, or for an empty
	/// one the folder shown before.
	fn search_archive(&self) {
		let fragment = self.search.text();
		if let Some(listing) = self.listing.borrow_mut().as_mut() {
			listing.search(&fragment);
		}
		self.show_rows();
	}

	/// Shows the folder a row leads to, or opens the file it shows in the
	/// program of its type.
	fn open_row(&self, row: usize) {
		let file = self.listing.borrow().as_ref().and_then(|listing| {
			let Row::File(file) = listing.row(row)? else {
				return None;
			};
			Some((Arc::clone(listing.archive()), file))
		});
		match file {
			Some((archive, file)) => match self.opened.copy_of(&archive, file) {
				Some(copy) => {
					dialogs::show_failure(self.window, opened_files::open(self.window, &copy));
				}
				None => {
					self.opened.copy(archive, file, self.window);
					self.ask_for_cursor();
				}
			},
			None => {
				let folder = self.folder_by(|listing| listing.folder_behind(row));
				self.show_folder(folder);
			}
		}
	}

	/// Opens the copy of a file of the archive that a message tells is there.
	fn open_copied(&self, lparam: LPARAM) -> Handled {
		// SAFETY: the message is handled once, here.
		let copied = unsafe { self.opened.take_copied(lparam) };
		self.ask_for_cursor();
		opened_files::open(self.window, &copied?)
	}

	/// Makes the system ask anew which cursor to show, by moving the mouse to
	/// where it is.
	fn ask_for_cursor(&self) {
		let mut place = POINT::default();
		// SAFETY: the point is a live variable.
		let moved =
			unsafe { GetCursorPos(&mut place).and_then(|()| SetCursorPos(place.x, place.y)) };
		if let Err(error) = moved {
			debug_log::write(&format!("cannot ask for the cursor: {error}"));
		}
	}

	/// Shows that the program works in the background while a file is copied for
	/// opening; whether one is.
	fn show_copying(&self) -> bool {
		let is_copying = self.opened.is_copying();
		if is_copying {
			show_cursor(IDC_APPSTARTING);
		}
		is_copying
	}

	/// Does what Enter asks for where the keyboard is: goes to the folder typed
	/// as the location, or opens the row of the list the keyboard acts on.
	fn enter(&self) -> Handled {
		// SAFETY: the function only reads which window has the keyboard.
		let with_keyboard = Control::from(unsafe { GetFocus() });
		if with_keyboard == self.location {
			return self.go_to_typed_folder();
		}
		if with_keyboard == self.files {
			self.open_focused_row();
		}
		Ok(())
	}

	/// Shows the folder typed as the location, in place of what a search found,
	/// and gives the list the keyboard: a folder of the archive the typed path
	/// leads through, which is opened unless it is the open one, or else of the
	/// open archive.
	fn go_to_typed_folder(&self) -> Handled {
		let typed = self.location.text();
		let place = Place::typed(&typed, Path::is_file);
		if let Some(archive) = &place.archive
			&& !self.shows(archive)
		{
			self.show_archive(archive)?;
		}
		// A whole path of the file system that leads through no file names
		// nothing in the open archive.
		if place.archive.is_none() && Path::new(&place.folder).is_absolute() {
			return Err(Text::NoArchiveAtPath.format(&[&typed]).into());
		}
		let folder = self
			.listing
			.borrow()
			.as_ref()
			.map(|listing| listing.folder_named(&place.folder))
			.ok_or_else(|| Text::OpenArchiveFirst.load())?;
		let folder = folder.ok_or_else(|| Text::NoSuchFolder.format(&[&typed]))?;
		// The search box tells of its new text as if the user typed it.
		self.search.set_text("");
		self.show_folder(Some(folder));
		self.files.focus();
		Ok(())
	}

	/// Whether the open archive is the one at a path.
	fn shows(&self, archive: &Path) -> bool {
		let listing = self.listing.borrow();
		listing
			.as_ref()
			.is_some_and(|listing| listing.path() == archive)
	}

	/// Opens the row the keyboard acts on.
	fn open_focused_row(&self) {
		let focused = self.files.send(
			LVM_GETNEXTITEM,
			BEFORE_FIRST_ROW as usize,
			LVNI_FOCUSED as isize,
		);
		if focused >= 0 {
			self.open_row(focused as usize);
		}
	}

	/// Shows the folder that holds the one shown.
	fn leave_folder(&self) {
		let parent = self.folder_by(Listing::parent_folder);
		self.show_folder(parent);
	}

	/// The folder of the open archive that `choose` picks.
	fn folder_by(&self, choose: impl FnOnce(&Listing) -> Option<&str>) -> Option<String> {
		let listing = self.listing.borrow();
		listing.as_ref().and_then(choose).map(str::to_owned)
	}

	/// Shows a folder of the archive if one is given, with the keyboard at its
	/// first row; if it holds the folder shown before, at that one, selected.
	fn show_folder(&self, folder: Option<String>) {
		let Some(folder) = folder else {
			return;
		};
		let left = self.listing.borrow_mut().as_mut().and_then(|listing| {
			let left = listing.folder().to_owned();
			listing.show_folder(&folder);
			listing.row_of_folder(&left)
		});
		self.show_rows();
		self.files.focus_row(left.unwrap_or(0));
		if let Some(left) = left {
			self.files.select(left);
		}
	}

	/// Shows the rows the listing has now, none of them selected, and where in
	/// the archive they are.
	fn show_rows(&self) {
		let shown = self
			.listing
			.borrow()
			.as_ref()
			.map(|listing| (listing.row_count(), listing.location()));
		if let Some((rows, location)) = shown {
			// The list marks rows as selected, which now show something else.
			self.files.deselect_all();
			self.files.send(LVM_SETITEMCOUNT, rows, 0);
			self.location.set_text(&location);
			self.follow_selection();
			// The scroll bar comes or goes with the rows, which changes the room.
			listing::stretch_name_column(self.files, self.scale);
		}
	}

	/// Lets the user extract the selected rows only while any but the way out of
	/// the folder is selected, and shows what the selected files come to once the
	/// selection stays as it is.
	fn follow_selection(&self) {
		let is_any_selected = self.listing.borrow().as_ref().is_some_and(|listing| {
			let mut selected = self.selected(listing);
			selected.any(|row| row != Row::Parent)
		});
		self.commands
			.set_enabled(ID_EXTRACT_SELECTED, is_any_selected);
		// SAFETY: the window is live; setting a timer that is set starts it anew.
		unsafe {
			SetTimer(
				Some(self.window),
				SELECTION_TIMER,
				SELECTION_DELAY_MILLISECONDS,
				None,
			)
		};
	}

	/// Shows in the panel what the selected files come to.
	fn show_selected_part(&self) {
		// SAFETY: the window is live; a timer that is no longer set is no harm.
		let _killed = unsafe { KillTimer(Some(self.window), SELECTION_TIMER) };
		let selected = self.listing.borrow().as_ref().and_then(|listing| {
			let files: Vec<u32> = self.selected(listing).flat_map(Row::files).collect();
			listing.selected_part(&files)
		});
		self.chart.borrow_mut().selected = selected;
		self.scroll_panel_to(self.scrolled.get());
	}

	/// Shows the panel from `wanted` pixels below its top, or as near that as its
	/// height allows, and its scroll bar while not all of it is in sight.
	fn scroll_panel_to(&self, wanted: i32) {
		let visible = self.panel_area(&Frame::of(self.window, self.scale)).height;
		let whole = self.chart.borrow().height(self.scale);
		let scrolled = wanted.clamp(0, (whole - visible).max(0));
		self.scrolled.set(scrolled);
		self.panel_scroll_bar.set_visible(whole > visible);
		self.panel_scroll_bar.show_scroll(&Scroll {
			whole,
			visible,
			position: scrolled,
		});
		self.chart_picture.redraw();
	}

	/// Where the scroll bar of the panel asks, in the parameter of its message, to
	/// scroll the panel to.
	fn scroll_target(&self, wparam: WPARAM) -> i32 {
		let scrolled = self.scrolled.get();
		let row = self.scale.pixels(ROW_HEIGHT);
		let page = self.panel_area(&Frame::of(self.window, self.scale)).height;
		// The low word is what the user did, the high word where the thumb is.
		match SCROLLBAR_COMMAND((wparam.0 & 0xFFFF) as i32) {
			SB_LINEUP => scrolled - row,
			SB_LINEDOWN => scrolled + row,
			SB_PAGEUP => scrolled - page,
			SB_PAGEDOWN => scrolled + page,
			SB_THUMBTRACK | SB_THUMBPOSITION => ((wparam.0 >> 16) & 0xFFFF) as i32,
			SB_TOP => 0,
			SB_BOTTOM => i32::MAX,
			_ => scrolled,
		}
	}

	/// Scrolls the panel by the turn of the mouse wheel that the parameter of its
	/// message carries, if the mouse is over the panel; whether it is.
	fn wheel_panel(&self, wparam: WPARAM) -> bool {
		let panel = self.panel_area(&Frame::of(self.window, self.scale));
		let is_over_panel = self.mouse_place().is_some_and(|point| point.x >= panel.x);
		if is_over_panel {
			let turn = i32::from((wparam.0 >> 16) as i16);
			let step = WHEEL_ROWS * self.scale.pixels(ROW_HEIGHT);
			self.scroll_panel_to(self.scrolled.get() - turn * step / WHEEL_DELTA as i32);
		}
		is_over_panel
	}

	fn extract_selected(&self) -> Handled {
		self.extract(|listing| listing.selection_of(self.selected(listing)))
	}

	/// Lets the user drag the selected rows out to the Explorer.
	fn drag_selected(&self) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let dragged = listing.dragged(self.selected(listing));
			(Arc::clone(listing.archive()), dragged)
		});
		// The listing is not borrowed during the drag: the window handles its
		// messages, and may list the archive again, until the files are dropped.
		match chosen {
			Some((archive, dragged)) => drag_out::drag(archive, &dragged),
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

	/// What the rows selected in the list show, in their order.
	fn selected<'a>(&'a self, listing: &'a Listing) -> impl Iterator<Item = Row> + 'a {
		self.selected_rows().filter_map(|row| listing.row(row))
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
			(true, LVN_KEYDOWN) => {
				// SAFETY: the header begins the notification of a key.
				let key = unsafe { &*(lparam.0 as *const NMLVKEYDOWN) };
				// SAFETY: the function only reads the state of the keyboard.
				let is_control_down = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
				if is_control_down && key.wVKey == SELECT_ALL_KEY {
					self.files.select_all();
				}
				if key.wVKey == VK_BACK.0 {
					self.leave_folder();
				}
			}
			(true, NM_DBLCLK) => {
				// SAFETY: the header begins the notification of a click on a row.
				let click = unsafe { &*(lparam.0 as *const NMITEMACTIVATE) };
				// A click below the last row is on no row.
				if let Ok(row) = usize::try_from(click.iItem) {
					self.open_row(row);
				}
			}
			// The titles of the columns tell of a width the user or the list set.
			(false, HDN_ITEMCHANGEDW) => listing::stretch_name_column(self.files, self.scale),
			(true, LVN_COLUMNCLICK) => {
				// SAFETY: the header begins a list view notification.
				let click = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
				self.sort_by_column(click.iSubItem as usize);
			}
			_ => {}
		}
	}

	/// Gives the list what it asks for to draw a cell: its text, its icon or both.
	fn fill_cell(&self, request: &mut NMLVDISPINFOW) {
		let item = &mut request.item;
		let listing = self.listing.borrow();
		let Some(listing) = listing.as_ref() else {
			return;
		};
		let row = item.iItem as usize;
		if item.mask & LVIF_IMAGE == LVIF_IMAGE {
			item.iImage = match listing.row(row) {
				Some(Row::File(file)) => self
					.icons
					.of_file(listing.archive().entry(file).path.name()),
				Some(Row::Link(_)) => self.icons.link(),
				_ => self.icons.folder(),
			};
		}
		let column = self.columns.borrow().column_at(item.iSubItem as usize);
		if item.mask & LVIF_TEXT == LVIF_TEXT
			&& item.cchTextMax > 0
			&& let Some(column) = column
		{
			write_text(item, &listing.cell(row, column));
		}
	}

	/// What finds the files of the type of the picture of the archive that is at
	/// `point` of the window.
	fn searched_type_at(&self, point: POINT) -> Option<String> {
		let panel = self.panel_area(&Frame::of(self.window, self.scale));
		let is_in_panel = (panel.x..panel.x + panel.width).contains(&point.x)
			&& (panel.y..panel.y + panel.height).contains(&point.y);
		let below_top = point.y - panel.y + self.scrolled.get();
		let chart = self.chart.borrow();
		chart
			.type_at(self.scale, below_top)
			.filter(|_| is_in_panel)?
			.search_text()
	}

	/// Where the mouse is in the window; nowhere if that cannot be told.
	fn mouse_place(&self) -> Option<POINT> {
		let mut point = POINT::default();
		// SAFETY: the point is a live variable and the window is live.
		let is_in_window = unsafe {
			GetCursorPos(&mut point).is_ok() && ScreenToClient(self.window, &mut point).as_bool()
		};
		is_in_window.then_some(point)
	}

	/// Shows a hand while the mouse is over a type of files that a press searches
	/// for; whether it is.
	fn point_at_type(&self) -> bool {
		let is_over_type = self
			.mouse_place()
			.is_some_and(|point| self.searched_type_at(point).is_some());
		if is_over_type {
			show_cursor(IDC_HAND);
		}
		is_over_type
	}

	/// Where the panel goes: at the right of the window, from below the command
	/// bar down to the bottom of the window, leaving at its right the room of its
	/// scroll bar.
	fn panel_area(&self, frame: &Frame) -> Rectangle {
		let width = frame.pixels(PANEL_WIDTH - MARGIN);
		let right_room = frame
			.pixels(MARGIN)
			.max(scroll_bar_width() + frame.pixels(LABEL_GAP));
		let top = frame.pixels(COMMAND_BAR_HEIGHT + GAP);
		let bottom = frame.client_height();
		Rectangle {
			x: frame.client_width() - right_room - width,
			y: top,
			width,
			height: (bottom - top).max(0),
		}
	}

	/// Places the list, under the line that tells what it shows, from the command
	/// bar down to the bottom of the window, from the left edge of the window to
	/// the panel, and the panel with its scroll bar at the right edge.
	fn lay_out(&self) {
		let frame = Frame::of(self.window, self.scale);
		let [section_gap, command_bar, label_gap, row_height] =
			[SECTION_GAP, COMMAND_BAR_HEIGHT, LABEL_GAP, ROW_HEIGHT].map(|size| frame.pixels(size));
		self.lay_out_command_bar(&frame);
		let client_width = frame.client_width();
		let bottom = frame.client_height();
		let panel = self.panel_area(&frame);
		let list_width = panel.x - section_gap;
		let location_top = command_bar + label_gap;
		self.location.place(frame.cell(0, location_top, list_width));
		let list_top = location_top + row_height + label_gap;
		self.files.place(Rectangle {
			x: 0,
			y: list_top,
			width: list_width,
			height: bottom - list_top,
		});
		listing::stretch_name_column(self.files, self.scale);
		self.chart_picture.place(panel);
		let scroll_bar_width = scroll_bar_width();
		self.panel_scroll_bar.place(Rectangle {
			x: client_width - scroll_bar_width,
			y: command_bar,
			width: scroll_bar_width,
			height: bottom - command_bar,
		});
		// A picture keeps what it showed at its old width until it is told to draw.
		self.scroll_panel_to(self.scrolled.get());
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

/// The columns of the list that were shown last; all of them before the first
/// time, and when that cannot be told.
fn remembered_columns() -> ShownColumns {
	ShownColumns::remembered(COLUMN_COUNT).unwrap_or_else(|error| {
		debug_log::write(&format!("the shown columns were not read: {error}"));
		ShownColumns::all(COLUMN_COUNT)
	})
}

/// The widths of the columns of the list as the user left them; their own
/// before the first time, and when that cannot be told.
fn remembered_column_widths() -> ColumnWidths {
	let defaults = || columns().iter().map(|column| column.width).collect();
	ColumnWidths::remembered(defaults()).unwrap_or_else(|error| {
		debug_log::write(&format!("the widths of the columns were not read: {error}"));
		ColumnWidths::new(defaults())
	})
}

/// Those of the columns of the list that are shown, in display order, as wide
/// as the user left them.
fn shown_columns(shown: &ShownColumns, widths: &ColumnWidths) -> Vec<Column> {
	let is_shown = |(column, _): &(usize, Column)| shown.is_shown(*column);
	let columns = columns().into_iter().enumerate().filter(is_shown);
	let sized = |(column, described): (usize, Column)| Column {
		width: widths.of(column),
		..described
	};
	columns.map(sized).collect()
}

/// The width of a vertical scroll bar, in pixels.
fn scroll_bar_width() -> i32 {
	// SAFETY: the function only reads a setting of the system.
	unsafe { GetSystemMetrics(SM_CXVSCROLL) }
}

/// The place of the mouse that the parameter of a mouse message carries.
fn point_of(lparam: LPARAM) -> POINT {
	POINT {
		x: i32::from(lparam.0 as i16),
		y: i32::from((lparam.0 >> 16) as i16),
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

/// Shows a cursor of the system.
fn show_cursor(cursor: PCWSTR) {
	// SAFETY: a cursor of the system needs no module.
	unsafe {
		if let Ok(cursor) = LoadCursorW(None, cursor) {
			SetCursor(Some(cursor));
		}
	}
}

/// Writes a text, or as much of it as there is room for, where the list view
/// asks for the text of a cell.
fn write_text(item: &mut LVITEMW, text: &str) {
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

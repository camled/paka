//! The main window: what to pack, the open archive, and the running operation.

use std::cell::RefCell;
use std::error::Error;
use std::ffi::OsString;
use std::iter;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::slice;
use std::sync::Arc;

use paka::report::{self, Row};
use paka::{
	Archive, BlockSizes, DEFAULT_LEVEL, ExtractOptions, ExtractTask, PackOptions, PackTask,
	Selection, Task, default_threads,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, GetSysColorBrush};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
	LVIF_TEXT, LVM_GETNEXTITEM, LVM_SETITEMCOUNT, LVN_GETDISPINFOW, LVNI_SELECTED, NMHDR,
	NMLVDISPINFOW, PBM_SETPOS,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
	BN_CLICKED, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, EN_CHANGE, GWLP_USERDATA,
	GetClientRect, GetWindowLongPtrW, IDC_ARROW, KillTimer, LB_ADDSTRING, LB_RESETCONTENT,
	LoadCursorW, MB_ICONERROR, MINMAXINFO, MessageBoxW, PostQuitMessage, RegisterClassExW, SW_SHOW,
	SWP_NOMOVE, SWP_NOZORDER, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_COMMAND,
	WM_DESTROY, WM_DROPFILES, WM_GETMINMAXINFO, WM_NCDESTROY, WM_NOTIFY, WM_SIZE, WM_TIMER,
	WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::controls::{Control, Fonts, PROGRESS_RANGE, Rectangle, Scale};
use crate::dialogs;
use crate::job::{Job, WM_JOB_DONE, take_result};
use crate::listing::{Listing, columns};
use crate::strings::Text;

const CLASS_NAME: PCWSTR = w!("PakaMainWindow");
const TITLE: PCWSTR = w!("Paka");
const REFRESH_TIMER: usize = 1;
const REFRESH_INTERVAL_MILLISECONDS: u32 = 100;
/// `DragQueryFileW` returns the number of dropped files for this index.
const DROPPED_FILE_COUNT: u32 = u32::MAX;
/// `LVM_GETNEXTITEM` searches from the first row when it is told to start here.
const BEFORE_FIRST_ROW: isize = -1;

// Identifiers of the controls that send commands. They stay clear of the low numbers
// that the dialog keyboard handling sends for Enter and Escape.
const ID_ADD_FILES: u16 = 100;
const ID_ADD_FOLDER: u16 = 101;
const ID_CLEAR: u16 = 102;
const ID_PACK: u16 = 103;
const ID_OPEN: u16 = 104;
const ID_SEARCH: u16 = 105;
const ID_FILES: u16 = 106;
const ID_EXTRACT_SELECTED: u16 = 107;
const ID_EXTRACT_ALL: u16 = 108;
const ID_CANCEL: u16 = 109;
const ID_NONE: u16 = 0;

// Sizes at the design resolution.
const INITIAL_WIDTH: i32 = 900;
const INITIAL_HEIGHT: i32 = 780;
const MINIMUM_WIDTH: i32 = 640;
const MINIMUM_HEIGHT: i32 = 600;
const MARGIN: i32 = 10;
const GAP: i32 = 8;
const ROW_HEIGHT: i32 = 26;
const LABEL_HEIGHT: i32 = 18;
/// How far below the top of its row a label sits to line up with an edit box.
const LABEL_DROP: i32 = 5;
const BUTTON_WIDTH: i32 = 130;
const NUMBER_WIDTH: i32 = 50;
const SHORT_LABEL_WIDTH: i32 = 56;
const SEARCH_WIDTH: i32 = 220;
const REPORT_HEIGHT: i32 = 180;

type Handled = Result<(), Box<dyn Error>>;

/// Creates and shows the main window.
pub fn open() -> windows::core::Result<HWND> {
	// SAFETY: the class structure and the strings outlive the calls; the window
	// procedure matches the signature the system expects.
	let window = unsafe {
		let instance = GetModuleHandleW(None)?.into();
		let class = WNDCLASSEXW {
			cbSize: size_of::<WNDCLASSEXW>() as u32,
			lpfnWndProc: Some(window_procedure),
			hInstance: instance,
			hCursor: LoadCursorW(None, IDC_ARROW)?,
			hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
			lpszClassName: CLASS_NAME,
			..Default::default()
		};
		RegisterClassExW(&class);
		CreateWindowExW(
			WS_EX_CONTROLPARENT,
			CLASS_NAME,
			TITLE,
			WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			None,
			None,
			Some(instance),
			None,
		)?
	};
	let state = Box::new(MainWindow::new(window));
	let (width, height) = (
		state.scale.pixels(INITIAL_WIDTH),
		state.scale.pixels(INITIAL_HEIGHT),
	);
	// SAFETY: the window is live and owned by this thread. The state is freed by the
	// window procedure when the window is destroyed.
	unsafe {
		SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(state) as isize);
		SetWindowPos(window, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER)?;
		DragAcceptFiles(window, true);
		let _was_visible = ShowWindow(window, SW_SHOW);
	}
	Ok(window)
}

unsafe extern "system" fn window_procedure(
	window: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
) -> LRESULT {
	// SAFETY: the user data is null until `open` stores the state, and afterwards it
	// points to the state until this function frees it below. Messages reach the
	// window on its own thread only, and the state is used through shared references.
	unsafe {
		let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut MainWindow;
		if message == WM_NCDESTROY && !state.is_null() {
			SetWindowLongPtrW(window, GWLP_USERDATA, 0);
			drop(Box::from_raw(state));
		} else if let Some(state) = state.as_ref()
			&& state.handle(message, wparam, lparam)
		{
			return LRESULT(0);
		}
		DefWindowProcW(window, message, wparam, lparam)
	}
}

/// The state of the main window. Message handlers can run inside one another —
/// a dialog shown by one handler dispatches messages to the others — so they all
/// share the state, and the parts that change are borrowed only between calls
/// that dispatch messages.
struct MainWindow {
	window: HWND,
	scale: Scale,
	sources_label: Control,
	sources_list: Control,
	add_files: Control,
	add_folder: Control,
	clear: Control,
	level_label: Control,
	level: Control,
	threads_label: Control,
	threads: Control,
	pack: Control,
	open: Control,
	search_label: Control,
	search: Control,
	caption: Control,
	files: Control,
	extract_selected: Control,
	extract_all: Control,
	bar: Control,
	cancel: Control,
	report: Control,
	sources: RefCell<Vec<PathBuf>>,
	listing: RefCell<Option<Listing>>,
	job: RefCell<Option<Job>>,
}

impl MainWindow {
	fn new(window: HWND) -> Self {
		let scale = Scale::of(window);
		let main_window = MainWindow {
			window,
			scale,
			sources_label: Control::label(window, &Text::SourcesLabel.load()),
			sources_list: Control::list_box(window),
			add_files: Control::button(window, &Text::AddFiles.load(), ID_ADD_FILES),
			add_folder: Control::button(window, &Text::AddFolder.load(), ID_ADD_FOLDER),
			clear: Control::button(window, &Text::Clear.load(), ID_CLEAR),
			level_label: Control::label(window, &Text::Level.load()),
			level: Control::edit(window, &DEFAULT_LEVEL.to_string(), ID_NONE),
			threads_label: Control::label(window, &Text::Threads.load()),
			threads: Control::edit(window, &default_threads().to_string(), ID_NONE),
			pack: Control::button(window, &Text::Pack.load(), ID_PACK),
			open: Control::button(window, &Text::OpenArchive.load(), ID_OPEN),
			search_label: Control::label(window, &Text::Search.load()),
			search: Control::edit(window, "", ID_SEARCH),
			caption: Control::label(window, &Text::NoArchiveOpen.load()),
			files: Control::virtual_list(window, ID_FILES, &columns()),
			extract_selected: Control::button(
				window,
				&Text::ExtractSelected.load(),
				ID_EXTRACT_SELECTED,
			),
			extract_all: Control::button(window, &Text::ExtractAll.load(), ID_EXTRACT_ALL),
			bar: Control::progress_bar(window),
			cancel: Control::button(window, &Text::Cancel.load(), ID_CANCEL),
			report: Control::report(window),
			sources: RefCell::default(),
			listing: RefCell::default(),
			job: RefCell::default(),
		};
		main_window.set_fonts(Fonts::new(scale));
		main_window.report.set_text(&Text::Hint.load());
		main_window.set_busy(false);
		main_window
	}

	fn set_fonts(&self, fonts: Fonts) {
		let with_text_font = [
			self.sources_label,
			self.sources_list,
			self.add_files,
			self.add_folder,
			self.clear,
			self.level_label,
			self.level,
			self.threads_label,
			self.threads,
			self.pack,
			self.open,
			self.search_label,
			self.search,
			self.caption,
			self.files,
			self.extract_selected,
			self.extract_all,
			self.cancel,
		];
		for control in with_text_font {
			control.set_font(fonts.text);
		}
		self.report.set_font(fonts.fixed_width);
	}

	/// Handles a message; false leaves it to the default procedure.
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
		match message {
			WM_COMMAND => {
				let (id, notification) = (wparam.0 as u16, (wparam.0 >> 16) as u16);
				self.show_failure(self.run_command(id, u32::from(notification)));
			}
			WM_NOTIFY => self.answer_notification(lparam),
			WM_DROPFILES => self.add_dropped(HDROP(wparam.0 as _)),
			WM_TIMER => self.show_progress(),
			WM_JOB_DONE => {
				// SAFETY: the message comes from the job, and this is the only place
				// that takes its result.
				let result = unsafe { take_result(lparam) };
				self.show_failure(self.finish_job(result));
			}
			WM_SIZE => self.lay_out(),
			WM_GETMINMAXINFO => self.limit_size(lparam),
			// SAFETY: the function only takes the exit code.
			WM_DESTROY => unsafe { PostQuitMessage(0) },
			_ => return false,
		}
		true
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (id, notification) {
			(ID_ADD_FILES, BN_CLICKED) => self.add_sources(dialogs::choose_files(self.window)?),
			(ID_ADD_FOLDER, BN_CLICKED) => self.add_sources(dialogs::choose_folder(self.window)?),
			(ID_CLEAR, BN_CLICKED) => self.clear_sources(),
			(ID_PACK, BN_CLICKED) => return self.pack(),
			(ID_OPEN, BN_CLICKED) => return self.open_archive(),
			(ID_SEARCH, EN_CHANGE) => self.search_archive(),
			(ID_EXTRACT_SELECTED, BN_CLICKED) => return self.extract_selected(),
			(ID_EXTRACT_ALL, BN_CLICKED) => return self.extract_all(),
			(ID_CANCEL, BN_CLICKED) => self.cancel_job(),
			_ => {}
		}
		Ok(())
	}

	fn show_failure(&self, handled: Handled) {
		if let Err(error) = handled {
			let text = HSTRING::from(error.to_string());
			// SAFETY: the strings are NUL-terminated and outlive the call.
			unsafe { MessageBoxW(Some(self.window), &text, TITLE, MB_ICONERROR) };
		}
	}

	fn add_sources(&self, paths: impl IntoIterator<Item = PathBuf>) {
		for path in paths {
			let text = HSTRING::from(path.as_os_str());
			self.sources_list
				.send(LB_ADDSTRING, 0, text.as_ptr() as isize);
			self.sources.borrow_mut().push(path);
		}
	}

	fn add_dropped(&self, drop: HDROP) {
		// SAFETY: the handle comes from a WM_DROPFILES message and is released once,
		// after its last use; each buffer is as long as the function is told.
		let paths = unsafe {
			let count = DragQueryFileW(drop, DROPPED_FILE_COUNT, None);
			let paths: Vec<PathBuf> = (0..count)
				.map(|position| {
					let len = DragQueryFileW(drop, position, None) as usize;
					let mut name = vec![0; len + 1];
					DragQueryFileW(drop, position, Some(&mut name));
					PathBuf::from(OsString::from_wide(&name[..len]))
				})
				.collect();
			DragFinish(drop);
			paths
		};
		self.add_sources(paths);
	}

	fn clear_sources(&self) {
		self.sources.borrow_mut().clear();
		self.sources_list.send(LB_RESETCONTENT, 0, 0);
	}

	fn pack(&self) -> Handled {
		let sources = self.sources.borrow().clone();
		if sources.is_empty() {
			return Err(Text::NothingToPack.load().into());
		}
		let options = PackOptions {
			level: number(self.level, Text::LevelNotNumber)?,
			threads: number(self.threads, Text::ThreadsNotNumber)?,
			blocks: BlockSizes::default(),
		};
		if let Some(archive) = dialogs::choose_archive_to_create(self.window)? {
			self.start(Arc::new(PackTask::new(archive, sources, options)));
		}
		Ok(())
	}

	fn open_archive(&self) -> Handled {
		let Some(path) = dialogs::choose_archive_to_open(self.window)? else {
			return Ok(());
		};
		let listing = Listing::open(&path)?;
		self.listing.replace(Some(listing));
		self.search_archive();
		Ok(())
	}

	/// Narrows the list to the files matching the search box.
	fn search_archive(&self) {
		let fragment = self.search.text();
		let shown = self.listing.borrow_mut().as_mut().map(|listing| {
			listing.search(&fragment);
			(listing.row_count(), listing.caption())
		});
		if let Some((rows, caption)) = shown {
			self.files.send(LVM_SETITEMCOUNT, rows, 0);
			self.caption.set_text(&caption);
		}
	}

	fn extract_selected(&self) -> Handled {
		let chosen = self.listing.borrow().as_ref().map(|listing| {
			let files = self.selected_rows().map(|row| listing.file(row));
			let selection = listing.archive().select_files(files);
			(Arc::clone(listing.archive()), selection)
		});
		match chosen {
			Some((archive, selection)) => self.extract(archive, selection),
			None => Err(Text::OpenArchiveFirst.load().into()),
		}
	}

	fn extract_all(&self) -> Handled {
		let archive = self
			.listing
			.borrow()
			.as_ref()
			.map(Listing::archive)
			.cloned();
		match archive {
			Some(archive) => {
				let selection = archive.select_all();
				self.extract(archive, selection)
			}
			None => Err(Text::OpenArchiveFirst.load().into()),
		}
	}

	fn extract(&self, archive: Arc<Archive>, selection: Selection) -> Handled {
		let threads = number(self.threads, Text::ThreadsNotNumber)?;
		if let Some(destination) = dialogs::choose_folder(self.window)? {
			let options = ExtractOptions {
				destination,
				threads,
			};
			self.start(Arc::new(ExtractTask::new(archive, selection, options)));
		}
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

	fn start(&self, task: Arc<dyn Task>) {
		self.job.replace(Some(Job::start(task, self.window)));
		self.set_busy(true);
		// SAFETY: the window is live; the timer is killed when the job ends.
		unsafe {
			SetTimer(
				Some(self.window),
				REFRESH_TIMER,
				REFRESH_INTERVAL_MILLISECONDS,
				None,
			)
		};
	}

	fn cancel_job(&self) {
		if let Some(job) = self.job.borrow().as_ref() {
			job.cancel();
		}
	}

	fn show_progress(&self) {
		let shown = self.job.borrow_mut().as_mut().map(|job| {
			let snapshot = job.snapshot();
			let rows = snapshot.rows(job.current_path(&snapshot));
			(snapshot.fraction(), rows)
		});
		if let Some((fraction, rows)) = shown {
			self.bar
				.send(PBM_SETPOS, (fraction * PROGRESS_RANGE as f64) as usize, 0);
			self.report.set_text(&lines(&rows, &[]));
		}
	}

	fn finish_job(&self, result: Result<paka::Outcome, paka::Error>) -> Handled {
		self.job.replace(None);
		// SAFETY: the window is live and the timer was set by `start`.
		unsafe { KillTimer(Some(self.window), REFRESH_TIMER)? };
		self.set_busy(false);
		let bar_position = match result {
			Ok(_) => PROGRESS_RANGE as usize,
			Err(_) => 0,
		};
		self.bar.send(PBM_SETPOS, bar_position, 0);
		match result {
			Ok(outcome) => {
				self.report
					.set_text(&lines(&outcome.summary, &outcome.failures));
			}
			Err(paka::Error::Cancelled) => self.report.set_text(&Text::Cancelled.load()),
			Err(error) => {
				self.report.set_text(&error.to_string());
				return Err(error.into());
			}
		}
		Ok(())
	}

	fn set_busy(&self, is_busy: bool) {
		for control in [
			self.pack,
			self.open,
			self.extract_selected,
			self.extract_all,
		] {
			control.set_enabled(!is_busy);
		}
		self.cancel.set_enabled(is_busy);
	}

	fn answer_notification(&self, lparam: LPARAM) {
		// SAFETY: the parameter of WM_NOTIFY points to a notification header, and a
		// header with this code from the list view begins a display request.
		unsafe {
			let header = &*(lparam.0 as *const NMHDR);
			if header.idFrom == usize::from(ID_FILES) && header.code == LVN_GETDISPINFOW {
				self.fill_cell(&mut *(lparam.0 as *mut NMLVDISPINFOW));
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
		let buffer = unsafe { slice::from_raw_parts_mut(item.pszText.0, item.cchTextMax as usize) };
		let (terminator, room) = buffer.split_last_mut().expect("the buffer is not empty");
		let mut written = 0;
		for (slot, unit) in room.iter_mut().zip(text.encode_utf16()) {
			*slot = unit;
			written += 1;
		}
		*room.get_mut(written).unwrap_or(terminator) = 0;
	}

	fn limit_size(&self, lparam: LPARAM) {
		// SAFETY: the parameter of WM_GETMINMAXINFO points to this structure.
		let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
		limits.ptMinTrackSize.x = self.scale.pixels(MINIMUM_WIDTH);
		limits.ptMinTrackSize.y = self.scale.pixels(MINIMUM_HEIGHT);
	}

	fn lay_out(&self) {
		let mut client = RECT::default();
		// SAFETY: the window is live and the rectangle is a live variable.
		unsafe { GetClientRect(self.window, &mut client) }.expect("a live window has a size");
		let frame = Frame {
			scale: self.scale,
			left: self.scale.pixels(MARGIN),
			right: client.right - self.scale.pixels(MARGIN),
		};
		let archive_top = self.lay_out_pack_section(&frame);
		let archive_bottom = self.lay_out_progress_section(&frame, client.bottom);
		self.lay_out_archive_section(&frame, archive_top, archive_bottom);
	}

	/// Places the controls for packing at the top; returns where they end.
	fn lay_out_pack_section(&self, frame: &Frame) -> i32 {
		let [gap, row, button] = [GAP, ROW_HEIGHT, BUTTON_WIDTH].map(|size| frame.pixels(size));
		let mut y = frame.pixels(MARGIN);
		self.sources_label
			.place(frame.span(y, frame.pixels(LABEL_HEIGHT)));
		y += frame.pixels(LABEL_HEIGHT);
		let buttons = [self.add_files, self.add_folder, self.clear];
		let list_height = 3 * row + 2 * gap;
		self.sources_list.place(Rectangle {
			width: frame.width() - button - gap,
			..frame.span(y, list_height)
		});
		for button in buttons {
			button.place(frame.at_right(y));
			y += row + gap;
		}
		let mut x = frame.left;
		for (label, edit) in [
			(self.level_label, self.level),
			(self.threads_label, self.threads),
		] {
			label.place(frame.label(x, y, SHORT_LABEL_WIDTH));
			x += frame.pixels(SHORT_LABEL_WIDTH);
			edit.place(frame.cell(x, y, NUMBER_WIDTH));
			x += frame.pixels(NUMBER_WIDTH) + 2 * gap;
		}
		self.pack.place(frame.at_right(y));
		y + row + 2 * gap
	}

	/// Places the progress bar and the report at the bottom; returns where they begin.
	fn lay_out_progress_section(&self, frame: &Frame, bottom: i32) -> i32 {
		let [gap, row, button] = [GAP, ROW_HEIGHT, BUTTON_WIDTH].map(|size| frame.pixels(size));
		let report_height = frame.pixels(REPORT_HEIGHT);
		let report_top = bottom - frame.pixels(MARGIN) - report_height;
		let bar_top = report_top - gap - row;
		self.report.place(frame.span(report_top, report_height));
		self.bar.place(Rectangle {
			width: frame.width() - button - gap,
			..frame.span(bar_top, row)
		});
		self.cancel.place(frame.at_right(bar_top));
		bar_top - gap
	}

	/// Places the controls of the open archive between the other two sections.
	fn lay_out_archive_section(&self, frame: &Frame, top: i32, bottom: i32) {
		let [gap, row, button] = [GAP, ROW_HEIGHT, BUTTON_WIDTH].map(|size| frame.pixels(size));
		self.open.place(frame.cell(frame.left, top, BUTTON_WIDTH));
		let mut x = frame.left + button + 2 * gap;
		self.search_label
			.place(frame.label(x, top, SHORT_LABEL_WIDTH));
		x += frame.pixels(SHORT_LABEL_WIDTH);
		self.search.place(frame.cell(x, top, SEARCH_WIDTH));
		x += frame.pixels(SEARCH_WIDTH) + 2 * gap;
		self.caption.place(Rectangle {
			width: frame.right - x,
			..frame.label(x, top, 0)
		});
		let buttons_top = bottom - row;
		let list_top = top + row + gap;
		self.files
			.place(frame.span(list_top, buttons_top - gap - list_top));
		self.extract_selected
			.place(frame.cell(frame.left, buttons_top, BUTTON_WIDTH));
		self.extract_all
			.place(frame.cell(frame.left + button + gap, buttons_top, BUTTON_WIDTH));
	}
}

/// The horizontal extent the controls are laid out in, in pixels.
struct Frame {
	scale: Scale,
	left: i32,
	right: i32,
}

impl Frame {
	fn pixels(&self, size: i32) -> i32 {
		self.scale.pixels(size)
	}

	fn width(&self) -> i32 {
		self.right - self.left
	}

	/// The whole width, at the given height.
	fn span(&self, y: i32, height: i32) -> Rectangle {
		Rectangle {
			x: self.left,
			y,
			width: self.width(),
			height,
		}
	}

	/// One row high and `width` design units wide.
	fn cell(&self, x: i32, y: i32, width: i32) -> Rectangle {
		Rectangle {
			x,
			y,
			width: self.pixels(width),
			height: self.pixels(ROW_HEIGHT),
		}
	}

	/// A label lined up with the edit boxes of the row that starts at `y`.
	fn label(&self, x: i32, y: i32, width: i32) -> Rectangle {
		Rectangle {
			x,
			y: y + self.pixels(LABEL_DROP),
			width: self.pixels(width),
			height: self.pixels(LABEL_HEIGHT),
		}
	}

	/// A button at the right edge.
	fn at_right(&self, y: i32) -> Rectangle {
		self.cell(self.right - self.pixels(BUTTON_WIDTH), y, BUTTON_WIDTH)
	}
}

/// The number typed into an edit box.
fn number<T: std::str::FromStr>(edit: Control, not_number: Text) -> Result<T, Box<dyn Error>> {
	let parsed = edit.text().trim().parse();
	parsed.map_err(|_| not_number.load().into())
}

/// The text of the report box: the rows, then what was skipped.
fn lines(rows: &[Row], failures: &[paka::Failure]) -> String {
	let rows = rows.iter().map(report::line);
	let failures = failures.iter().map(ToString::to_string);
	rows.chain(failures).collect::<Vec<_>>().join("\r\n")
}

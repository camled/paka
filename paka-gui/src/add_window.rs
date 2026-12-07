//! The window "Add to archive": packs files and folders into an archive the
//! user names.

use std::cell::RefCell;
use std::error::Error;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{BlockSizes, DEFAULT_LEVEL, PackOptions, PackTask, Task, default_threads};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::BN_CLICKED;
use windows::core::w;

use crate::controls::{Control, Fonts};
use crate::dialogs::{self, Handled};
use crate::fields::{NumberField, PathField};
use crate::layout::{FIELD_HEIGHT, Frame, SECTION_GAP};
use crate::naming;
use crate::strings::Text;
use crate::table::Row;
use crate::task_window::{self, Form, Tasks, path_rows};
use crate::top_window::Blueprint;

const ID_BROWSE: u16 = 100;
const ID_ADD_FILES: u16 = 101;
const ID_ADD_FOLDER: u16 = 102;
// Size at the design resolution.
const WIDTH: i32 = 520;
const HEIGHT: i32 = 400;
const MINIMUM_WIDTH: i32 = 440;
const MINIMUM_HEIGHT: i32 = 300;

/// Opens the window for packing `sources`, suggesting an archive in `folder`.
pub fn open(folder: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let archive = naming::archive_suggestion(folder, &sources);
	open_for(&archive, sources)
}

/// Opens the window with nothing to pack yet.
pub fn open_empty() -> windows::core::Result<HWND> {
	open_for(Path::new(""), Vec::new())
}

/// Opens the window for adding `sources` to an existing archive.
pub fn add_to(archive: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	open_for(archive, sources)
}

/// Packs `sources` into `archive` without asking, in the window that shows how.
pub fn pack_into(archive: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let window = open_for(archive, sources)?;
	task_window::confirm(window)?;
	Ok(window)
}

fn open_for(archive: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaAddWindow"),
		title: &Text::AddTitle.load(),
		width: WIDTH,
		height: HEIGHT,
		minimum_width: MINIMUM_WIDTH,
		minimum_height: MINIMUM_HEIGHT,
	};
	task_window::open(&blueprint, |window| AddForm {
		window,
		archive: PathField::new(window, Text::ArchiveLabel, archive, ID_BROWSE),
		level: NumberField::new(window, Text::Level, &DEFAULT_LEVEL.to_string()),
		threads: NumberField::new(window, Text::Threads, &default_threads().to_string()),
		add_files: Control::button(window, &Text::AddFiles.load(), ID_ADD_FILES),
		add_folder: Control::button(window, &Text::AddFolder.load(), ID_ADD_FOLDER),
		sources: RefCell::new(sources),
		suggestion: RefCell::new(archive.to_owned()),
	})
}

struct AddForm {
	window: HWND,
	archive: PathField,
	level: NumberField,
	threads: NumberField,
	add_files: Control,
	add_folder: Control,
	sources: RefCell<Vec<PathBuf>>,
	/// The archive the window suggested last; replaced by a new suggestion
	/// until the user names another archive.
	suggestion: RefCell<PathBuf>,
}

impl AddForm {
	fn add_sources(&self, paths: impl IntoIterator<Item = PathBuf>) {
		self.sources.borrow_mut().extend(paths);
		let sources = self.sources.borrow();
		let Some(folder) = sources.first().and_then(|first| first.parent()) else {
			return;
		};
		if self.archive.path() == *self.suggestion.borrow() {
			let suggestion = naming::archive_suggestion(folder, &sources);
			self.archive.set_path(&suggestion);
			self.suggestion.replace(suggestion);
		}
	}
}

impl Form for AddForm {
	fn set_fonts(&self, fonts: Fonts) {
		self.archive.set_fonts(fonts);
		self.level.set_fonts(fonts);
		self.threads.set_fonts(fonts);
		self.add_files.set_font(fonts.text);
		self.add_folder.set_font(fonts.text);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.archive.set_enabled(is_enabled);
		self.level.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
		self.add_files.set_enabled(is_enabled);
		self.add_folder.set_enabled(is_enabled);
	}

	fn lay_out(&self, frame: &Frame) -> i32 {
		let [field, section_gap] = [FIELD_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		self.archive.place(frame, frame.top);
		let numbers_top = frame.top + field + section_gap;
		let x = self.level.place(frame, frame.left, numbers_top);
		self.threads.place(frame, x, numbers_top);
		let buttons = [self.add_files, self.add_folder];
		frame.buttons_at_right(frame.below_label(numbers_top), &buttons);
		numbers_top + field
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (id, notification) {
			(ID_BROWSE, BN_CLICKED) => {
				let chosen = dialogs::choose_archive_to_create(self.window, &self.archive.path())?;
				if let Some(archive) = chosen {
					self.archive.set_path(&archive);
				}
			}
			(ID_ADD_FILES, BN_CLICKED) => self.add_sources(dialogs::choose_files(self.window)?),
			(ID_ADD_FOLDER, BN_CLICKED) => self.add_sources(dialogs::choose_folder(self.window)?),
			_ => {}
		}
		Ok(())
	}

	fn plan(&self) -> Vec<Row> {
		path_rows(&self.sources.borrow())
	}

	fn tasks(&self) -> Result<Tasks, Box<dyn Error>> {
		let sources = self.sources.borrow().clone();
		if sources.is_empty() {
			return Err(Text::NothingToPack.load().into());
		}
		let options = PackOptions {
			level: self.level.value(Text::LevelNotNumber)?,
			threads: self.threads.value(Text::ThreadsNotNumber)?,
			blocks: BlockSizes::default(),
			long_distance: false,
		};
		let archive = self.archive.path();
		// Packing into an archive that exists adds to it, as in other archivers.
		let task = match archive.exists() {
			true => PackTask::add_to(archive, sources, options),
			false => PackTask::new(archive, sources, options),
		};
		let task: Arc<dyn Task> = Arc::new(task);
		Ok(Box::new(iter::once(Ok(task))))
	}
}

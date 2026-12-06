//! The window "Add to archive": packs the files and folders selected in the
//! Explorer into an archive the user names.

use std::error::Error;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{BlockSizes, DEFAULT_LEVEL, PackOptions, PackTask, Task, default_threads};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::BN_CLICKED;
use windows::core::w;

use crate::controls::Fonts;
use crate::dialogs::{self, Handled};
use crate::fields::{NumberField, PathField};
use crate::layout::{Frame, GAP, ROW_HEIGHT};
use crate::naming;
use crate::strings::Text;
use crate::task_window::{self, Form, Tasks};
use crate::top_window::Blueprint;

const ID_BROWSE: u16 = 100;
// Size at the design resolution.
const WIDTH: i32 = 620;
const HEIGHT: i32 = 380;

/// Opens the window for packing `sources`, suggesting an archive in `folder`.
pub fn open(folder: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let archive = naming::archive_suggestion(folder, &sources);
	open_for(&archive, sources)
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
	};
	task_window::open(&blueprint, |window| AddForm {
		window,
		archive: PathField::new(window, Text::ArchiveLabel, archive, ID_BROWSE),
		level: NumberField::new(window, Text::Level, &DEFAULT_LEVEL.to_string()),
		threads: NumberField::new(window, Text::Threads, &default_threads().to_string()),
		sources,
	})
}

struct AddForm {
	window: HWND,
	archive: PathField,
	level: NumberField,
	threads: NumberField,
	sources: Vec<PathBuf>,
}

impl Form for AddForm {
	fn set_fonts(&self, fonts: Fonts) {
		self.archive.set_fonts(fonts);
		self.level.set_fonts(fonts);
		self.threads.set_fonts(fonts);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.archive.set_enabled(is_enabled);
		self.level.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
	}

	fn lay_out(&self, frame: &Frame) -> i32 {
		let [gap, row] = [GAP, ROW_HEIGHT].map(|size| frame.pixels(size));
		self.archive.place(frame, frame.top);
		let numbers_top = frame.top + row + gap;
		let x = self.level.place(frame, frame.left, numbers_top);
		self.threads.place(frame, x, numbers_top);
		numbers_top + row
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		if (id, notification) == (ID_BROWSE, BN_CLICKED)
			&& let Some(archive) =
				dialogs::choose_archive_to_create(self.window, &self.archive.path())?
		{
			self.archive.set_path(&archive);
		}
		Ok(())
	}

	fn tasks(&self) -> Result<Tasks, Box<dyn Error>> {
		let options = PackOptions {
			level: self.level.value(Text::LevelNotNumber)?,
			threads: self.threads.value(Text::ThreadsNotNumber)?,
			blocks: BlockSizes::default(),
		};
		let task: Arc<dyn Task> = Arc::new(PackTask::new(
			self.archive.path(),
			self.sources.clone(),
			options,
		));
		Ok(Box::new(iter::once(Ok(task))))
	}
}

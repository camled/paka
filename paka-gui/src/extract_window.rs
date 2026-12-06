//! The window "Extract": extracts the archives selected in the Explorer into a
//! folder the user chooses.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{Archive, ExtractOptions, ExtractTask, Task, default_threads};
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

/// Where each archive goes, given the destination in the window.
type Placement = fn(&Path, &[PathBuf]) -> Vec<(PathBuf, PathBuf)>;

/// Opens the window for extracting `archives`, suggesting where to.
pub fn open(archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let destination = naming::suggested_destination(&archives);
	open_for(&destination, archives, naming::extraction_targets)
}

/// Extracts every archive straight into `folder` without asking, in the window
/// that shows how.
pub fn extract_here(folder: &Path, archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	confirmed(open_for(folder, archives, naming::shared_targets)?)
}

/// Extracts each archive into a folder named after it in `folder` without
/// asking, in the window that shows how.
pub fn extract_into_folders(folder: &Path, archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let destination = naming::named_destination(folder, &archives);
	confirmed(open_for(
		&destination,
		archives,
		naming::extraction_targets,
	)?)
}

fn confirmed(window: HWND) -> windows::core::Result<HWND> {
	task_window::confirm(window)?;
	Ok(window)
}

fn open_for(
	destination: &Path,
	archives: Vec<PathBuf>,
	placement: Placement,
) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaExtractWindow"),
		title: &Text::ExtractTitle.load(),
		width: WIDTH,
		height: HEIGHT,
	};
	task_window::open(&blueprint, |window| ExtractForm {
		window,
		destination: PathField::new(window, Text::DestinationLabel, destination, ID_BROWSE),
		threads: NumberField::new(window, Text::Threads, &default_threads().to_string()),
		archives,
		placement,
	})
}

struct ExtractForm {
	window: HWND,
	destination: PathField,
	threads: NumberField,
	archives: Vec<PathBuf>,
	placement: Placement,
}

impl Form for ExtractForm {
	fn set_fonts(&self, fonts: Fonts) {
		self.destination.set_fonts(fonts);
		self.threads.set_fonts(fonts);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.destination.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
	}

	fn lay_out(&self, frame: &Frame) -> i32 {
		let [gap, row] = [GAP, ROW_HEIGHT].map(|size| frame.pixels(size));
		self.destination.place(frame, frame.top);
		let numbers_top = frame.top + row + gap;
		self.threads.place(frame, frame.left, numbers_top);
		numbers_top + row
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		if (id, notification) == (ID_BROWSE, BN_CLICKED)
			&& let Some(folder) =
				dialogs::choose_destination(self.window, &self.destination.path())?
		{
			self.destination.set_path(&folder);
		}
		Ok(())
	}

	fn tasks(&self) -> Result<Tasks, Box<dyn Error>> {
		let threads = self.threads.value(Text::ThreadsNotNumber)?;
		let targets = (self.placement)(&self.destination.path(), &self.archives);
		let tasks = targets.into_iter().map(move |(archive, destination)| {
			let archive = Arc::new(Archive::open(&archive)?);
			let selection = archive.select_all();
			let options = ExtractOptions {
				destination,
				threads,
			};
			let task: Arc<dyn Task> = Arc::new(ExtractTask::new(archive, selection, options));
			Ok(task)
		});
		Ok(Box::new(tasks))
	}
}

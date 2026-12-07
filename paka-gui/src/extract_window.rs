//! The window "Extract": extracts whole archives, or the files selected in
//! the main window, into a folder the user chooses.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{Archive, ExtractOptions, ExtractTask, Selection, Task};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::BN_CLICKED;
use windows::core::w;

use crate::controls::Fonts;
use crate::dialogs::{self, Handled};
use crate::fields::{CheckBoxField, ChoiceField, Choices, PathField};
use crate::layout::{FIELD_HEIGHT, Frame, SECTION_GAP};
use crate::naming;
use crate::strings::Text;
use crate::table::Row;
use crate::task_window::{self, Form, Tasks, path_rows};
use crate::top_window::Blueprint;

const ID_BROWSE: u16 = 100;
const ID_THREADS: u16 = 101;
// Size at the design resolution.
const WIDTH: i32 = 520;
const HEIGHT: i32 = 400;
const MINIMUM_WIDTH: i32 = 440;
const MINIMUM_HEIGHT: i32 = 300;

/// Where each archive goes, given the destination in the window.
type Placement = fn(&Path, &[PathBuf]) -> Vec<(PathBuf, PathBuf)>;

/// Opens the window for extracting `archives`, suggesting where to.
pub fn open(archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let destination = naming::suggested_destination(&archives);
	open_for(
		&destination,
		WholeArchives::new(archives, naming::extraction_targets),
	)
}

/// Opens the window for extracting the selected files of the archive at `path`.
pub fn open_selection(
	path: &Path,
	archive: Arc<Archive>,
	selection: Selection,
) -> windows::core::Result<HWND> {
	let destination = naming::suggested_destination(&[path.to_owned()]);
	let part = ArchivePart {
		path: path.to_owned(),
		archive,
		selection,
	};
	open_for(&destination, part)
}

/// Extracts every archive straight into `folder` without asking, in the window
/// that shows how.
pub fn extract_here(folder: &Path, archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let extraction = WholeArchives::new(archives, naming::shared_targets);
	confirmed(open_for(folder, extraction)?)
}

/// Extracts each archive into a folder named after it in `folder` without
/// asking, in the window that shows how.
pub fn extract_into_folders(folder: &Path, archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let destination = naming::named_destination(folder, &archives);
	let extraction = WholeArchives::new(archives, naming::extraction_targets);
	confirmed(open_for(&destination, extraction)?)
}

fn confirmed(window: HWND) -> windows::core::Result<HWND> {
	task_window::confirm(window)?;
	Ok(window)
}

fn open_for(
	destination: &Path,
	extraction: impl Extraction + 'static,
) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaExtractWindow"),
		title: &Text::ExtractTitle.load(),
		width: WIDTH,
		height: HEIGHT,
		minimum_width: MINIMUM_WIDTH,
		minimum_height: MINIMUM_HEIGHT,
	};
	task_window::open(&blueprint, |window| ExtractForm {
		window,
		destination: PathField::new(window, Text::DestinationLabel, destination, ID_BROWSE),
		threads: ChoiceField::new(window, Text::Threads, Choices::threads(), ID_THREADS),
		extraction,
	})
}

/// What a window extracts.
trait Extraction {
	/// What the window will extract, shown until it starts.
	fn plan(&self) -> Vec<Row>;
	/// The tasks that extract it into `destination`.
	fn tasks(&self, destination: &Path, threads: usize) -> Tasks;
}

/// Whole archives, each placed as `placement` says.
struct WholeArchives {
	archives: Vec<PathBuf>,
	placement: Placement,
}

impl WholeArchives {
	fn new(archives: Vec<PathBuf>, placement: Placement) -> Self {
		WholeArchives {
			archives,
			placement,
		}
	}
}

impl Extraction for WholeArchives {
	fn plan(&self) -> Vec<Row> {
		path_rows(&self.archives)
	}

	fn tasks(&self, destination: &Path, threads: usize) -> Tasks {
		let targets = (self.placement)(destination, &self.archives);
		let tasks = targets.into_iter().map(move |(archive, destination)| {
			let archive = Arc::new(Archive::open(&archive)?);
			let selection = archive.select_all();
			Ok(extract_task(archive, selection, destination, threads))
		});
		Box::new(tasks)
	}
}

/// Files selected in an open archive.
struct ArchivePart {
	path: PathBuf,
	archive: Arc<Archive>,
	selection: Selection,
}

impl Extraction for ArchivePart {
	fn plan(&self) -> Vec<Row> {
		path_rows(std::slice::from_ref(&self.path))
	}

	fn tasks(&self, destination: &Path, threads: usize) -> Tasks {
		let task = extract_task(
			Arc::clone(&self.archive),
			self.selection.clone(),
			destination.to_owned(),
			threads,
		);
		Box::new(std::iter::once(Ok(task)))
	}
}

fn extract_task(
	archive: Arc<Archive>,
	selection: Selection,
	destination: PathBuf,
	threads: usize,
) -> Arc<dyn Task> {
	let options = ExtractOptions {
		destination,
		threads,
	};
	Arc::new(ExtractTask::new(archive, selection, options))
}

struct ExtractForm<E> {
	window: HWND,
	destination: PathField,
	threads: ChoiceField<usize>,
	extraction: E,
}

impl<E: Extraction> Form for ExtractForm<E> {
	fn set_fonts(&self, fonts: Fonts) {
		self.destination.set_fonts(fonts);
		self.threads.set_fonts(fonts);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.destination.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
	}

	/// From the top: where to extract, then how.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32 {
		let [field, section_gap] = [FIELD_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		self.destination.place(frame, frame.top);
		let options_top = frame.top + field + section_gap;
		let x = self.threads.place(frame, frame.left, options_top);
		priority.place(frame, x, frame.below_label(options_top));
		options_top + field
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

	fn plan(&self) -> Vec<Row> {
		self.extraction.plan()
	}

	fn tasks(&self) -> Result<Tasks, Box<dyn Error>> {
		let threads = self.threads.value();
		Ok(self.extraction.tasks(&self.destination.path(), threads))
	}
}

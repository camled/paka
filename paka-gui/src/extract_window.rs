//! The window "Extract": extracts whole archives, or the files selected in
//! the main window, into a folder the user chooses.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{iter, slice};

use paka::{Archive, ExtractMemory, ExtractOptions, ExtractTask, Selection, Task};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{BN_CLICKED, CBN_SELCHANGE};
use windows::core::w;

use crate::controls::{Control, Fonts};
use crate::debug_log;
use crate::dialogs::{self, Handled};
use crate::fields::{CheckBoxField, ChoiceField, Choices, PathField};
use crate::figures::NumberFormat;
use crate::layout::{FIELD_HEIGHT, Frame, SECTION_GAP};
use crate::naming;
use crate::strings::Text;
use crate::table::Row;
use crate::task_window::{self, Form, Tasks, path_rows};
use crate::top_window::{self, Blueprint};

const ID_BROWSE: u16 = 100;
const ID_THREADS: u16 = 101;
// Height at the design resolution.
const HEIGHT: i32 = 475;
const MINIMUM_HEIGHT: i32 = 375;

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
		memory: archive.extract_memory(&selection),
		archive,
		selection,
	};
	open_for(&destination, part)
}

/// Extracts every archive straight into `folder` without asking, in the window
/// that shows how.
pub fn extract_here(folder: &Path, archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let extraction = WholeArchives::new(archives, naming::shared_targets);
	task_window::confirmed(open_for(folder, extraction)?)
}

/// Extracts each archive into a folder named after it in `folder` without
/// asking, in the window that shows how.
pub fn extract_into_folders(folder: &Path, archives: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let destination = naming::named_destination(folder, &archives);
	let extraction = WholeArchives::new(archives, naming::extraction_targets);
	task_window::confirmed(open_for(&destination, extraction)?)
}

fn open_for(
	destination: &Path,
	extraction: impl Extraction + 'static,
) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaExtractWindow"),
		title: &top_window::task_title(Text::ExtractTitle),
		width: task_window::WIDTH,
		height: HEIGHT,
		minimum_width: task_window::WIDTH,
		minimum_height: MINIMUM_HEIGHT,
	};
	task_window::open(&blueprint, |window| {
		let form = ExtractForm {
			window,
			destination: PathField::new(window, Text::DestinationLabel, destination, ID_BROWSE),
			threads: ChoiceField::new(window, Text::Threads, Choices::threads(), ID_THREADS),
			memory: Control::muted_label(window, ""),
			extraction,
		};
		form.show_memory();
		form
	})
}

/// What a window extracts.
trait Extraction {
	/// What the window will extract, shown until it starts.
	fn plan(&self) -> Vec<Row>;
	/// The tasks that extract it into `destination`.
	fn tasks(&self, destination: &Path, threads: usize) -> Tasks;
	/// The memory extracting it on `threads` takes at most, if it can be told.
	fn memory(&self, threads: usize) -> Option<u64>;
}

/// Whole archives, each placed as `placement` says.
struct WholeArchives {
	archives: Vec<PathBuf>,
	placement: Placement,
	/// The memory extracting each archive that opens takes; they are extracted one
	/// after another.
	memories: Vec<ExtractMemory>,
}

impl WholeArchives {
	fn new(archives: Vec<PathBuf>, placement: Placement) -> Self {
		WholeArchives {
			memories: archives
				.iter()
				.filter_map(|archive| whole_memory(archive))
				.collect(),
			archives,
			placement,
		}
	}
}

/// The memory extracting all of an archive takes; nothing for an archive that does
/// not open, which its task reports.
fn whole_memory(path: &Path) -> Option<ExtractMemory> {
	match Archive::open(path) {
		Ok(archive) => Some(archive.extract_memory(&archive.select_all())),
		Err(error) => {
			let path = path.display();
			debug_log::write(&format!(
				"cannot tell the memory extracting {path} takes: {error}"
			));
			None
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

	fn memory(&self, threads: usize) -> Option<u64> {
		self.memories
			.iter()
			.map(|memory| memory.bytes(threads))
			.max()
	}
}

/// Files selected in an open archive.
struct ArchivePart {
	path: PathBuf,
	archive: Arc<Archive>,
	selection: Selection,
	memory: ExtractMemory,
}

impl Extraction for ArchivePart {
	fn plan(&self) -> Vec<Row> {
		path_rows(slice::from_ref(&self.path))
	}

	fn tasks(&self, destination: &Path, threads: usize) -> Tasks {
		let task = extract_task(
			Arc::clone(&self.archive),
			self.selection.clone(),
			destination.to_owned(),
			threads,
		);
		Box::new(iter::once(Ok(task)))
	}

	fn memory(&self, threads: usize) -> Option<u64> {
		Some(self.memory.bytes(threads))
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
	/// The memory extracting on the threads picked takes.
	memory: Control,
	extraction: E,
}

impl<E: Extraction> ExtractForm<E> {
	fn show_memory(&self) {
		let memory = self.extraction.memory(self.threads.value());
		let text = memory.map(|bytes| {
			let bytes = NumberFormat::user().bytes(bytes);
			Text::MemoryValue.format(&[&bytes])
		});
		self.memory.set_text(&text.unwrap_or_default());
	}
}

impl<E: Extraction> Form for ExtractForm<E> {
	fn set_fonts(&self, fonts: &Fonts) {
		self.destination.set_fonts(fonts);
		self.threads.set_fonts(fonts);
		self.memory.set_font(fonts.text);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.destination.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
	}

	/// From the top: where to extract, then how, with the memory that takes above.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32 {
		let [field, section_gap] = [FIELD_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		self.destination.place(frame, frame.top);
		let options_top = frame.top + field + section_gap;
		let x = self.threads.place(frame, frame.left, options_top);
		self.memory
			.place(frame.label(x, options_top, frame.right - x));
		priority.place(frame, x, frame.below_label(options_top));
		options_top + field
	}

	fn action(&self) -> Text {
		Text::Extract
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (id, notification) {
			(ID_BROWSE, BN_CLICKED) => {
				let chosen = dialogs::choose_destination(self.window, &self.destination.path())?;
				if let Some(folder) = chosen {
					self.destination.set_path(&folder);
				}
			}
			(ID_THREADS, CBN_SELCHANGE) => self.show_memory(),
			_ => {}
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

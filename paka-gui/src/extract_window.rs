//! The window "Extract": extracts whole archives, or the files selected in
//! the main window, into a folder the user chooses.

use std::error::Error;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{
	Archive, ExistingFiles, ExtractMemory, ExtractOptions, ExtractTask, Password, Selection, Task,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{BN_CLICKED, CBN_SELCHANGE};
use windows::core::w;

use crate::controls::{Control, Fonts};
use crate::debug_log;
use crate::dialogs::{self, Handled};
use crate::fields::{CheckBoxField, ChoiceField, Choices, PathField};
use crate::figures::user_format;
use crate::layout::{Frame, ROW_HEIGHT, SECTION_GAP};
use crate::naming;
use crate::password_window;
use crate::placement::Memory;
use crate::registry;
use crate::strings::Text;
use crate::task_window::{self, Form, Tasks};
use crate::top_window::{self, Blueprint, Kind};

const ID_BROWSE: u16 = 100;
const ID_THREADS: u16 = 101;
const ID_EXISTING: u16 = 102;
/// The registry value that keeps what becomes of existing files.
const EXISTING_VALUE: &str = "ExistingFiles";

/// The window opened, or why there is none: the user may give up the password of an
/// encrypted archive.
type Opened = Result<HWND, Box<dyn Error>>;

/// Where each archive goes, given the destination in the window.
type Placement = fn(&Path, &[PathBuf]) -> Vec<(PathBuf, PathBuf)>;

/// Opens the window for extracting `archives`, suggesting where to.
pub fn open(archives: Vec<PathBuf>) -> Opened {
	let destination = naming::suggested_destination(&archives);
	open_whole(&destination, archives, naming::extraction_targets)
}

/// Opens the window for extracting the selected files of the archive at `path`.
pub fn open_selection(
	path: &Path,
	archive: Arc<Archive>,
	selection: Selection,
) -> windows::core::Result<HWND> {
	let destination = naming::suggested_destination(&[path.to_owned()]);
	open_for(&destination, ArchivePart::new(path, archive, selection))
}

/// Extracts every archive straight into `folder` without asking, in the window
/// that shows how.
pub fn extract_here(folder: &Path, archives: Vec<PathBuf>) -> Opened {
	let window = open_whole(folder, archives, naming::shared_targets)?;
	Ok(task_window::confirmed(window)?)
}

/// Extracts each archive into a folder named after it in `folder` without
/// asking, in the window that shows how.
pub fn extract_into_folders(folder: &Path, archives: Vec<PathBuf>) -> Opened {
	let destination = naming::named_destination(folder, &archives);
	let window = open_whole(&destination, archives, naming::extraction_targets)?;
	Ok(task_window::confirmed(window)?)
}

/// Opens the window for extracting whole archives, placed as `placement` says. An
/// archive that is the only one goes straight into the destination, and is opened
/// once for both the memory and the extraction.
fn open_whole(destination: &Path, archives: Vec<PathBuf>, placement: Placement) -> Opened {
	if let [path] = archives.as_slice()
		&& let Some((archive, _)) = unlocked(path, None)?
	{
		let selection = archive.select_all();
		let whole = ArchivePart::new(path, Arc::new(archive), selection);
		return Ok(open_for(destination, whole)?);
	}
	let whole = WholeArchives::new(archives, placement)?;
	Ok(open_for(destination, whole)?)
}

/// Opens an archive, asking for its password if it takes another than `known`; tells
/// the password it took. `None` for an archive that does not open, which its task
/// reports.
fn unlocked(
	path: &Path,
	known: Option<Password>,
) -> Result<Option<(Archive, Option<Password>)>, paka::Error> {
	let open = |password: Option<&Password>| Archive::open_with(path, password);
	match password_window::unlock(None, path, known, open) {
		Err(paka::Error::Cancelled) => Err(paka::Error::Cancelled),
		Err(error) => {
			let path = path.display();
			debug_log::write(&format!("cannot open {path} to extract it: {error}"));
			Ok(None)
		}
		opened => opened.map(Some),
	}
}

fn open_for(
	destination: &Path,
	extraction: impl Extraction + 'static,
) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaExtractWindow"),
		title: &top_window::task_title(Text::ExtractTitle),
		width: task_window::WIDTH,
		height: task_window::HEIGHT,
		minimum_width: task_window::WIDTH,
		minimum_height: task_window::HEIGHT,
		kind: Kind::Main(Memory::Size),
	};
	task_window::open(&blueprint, |window| {
		let form = ExtractForm {
			window,
			destination: PathField::new(window, Text::DestinationLabel, destination, ID_BROWSE),
			threads: ChoiceField::new(window, Text::Threads, Choices::threads(), ID_THREADS),
			existing: ChoiceField::new(
				window,
				Text::ExistingFilesLabel,
				existing_choices(),
				ID_EXISTING,
			),
			memory: Control::muted_label(window, ""),
			extraction,
		};
		form.show_memory();
		form
	})
}

/// What a window extracts.
trait Extraction {
	/// The archives the window extracts from, shown in its list of files.
	fn plan(&self) -> Vec<PathBuf>;
	/// The tasks that extract it as the options say, into their destination.
	fn tasks(&self, options: ExtractOptions) -> Tasks;
	/// The memory extracting it on `threads` takes at most, if it can be told.
	fn memory(&self, threads: usize) -> Option<u64>;
}

/// Whole archives, each placed as `placement` says.
struct WholeArchives {
	archives: Vec<PathBuf>,
	/// The password of each archive that takes one.
	passwords: Vec<Option<Password>>,
	placement: Placement,
	/// The memory extracting each archive that opens takes; they are extracted one
	/// after another.
	memories: Vec<ExtractMemory>,
}

impl WholeArchives {
	/// Asks for the passwords of the encrypted archives; one that opens several is
	/// asked for once.
	fn new(archives: Vec<PathBuf>, placement: Placement) -> Result<Self, paka::Error> {
		let mut passwords: Vec<Option<Password>> = Vec::with_capacity(archives.len());
		let mut memories = Vec::new();
		for path in &archives {
			let last = passwords.iter().rev().flatten().next().cloned();
			let opened = unlocked(path, last)?;
			let (archive, password) = opened.unzip();
			memories.extend(archive.map(|archive| archive.extract_memory(&archive.select_all())));
			passwords.push(password.flatten());
		}
		Ok(WholeArchives {
			archives,
			passwords,
			placement,
			memories,
		})
	}
}

impl Extraction for WholeArchives {
	fn plan(&self) -> Vec<PathBuf> {
		self.archives.clone()
	}

	fn tasks(&self, options: ExtractOptions) -> Tasks {
		let targets = (self.placement)(&options.destination, &self.archives);
		let targets = targets.into_iter().zip(self.passwords.clone());
		let tasks = targets.map(move |((archive, destination), password)| {
			let archive = Arc::new(Archive::open_with(&archive, password.as_ref())?);
			let selection = archive.select_all();
			let options = ExtractOptions {
				destination,
				..options.clone()
			};
			let task: Arc<dyn Task> = Arc::new(ExtractTask::new(archive, selection, options));
			Ok(task)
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

impl ArchivePart {
	fn new(path: &Path, archive: Arc<Archive>, selection: Selection) -> Self {
		ArchivePart {
			path: path.to_owned(),
			memory: archive.extract_memory(&selection),
			archive,
			selection,
		}
	}
}

impl Extraction for ArchivePart {
	fn plan(&self) -> Vec<PathBuf> {
		vec![self.path.clone()]
	}

	fn tasks(&self, options: ExtractOptions) -> Tasks {
		let task: Arc<dyn Task> = Arc::new(ExtractTask::new(
			Arc::clone(&self.archive),
			self.selection.clone(),
			options,
		));
		Box::new(iter::once(Ok(task)))
	}

	fn memory(&self, threads: usize) -> Option<u64> {
		Some(self.memory.bytes(threads))
	}
}

/// Skipping and replacing existing files, with the one picked last picked.
fn existing_choices() -> Choices<ExistingFiles> {
	Choices {
		values: vec![ExistingFiles::Skip, ExistingFiles::Replace],
		name: |existing| match existing {
			ExistingFiles::Skip => Text::SkipExisting.load(),
			ExistingFiles::Replace => Text::ReplaceExisting.load(),
		},
		picked: remembered_existing(),
	}
}

/// What the user picked last to become of existing files; skipping them before
/// anything was picked.
fn remembered_existing() -> ExistingFiles {
	let remembered = registry::text(EXISTING_VALUE).unwrap_or_else(|error| {
		debug_log::write(&format!(
			"cannot read the choice for existing files: {error}"
		));
		None
	});
	remembered
		.and_then(|text| text.parse().ok())
		.unwrap_or_default()
}

struct ExtractForm<E> {
	window: HWND,
	destination: PathField,
	threads: ChoiceField<usize>,
	existing: ChoiceField<ExistingFiles>,
	/// The memory extracting on the threads picked takes.
	memory: Control,
	extraction: E,
}

impl<E: Extraction> ExtractForm<E> {
	fn show_memory(&self) {
		let memory = self.extraction.memory(self.threads.value());
		let text = memory.map(|bytes| {
			let bytes = user_format().bytes(bytes);
			Text::MemoryValue.format(&[&bytes])
		});
		self.memory.set_text(&text.unwrap_or_default());
	}
}

impl<E: Extraction> Form for ExtractForm<E> {
	fn set_fonts(&self, fonts: &Fonts) {
		self.destination.set_fonts(fonts);
		self.threads.set_fonts(fonts);
		self.existing.set_fonts(fonts);
		self.memory.set_font(fonts.text);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.destination.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
		self.existing.set_enabled(is_enabled);
	}

	/// From the top: where to extract, then a row of how: the threads with their
	/// priority, the memory they take, and at the right what becomes of existing
	/// files.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32 {
		let [row, section_gap] = [ROW_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		let lists_x = frame.left
			+ self
				.destination
				.label_width(frame)
				.max(self.threads.label_width(frame));
		self.destination.place(frame, lists_x, frame.top);
		let options_top = frame.top + row + section_gap;
		let x = self.threads.place_list_at(frame, lists_x, options_top);
		let existing_x = frame.right - self.existing.width(frame);
		self.existing.place(frame, existing_x, options_top);
		let x = priority.place(frame, x, options_top);
		self.memory
			.place(frame.label_in_row(x, options_top, existing_x - section_gap - x));
		options_top + row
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

	fn plan(&self) -> Vec<PathBuf> {
		self.extraction.plan()
	}

	fn tasks(&self) -> Result<Tasks, Box<dyn Error>> {
		Ok(self.extraction.tasks(ExtractOptions {
			destination: self.destination.path(),
			threads: self.threads.value(),
			existing: self.existing.value(),
		}))
	}

	fn remember_choices(&self) {
		let existing = self.existing.value().to_string();
		if let Err(error) = registry::set_text(EXISTING_VALUE, &existing) {
			debug_log::write(&format!(
				"cannot keep the choice for existing files: {error}"
			));
		}
	}
}

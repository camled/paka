//! The window "Add to archive": packs files and folders into an archive the
//! user names.

use std::cell::RefCell;
use std::error::Error;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{CodecSetting, FixedCompression, PackOptions, PackTask, Task};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{BN_CLICKED, CBN_SELCHANGE};
use windows::core::w;

use crate::controls::{Control, Fonts};
use crate::dialogs::{self, Handled};
use crate::fields::{CheckBoxField, ChoiceField, Choices, PathField};
use crate::layout::{FIELD_HEIGHT, Frame, SECTION_GAP};
use crate::naming;
use crate::preset::{Compression, Preset};
use crate::strings::Text;
use crate::table::Row;
use crate::task_window::{self, Form, Tasks, path_rows};
use crate::top_window::Blueprint;

const ID_BROWSE: u16 = 100;
const ID_ADD_FILES: u16 = 101;
const ID_ADD_FOLDER: u16 = 102;
const ID_LONG_DISTANCE: u16 = 103;
const ID_PRESET: u16 = 104;
const ID_LEVEL: u16 = 105;
const ID_BLOCK_SIZE: u16 = 106;
const ID_THREADS: u16 = 107;
// Size at the design resolution.
const WIDTH: i32 = 560;
const HEIGHT: i32 = 460;
const MINIMUM_WIDTH: i32 = 500;
const MINIMUM_HEIGHT: i32 = 360;
/// The compression levels to pick from, from fastest to strongest; those of the
/// presets among them.
const LEVELS: [i32; 6] = [1, 3, 5, 9, 15, 19];
/// The block sizes to pick from, in bytes; those of the presets among them.
const BLOCK_SIZES: [u32; 5] = [1 << 20, 4 << 20, 16 << 20, 64 << 20, 256 << 20];
const MEBIBYTE: u32 = 1 << 20;

/// Opens the window for packing `sources`, suggesting an archive in `folder`.
pub fn open(folder: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let archive = naming::archive_suggestion(folder, &sources);
	open_for(&archive, Some(archive.clone()), sources)
}

/// Opens the window with nothing to pack yet.
pub fn open_empty() -> windows::core::Result<HWND> {
	open_for(Path::new(""), Some(PathBuf::new()), Vec::new())
}

/// Opens the window for adding `sources` to an existing archive.
pub fn add_to(archive: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	open_for(archive, None, sources)
}

/// Packs `sources` into `archive` without asking, in the window that shows how.
pub fn pack_into(archive: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	task_window::confirmed(open_for(archive, None, sources)?)
}

/// Opens the window for packing `sources` into `archive`, which is `suggestion`
/// when the window suggested it.
fn open_for(
	archive: &Path,
	suggestion: Option<PathBuf>,
	sources: Vec<PathBuf>,
) -> windows::core::Result<HWND> {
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
		preset: ChoiceField::new(window, Text::Preset, preset_choices(), ID_PRESET),
		level: ChoiceField::new(window, Text::Level, level_choices(), ID_LEVEL),
		block_size: ChoiceField::new(window, Text::BlockSize, block_choices(), ID_BLOCK_SIZE),
		long_distance: long_distance_box(window),
		threads: ChoiceField::new(window, Text::Threads, Choices::threads(), ID_THREADS),
		add_files: Control::button(window, &Text::AddFiles.load(), ID_ADD_FILES),
		add_folder: Control::button(window, &Text::AddFolder.load(), ID_ADD_FOLDER),
		sources: RefCell::new(sources),
		suggestion: RefCell::new(suggestion),
	})
}

/// The presets, the normal one picked.
fn preset_choices() -> Choices<Preset> {
	Choices {
		values: Preset::ALL.to_vec(),
		name: Preset::name,
		picked: Preset::Normal,
	}
}

fn level_choices() -> Choices<i32> {
	Choices {
		values: LEVELS.to_vec(),
		name: |level| level.to_string(),
		picked: Compression::NORMAL.level,
	}
}

/// The block sizes, in megabytes.
fn block_choices() -> Choices<u32> {
	Choices {
		values: BLOCK_SIZES.to_vec(),
		name: |size| format!("{} MB", size / MEBIBYTE),
		picked: Compression::NORMAL.block_size,
	}
}

fn long_distance_box(window: HWND) -> CheckBoxField {
	let check_box = CheckBoxField::new(
		window,
		Text::LongDistance,
		Text::LongDistanceTip,
		ID_LONG_DISTANCE,
	);
	check_box.set_checked(Compression::NORMAL.long_distance);
	check_box
}

struct AddForm {
	window: HWND,
	archive: PathField,
	/// Sets the level, the block size and the long distance matching, and shows
	/// which preset they make.
	preset: ChoiceField<Preset>,
	level: ChoiceField<i32>,
	block_size: ChoiceField<u32>,
	long_distance: CheckBoxField,
	threads: ChoiceField<usize>,
	add_files: Control,
	add_folder: Control,
	sources: RefCell<Vec<PathBuf>>,
	/// The archive the window suggested last; replaced by a new suggestion
	/// until the user names another archive. `None` for an archive named before
	/// the window opened.
	suggestion: RefCell<Option<PathBuf>>,
}

impl AddForm {
	fn add_sources(&self, paths: impl IntoIterator<Item = PathBuf>) {
		self.sources.borrow_mut().extend(paths);
		let sources = self.sources.borrow();
		let Some(folder) = sources.first().and_then(|first| first.parent()) else {
			return;
		};
		if self.suggestion.borrow().as_ref() == Some(&self.archive.path()) {
			let suggestion = naming::archive_suggestion(folder, &sources);
			self.archive.set_path(&suggestion);
			self.suggestion.replace(Some(suggestion));
		}
	}

	/// Shows the settings of the preset picked; the custom one changes nothing.
	fn apply_preset(&self) {
		let Some(compression) = self.preset.value().compression() else {
			return;
		};
		self.level.set_value(compression.level);
		self.block_size.set_value(compression.block_size);
		self.long_distance.set_checked(compression.long_distance);
	}

	/// Picks the preset the settings shown make.
	fn show_preset(&self) {
		self.preset.set_value(Preset::of(self.compression()));
	}

	fn compression(&self) -> Compression {
		Compression {
			level: self.level.value(),
			block_size: self.block_size.value(),
			long_distance: self.long_distance.is_checked(),
		}
	}
}

impl Form for AddForm {
	fn set_fonts(&self, fonts: &Fonts) {
		self.archive.set_fonts(fonts);
		self.preset.set_fonts(fonts);
		self.level.set_fonts(fonts);
		self.block_size.set_fonts(fonts);
		self.long_distance.set_fonts(fonts);
		self.threads.set_fonts(fonts);
		self.add_files.set_font(fonts.text);
		self.add_folder.set_font(fonts.text);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.archive.set_enabled(is_enabled);
		self.preset.set_enabled(is_enabled);
		self.level.set_enabled(is_enabled);
		self.block_size.set_enabled(is_enabled);
		self.long_distance.set_enabled(is_enabled);
		self.threads.set_enabled(is_enabled);
		self.add_files.set_enabled(is_enabled);
		self.add_folder.set_enabled(is_enabled);
	}

	/// From the top: the archive; a row of how to compress it; a row of how to
	/// run, with the buttons that add to the list of what to pack at its right.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32 {
		let [field, section_gap] = [FIELD_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		self.archive.place(frame, frame.top);
		let compression_top = frame.top + field + section_gap;
		let x = self.preset.place(frame, frame.left, compression_top);
		let x = self.level.place(frame, x, compression_top);
		let x = self.block_size.place(frame, x, compression_top);
		self.long_distance
			.place(frame, x, frame.below_label(compression_top));
		let running_top = compression_top + field + section_gap;
		let x = self.threads.place(frame, frame.left, running_top);
		let buttons_top = frame.below_label(running_top);
		priority.place(frame, x, buttons_top);
		frame.buttons_at_right(buttons_top, &[self.add_files, self.add_folder]);
		running_top + field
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
			(ID_PRESET, CBN_SELCHANGE) => self.apply_preset(),
			(ID_LEVEL | ID_BLOCK_SIZE, CBN_SELCHANGE) | (ID_LONG_DISTANCE, BN_CLICKED) => {
				self.show_preset()
			}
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
		let Compression {
			level,
			block_size,
			long_distance,
		} = self.compression();
		let options = PackOptions {
			compression: paka::Compression::Fixed(FixedCompression {
				codec: CodecSetting::Zstd {
					level,
					long: long_distance,
				},
				block_size,
			}),
			threads: self.threads.value(),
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

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_lists_offer_the_settings_of_every_preset() {
		for compression in Preset::ALL.into_iter().filter_map(Preset::compression) {
			assert!(LEVELS.contains(&compression.level));
			assert!(BLOCK_SIZES.contains(&compression.block_size));
		}
	}

	#[test]
	fn the_lists_offer_only_settings_packing_accepts() {
		assert!(LEVELS.iter().all(|level| paka::ZSTD_LEVELS.contains(level)));
		assert!(
			BLOCK_SIZES
				.iter()
				.all(|size| paka::BLOCK_SIZES.contains(size))
		);
	}
}

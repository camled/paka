//! The window "Add to archive": packs files and folders into an archive the
//! user names.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{
	AutoCompression, CodecSetting, Compression, FixedCompression, Lzma2Level, PackMemory,
	PackOptions, PackTask, Task,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{BN_CLICKED, CBN_SELCHANGE};
use windows::core::w;

use crate::compression_choice::CompressionChoice;
use crate::controls::{Control, Fonts};
use crate::debug_log;
use crate::dialogs::{self, Handled};
use crate::fields::{CheckBoxField, ChoiceField, Choices, PathField};
use crate::figures::NumberFormat;
use crate::layout::{FIELD_HEIGHT, Frame, SECTION_GAP};
use crate::naming;
use crate::preset::{self, CUSTOM, Preset};
use crate::strings::Text;
use crate::table::Row;
use crate::task_window::{self, Form, Tasks, path_rows};
use crate::top_window::{self, Blueprint};

const ID_BROWSE: u16 = 100;
const ID_ADD_FILES: u16 = 101;
const ID_ADD_FOLDER: u16 = 102;
const ID_LONG_DISTANCE: u16 = 103;
const ID_PRESET: u16 = 104;
const ID_CODEC: u16 = 105;
const ID_BLOCK_SIZE: u16 = 106;
const ID_THREADS: u16 = 107;
// Height at the design resolution.
const HEIGHT: i32 = 662;
const MINIMUM_HEIGHT: i32 = 435;
/// The levels of Zstandard to pick from, from fastest to strongest; that of the
/// custom preset among them.
const ZSTD_LEVELS: [i32; 6] = [1, 3, 5, 9, 15, 19];
/// The block sizes to pick from, in bytes; that of the custom preset among them.
const BLOCK_SIZES: [u32; 5] = [1 << 20, 4 << 20, 16 << 20, 64 << 20, 256 << 20];
const MEBIBYTE: u32 = 1 << 20;
/// What the window offers before the user picks anything: the normal preset, and
/// the settings of the custom one.
const FIRST_CHOICE: CompressionChoice = CompressionChoice {
	preset: Preset::Normal,
	codec: without_long_distance(CUSTOM.codec),
	block_size: CUSTOM.block_size,
	long_distance: matches!(CUSTOM.codec, CodecSetting::Zstd { long: true, .. }),
};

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
		title: &top_window::task_title(Text::AddTitle),
		width: task_window::WIDTH,
		height: HEIGHT,
		minimum_width: task_window::WIDTH,
		minimum_height: MINIMUM_HEIGHT,
	};
	let choice = remembered_choice();
	task_window::open(&blueprint, |window| {
		let preset_choices = preset_choices().picking(choice.preset);
		let codec_choices = codec_choices().picking(choice.codec);
		let block_choices = block_choices().picking(choice.block_size);
		let form = AddForm {
			window,
			archive: PathField::new(window, Text::ArchiveLabel, archive, ID_BROWSE),
			preset: ChoiceField::new(window, Text::Preset, preset_choices, ID_PRESET),
			codec: ChoiceField::new(window, Text::Codec, codec_choices, ID_CODEC),
			block_size: ChoiceField::new(window, Text::BlockSize, block_choices, ID_BLOCK_SIZE),
			long_distance: CheckBoxField::new(
				window,
				Text::LongDistance,
				Text::LongDistanceTip,
				ID_LONG_DISTANCE,
			),
			wants_long_distance: Cell::new(choice.long_distance),
			threads: ChoiceField::new(window, Text::Threads, Choices::threads(), ID_THREADS),
			memory: Control::muted_label(window, ""),
			add_files: Control::button(window, &Text::AddFiles.load(), ID_ADD_FILES),
			add_folder: Control::button(window, &Text::AddFolder.load(), ID_ADD_FOLDER),
			sources: RefCell::new(sources),
			suggestion: RefCell::new(suggestion),
		};
		form.enable_fixed_settings(true);
		form.show_long_distance();
		form.show_memory();
		form
	})
}

/// What the user picked last, or the first choice before anything was picked.
fn remembered_choice() -> CompressionChoice {
	let remembered = CompressionChoice::remembered().unwrap_or_else(|error| {
		debug_log::write(&format!("cannot read the compression picked last: {error}"));
		None
	});
	remembered.unwrap_or(FIRST_CHOICE)
}

/// The presets, that of the first choice picked.
fn preset_choices() -> Choices<Preset> {
	Choices {
		values: Preset::ALL.to_vec(),
		name: Preset::name,
		picked: FIRST_CHOICE.preset,
	}
}

/// The settings of the codecs, from the fastest Zstandard to the strongest LZMA2;
/// long distance matching is picked apart.
fn codec_choices() -> Choices<CodecSetting> {
	let zstd = ZSTD_LEVELS.map(|level| CodecSetting::Zstd { level, long: false });
	let lzma2 = Lzma2Level::ALL.map(CodecSetting::Lzma2);
	Choices {
		values: [&zstd[..], &lzma2].concat(),
		name: preset::setting_name,
		picked: FIRST_CHOICE.codec,
	}
}

/// The setting as the list of codecs offers it.
const fn without_long_distance(setting: CodecSetting) -> CodecSetting {
	match setting {
		CodecSetting::Zstd { level, .. } => CodecSetting::Zstd { level, long: false },
		lzma2 => lzma2,
	}
}

/// The block sizes, in megabytes.
fn block_choices() -> Choices<u32> {
	Choices {
		values: BLOCK_SIZES.to_vec(),
		name: |size| format!("{} MB", size / MEBIBYTE),
		picked: FIRST_CHOICE.block_size,
	}
}

struct AddForm {
	window: HWND,
	archive: PathField,
	/// What the setting of each block is chosen for, or that the user chooses one
	/// for every block below.
	preset: ChoiceField<Preset>,
	codec: ChoiceField<CodecSetting>,
	block_size: ChoiceField<u32>,
	long_distance: CheckBoxField,
	/// Whether the user wants long distance matching for Zstandard; the check box
	/// shows it only while Zstandard is picked.
	wants_long_distance: Cell<bool>,
	threads: ChoiceField<usize>,
	/// The memory packing with the settings picked takes.
	memory: Control,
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

	/// Lets the user change the settings of every block only with the custom
	/// preset picked, and long distance matching only for Zstandard; nothing while
	/// the form is disabled.
	fn enable_fixed_settings(&self, is_form_enabled: bool) {
		let is_custom = is_form_enabled && self.preset.value() == Preset::Custom;
		self.codec.set_enabled(is_custom);
		self.block_size.set_enabled(is_custom);
		self.long_distance
			.set_enabled(is_custom && self.is_zstd_picked());
	}

	/// Checks long distance matching only for Zstandard, and if the user wants it.
	fn show_long_distance(&self) {
		self.long_distance
			.set_checked(self.wants_long_distance.get() && self.is_zstd_picked());
	}

	fn is_zstd_picked(&self) -> bool {
		matches!(self.codec.value(), CodecSetting::Zstd { .. })
	}

	fn show_memory(&self) {
		let threads = self.threads.value();
		let options = PackOptions {
			compression: self.compression(),
			threads,
		};
		let text = match options.memory() {
			Ok(memory) => memory_text(&memory, threads),
			Err(error) => {
				debug_log::write(&format!("cannot tell the memory packing takes: {error}"));
				String::new()
			}
		};
		self.memory.set_text(&text);
	}

	fn choice(&self) -> CompressionChoice {
		CompressionChoice {
			preset: self.preset.value(),
			codec: self.codec.value(),
			block_size: self.block_size.value(),
			long_distance: self.wants_long_distance.get(),
		}
	}

	fn compression(&self) -> Compression {
		match self.preset.value().preference() {
			Some(preference) => Compression::Auto(AutoCompression {
				preference,
				min_speed: None,
			}),
			None => Compression::Fixed(FixedCompression {
				codec: self.codec_setting(),
				block_size: self.block_size.value(),
			}),
		}
	}

	/// The setting of the codec picked, with long distance matching if it is
	/// checked for Zstandard.
	fn codec_setting(&self) -> CodecSetting {
		match self.codec.value() {
			CodecSetting::Zstd { level, .. } => CodecSetting::Zstd {
				level,
				long: self.long_distance.is_checked(),
			},
			lzma2 => lzma2,
		}
	}
}

impl Form for AddForm {
	fn set_fonts(&self, fonts: &Fonts) {
		self.archive.set_fonts(fonts);
		self.preset.set_fonts(fonts);
		self.codec.set_fonts(fonts);
		self.block_size.set_fonts(fonts);
		self.long_distance.set_fonts(fonts);
		self.threads.set_fonts(fonts);
		self.memory.set_font(fonts.text);
		self.add_files.set_font(fonts.text);
		self.add_folder.set_font(fonts.text);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.archive.set_enabled(is_enabled);
		self.preset.set_enabled(is_enabled);
		self.enable_fixed_settings(is_enabled);
		self.threads.set_enabled(is_enabled);
		self.add_files.set_enabled(is_enabled);
		self.add_folder.set_enabled(is_enabled);
	}

	/// From the top: the archive; a row of how to compress it; a row of how to
	/// run, with the memory that takes above, and the buttons that add to the list
	/// of what to pack at its right.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32 {
		let [field, section_gap] = [FIELD_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		self.archive.place(frame, frame.top);
		let compression_top = frame.top + field + section_gap;
		let x = self.preset.place(frame, frame.left, compression_top);
		let x = self.codec.place(frame, x, compression_top);
		let x = self.block_size.place(frame, x, compression_top);
		self.long_distance
			.place(frame, x, frame.below_label(compression_top));
		let running_top = compression_top + field + section_gap;
		let x = self.threads.place(frame, frame.left, running_top);
		self.memory
			.place(frame.label(x, running_top, frame.right - x));
		let buttons_top = frame.below_label(running_top);
		priority.place(frame, x, buttons_top);
		frame.buttons_at_right(buttons_top, &[self.add_files, self.add_folder]);
		running_top + field
	}

	fn action(&self) -> Text {
		Text::Pack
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
			(ID_LONG_DISTANCE, BN_CLICKED) => {
				self.wants_long_distance
					.set(self.long_distance.is_checked());
				self.show_memory();
			}
			(ID_PRESET, CBN_SELCHANGE) => {
				self.enable_fixed_settings(true);
				self.show_memory();
			}
			(ID_CODEC, CBN_SELCHANGE) => {
				self.enable_fixed_settings(true);
				self.show_long_distance();
				self.show_memory();
			}
			(ID_BLOCK_SIZE | ID_THREADS, CBN_SELCHANGE) => self.show_memory(),
			_ => {}
		}
		Ok(())
	}

	fn plan(&self) -> Vec<Row> {
		path_rows(&self.sources.borrow())
	}

	fn remember_choices(&self) {
		if let Err(error) = self.choice().remember() {
			debug_log::write(&format!("cannot keep the compression picked: {error}"));
		}
	}

	fn tasks(&self) -> Result<Tasks, Box<dyn Error>> {
		let sources = self.sources.borrow().clone();
		if sources.is_empty() {
			return Err(Text::NothingToPack.load().into());
		}
		let options = PackOptions {
			compression: self.compression(),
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

/// The memory packing takes, and what it leaves out of the `threads` picked and
/// of the settings so as to fit in the memory.
fn memory_text(memory: &PackMemory, threads: usize) -> String {
	let format = NumberFormat::user();
	let mut parts = vec![Text::MemoryValue.format(&[&format.bytes(memory.bytes)])];
	if memory.threads < threads {
		let [fitting, picked] = [memory.threads, threads].map(|count| format.count(count as u64));
		parts.push(Text::ThreadsFitValue.format(&[&fitting, &picked]));
	}
	if !memory.left_out.is_empty() {
		let names: Vec<String> = memory
			.left_out
			.iter()
			.map(|&setting| preset::setting_name(setting))
			.collect();
		parts.push(Text::LeftOutValue.format(&[&names.join(", ")]));
	}
	parts.join(", ")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_lists_offer_the_first_choice() {
		assert!(codec_choices().values.contains(&FIRST_CHOICE.codec));
		assert!(BLOCK_SIZES.contains(&FIRST_CHOICE.block_size));
	}

	#[test]
	fn the_lists_offer_only_settings_packing_accepts() {
		assert!(
			ZSTD_LEVELS
				.iter()
				.all(|level| paka::ZSTD_LEVELS.contains(level))
		);
		assert!(
			BLOCK_SIZES
				.iter()
				.all(|size| paka::BLOCK_SIZES.contains(size))
		);
	}
}

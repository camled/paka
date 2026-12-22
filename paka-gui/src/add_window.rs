//! The window "Add to archive": packs files and folders into an archive the
//! user names.

use std::cell::RefCell;
use std::error::Error;
use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{
	Archive, CodecSetting, Compression, FixedCompression, Lzma2Level, PackMemory, PackOptions,
	PackTask, Password, Preference, Task,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{BN_CLICKED, CBN_SELCHANGE};
use windows::core::w;

use crate::compression_choice::CompressionChoice;
use crate::controls::{Control, Fonts};
use crate::debug_log;
use crate::dialogs::{self, Handled};
use crate::fields::{CheckBoxField, ChoiceField, Choices, PasswordField, PathField};
use crate::figures::user_format;
use crate::layout::{Frame, ROW_HEIGHT, SECTION_GAP};
use crate::naming;
use crate::password_window;
use crate::placement::Memory;
use crate::preset::{self, CUSTOM, Preset};
use crate::strings::Text;
use crate::task_window::{self, Form, Tasks};
use crate::top_window::{self, Blueprint, Kind};

const ID_BROWSE: u16 = 100;
const ID_ADD_FILES: u16 = 101;
const ID_ADD_FOLDER: u16 = 102;
const ID_PRESET: u16 = 104;
const ID_CODEC: u16 = 105;
const ID_BLOCK_SIZE: u16 = 106;
const ID_THREADS: u16 = 107;
/// The levels of Zstandard to pick from, from fastest to strongest; that of the
/// custom preset among them.
const ZSTD_LEVELS: [i32; 6] = [1, 3, 5, 9, 15, 19];
/// The block sizes to pick from, in bytes; that of the custom preset among them.
const BLOCK_SIZES: [u32; 5] = [1 << 20, 4 << 20, 16 << 20, 64 << 20, 256 << 20];
const MEBIBYTE: u32 = 1 << 20;
/// What the window offers before the user picks anything: adaptive level 3,
/// and the settings of the custom preset.
const FIRST_CHOICE: CompressionChoice = CompressionChoice {
	preset: Preset::Adaptive(Preference::NORMAL),
	codec: CUSTOM.codec,
	block_size: CUSTOM.block_size,
};

/// Opens the window for packing `sources`, suggesting an archive in `folder`.
pub fn open(folder: &Path, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let archive = naming::archive_suggestion(folder, &sources);
	open_for(Target::Suggested(archive), sources)
}

/// Opens the window with nothing to pack yet.
pub fn open_empty() -> windows::core::Result<HWND> {
	open_for(Target::Suggested(PathBuf::new()), Vec::new())
}

/// Opens the window for adding `sources` to an existing archive, whose password is
/// given if it is known.
pub fn add_to(
	archive: PathBuf,
	password: Option<Password>,
	sources: Vec<PathBuf>,
) -> windows::core::Result<HWND> {
	open_for(Target::Existing { archive, password }, sources)
}

/// Packs `sources` into `archive` without asking, in the window that shows how.
pub fn pack_into(archive: PathBuf, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	task_window::confirmed(add_to(archive, None, sources)?)
}

/// The archive the window opens with.
enum Target {
	/// Suggested by the window; replaced by a new suggestion until the user names
	/// another.
	Suggested(PathBuf),
	/// Named before the window opened, with its password if it is known.
	Existing {
		archive: PathBuf,
		password: Option<Password>,
	},
}

impl Target {
	fn archive(&self) -> &Path {
		match self {
			Target::Suggested(archive) | Target::Existing { archive, .. } => archive,
		}
	}

	/// The password of the archive at `path`, if it is this one and it is known.
	fn password_of(&self, path: &Path) -> Option<Password> {
		match self {
			Target::Existing { archive, password } if archive == path => password.clone(),
			_ => None,
		}
	}
}

/// Opens the window for packing `sources` into the target.
fn open_for(target: Target, sources: Vec<PathBuf>) -> windows::core::Result<HWND> {
	let blueprint = Blueprint {
		class: w!("PakaAddWindow"),
		title: &top_window::task_title(Text::AddTitle),
		width: task_window::WIDTH,
		height: task_window::HEIGHT,
		minimum_width: task_window::WIDTH,
		minimum_height: task_window::HEIGHT,
		kind: Kind::Main(Memory::Size),
	};
	let choice = remembered_choice();
	task_window::open(&blueprint, |window| {
		let preset_choices = preset_choices().picking(choice.preset);
		let codec_choices = codec_choices().picking(choice.codec);
		let block_choices = block_choices().picking(choice.block_size);
		let form = AddForm {
			window,
			archive: PathField::new(window, Text::ArchiveLabel, target.archive(), ID_BROWSE),
			preset: ChoiceField::new(window, Text::Preset, preset_choices, ID_PRESET),
			codec: ChoiceField::new(window, Text::Codec, codec_choices, ID_CODEC),
			block_size: ChoiceField::new(window, Text::BlockSize, block_choices, ID_BLOCK_SIZE),
			threads: ChoiceField::new(window, Text::Threads, Choices::threads(), ID_THREADS),
			memory: Control::muted_label(window, ""),
			password: PasswordField::new(window, Text::Password),
			repeated_password: PasswordField::new(window, Text::RepeatPassword),
			add_files: Control::button(window, &Text::AddFiles.load(), ID_ADD_FILES),
			add_folder: Control::button(window, &Text::AddFolder.load(), ID_ADD_FOLDER),
			sources: RefCell::new(sources),
			target: RefCell::new(target),
		};
		form.enable_fixed_settings(true);
		form.show_fixed_settings();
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
		values: Preset::all().collect(),
		name: Preset::name,
		picked: FIRST_CHOICE.preset,
	}
}

/// The settings of the codecs, from the fastest Zstandard to the strongest LZMA2.
fn codec_choices() -> Choices<CodecSetting> {
	let zstd = ZSTD_LEVELS.map(|level| CodecSetting::Zstd { level });
	let lzma2 = Lzma2Level::ALL.map(CodecSetting::Lzma2);
	Choices {
		values: [&zstd[..], &lzma2].concat(),
		name: preset::setting_name,
		picked: FIRST_CHOICE.codec,
	}
}

/// The block sizes, in megabytes.
fn block_choices() -> Choices<u32> {
	Choices {
		values: BLOCK_SIZES.to_vec(),
		name: block_size_name,
		picked: FIRST_CHOICE.block_size,
	}
}

fn block_size_name(size: u32) -> String {
	format!("{} MB", size / MEBIBYTE)
}

struct AddForm {
	window: HWND,
	archive: PathField,
	/// What the setting of each block is chosen for, or that the user chooses one
	/// for every block below.
	preset: ChoiceField<Preset>,
	codec: ChoiceField<CodecSetting>,
	block_size: ChoiceField<u32>,
	threads: ChoiceField<usize>,
	/// The memory packing with the settings picked takes.
	memory: Control,
	/// Encrypts a new archive, if one is typed, or opens an encrypted one to add to.
	password: PasswordField,
	repeated_password: PasswordField,
	add_files: Control,
	add_folder: Control,
	sources: RefCell<Vec<PathBuf>>,
	target: RefCell<Target>,
}

impl AddForm {
	fn add_sources(&self, paths: impl IntoIterator<Item = PathBuf>) {
		self.sources.borrow_mut().extend(paths);
		let sources = self.sources.borrow();
		let Some(folder) = sources.first().and_then(|first| first.parent()) else {
			return;
		};
		let is_suggested = matches!(
			&*self.target.borrow(),
			Target::Suggested(suggestion) if *suggestion == self.archive.path()
		);
		if is_suggested {
			let suggestion = naming::archive_suggestion(folder, &sources);
			self.archive.set_path(&suggestion);
			self.target.replace(Target::Suggested(suggestion));
		}
	}

	/// Lets the user change the settings of every block only with the custom
	/// preset picked; nothing while the form is disabled.
	fn enable_fixed_settings(&self, is_form_enabled: bool) {
		let is_custom = is_form_enabled && self.preset.value() == Preset::Custom;
		self.codec.set_enabled(is_custom);
		self.block_size.set_enabled(is_custom);
	}

	/// Shows the settings of every block: the user's with the custom preset picked,
	/// those of a fixed level with it, and "Auto" with an adaptive one, for which
	/// Paka chooses them block by block.
	fn show_fixed_settings(&self) {
		let (codec, block_size) = match self.preset.value().compression() {
			None => {
				self.codec.show_value();
				self.block_size.show_value();
				return;
			}
			Some(Compression::Fixed(fixed)) => (
				preset::setting_name(fixed.codec),
				block_size_name(fixed.block_size),
			),
			Some(Compression::Auto(_)) => {
				let automatic = Text::Automatic.load();
				(automatic.clone(), automatic)
			}
		};
		self.codec.show_instead(&codec);
		self.block_size.show_instead(&block_size);
	}

	fn show_memory(&self) {
		let threads = self.threads.value();
		let options = PackOptions {
			compression: self.compression(),
			threads,
			password: None,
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

	/// The password typed, if any, the same both times.
	fn typed_password(&self) -> Result<Option<Password>, Box<dyn Error>> {
		let password = self.password.password();
		match password == self.repeated_password.password() {
			true => Ok(password),
			false => Err(Text::PasswordsDiffer.load().into()),
		}
	}

	/// The password that adding to an existing archive takes: the one typed, or else
	/// the one known already or one the user is asked for.
	fn password_to_add_to(&self, archive: &Path) -> Result<Option<Password>, Box<dyn Error>> {
		let typed = self.typed_password()?;
		if typed.is_some() {
			Archive::check_password(archive, typed.as_ref())?;
			return Ok(typed);
		}
		let known = self.target.borrow().password_of(archive);
		let ((), password) =
			password_window::unlock(Some(self.window), archive, known, |password| {
				Archive::check_password(archive, password)
			})?;
		Ok(password)
	}

	fn choice(&self) -> CompressionChoice {
		CompressionChoice {
			preset: self.preset.value(),
			codec: self.codec.value(),
			block_size: self.block_size.value(),
		}
	}

	fn compression(&self) -> Compression {
		self.preset.value().compression().unwrap_or_else(|| {
			Compression::Fixed(FixedCompression {
				codec: self.codec.value(),
				block_size: self.block_size.value(),
			})
		})
	}
}

impl Form for AddForm {
	fn set_fonts(&self, fonts: &Fonts) {
		self.archive.set_fonts(fonts);
		self.preset.set_fonts(fonts);
		self.codec.set_fonts(fonts);
		self.block_size.set_fonts(fonts);
		self.threads.set_fonts(fonts);
		self.memory.set_font(fonts.text);
		self.password.set_fonts(fonts);
		self.repeated_password.set_fonts(fonts);
		self.add_files.set_font(fonts.text);
		self.add_folder.set_font(fonts.text);
	}

	fn set_enabled(&self, is_enabled: bool) {
		self.archive.set_enabled(is_enabled);
		self.preset.set_enabled(is_enabled);
		self.enable_fixed_settings(is_enabled);
		self.threads.set_enabled(is_enabled);
		self.password.set_enabled(is_enabled);
		self.repeated_password.set_enabled(is_enabled);
		self.add_files.set_enabled(is_enabled);
		self.add_folder.set_enabled(is_enabled);
	}

	/// From the top: the archive; a row of how to compress it; a row of how to run:
	/// the threads with their priority, then the memory they take; the password.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32 {
		let [row, section_gap] = [ROW_HEIGHT, SECTION_GAP].map(|size| frame.pixels(size));
		let lists_x = frame.left
			+ self
				.archive
				.label_width(frame)
				.max(self.preset.label_width(frame))
				.max(self.threads.label_width(frame))
				.max(self.password.label_width(frame));
		self.archive.place(frame, lists_x, frame.top);
		let compression_top = frame.top + row + section_gap;
		let x = self.preset.place_list_at(frame, lists_x, compression_top);
		let x = self.codec.place(frame, x, compression_top);
		self.block_size.place(frame, x, compression_top);
		let running_top = compression_top + row + section_gap;
		let x = self.threads.place_list_at(frame, lists_x, running_top);
		let x = priority.place(frame, x, running_top);
		self.memory
			.place(frame.label_in_row(x, running_top, frame.right - x));
		let password_top = running_top + row + section_gap;
		let x = self.password.place_box_at(frame, lists_x, password_top);
		let repeated_x = x + self.repeated_password.label_width(frame);
		self.repeated_password
			.place_box_at(frame, repeated_x, password_top);
		password_top + row
	}

	fn place_buttons(&self, frame: &Frame, y: i32) {
		frame.buttons_at_left(y, &[self.add_files, self.add_folder]);
	}

	fn hide_buttons(&self) {
		self.add_files.set_visible(false);
		self.add_folder.set_visible(false);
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
			(ID_PRESET, CBN_SELCHANGE) => {
				self.enable_fixed_settings(true);
				self.show_fixed_settings();
				self.show_memory();
			}
			(ID_CODEC | ID_BLOCK_SIZE | ID_THREADS, CBN_SELCHANGE) => self.show_memory(),
			_ => {}
		}
		Ok(())
	}

	fn plan(&self) -> Vec<PathBuf> {
		self.sources.borrow().clone()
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
		let archive = self.archive.path();
		let options = |password| PackOptions {
			compression: self.compression(),
			threads: self.threads.value(),
			password,
		};
		// Packing into an archive that exists adds to it, as in other archivers.
		let task = match archive.exists() {
			true => {
				let password = self.password_to_add_to(&archive)?;
				PackTask::add_to(archive, sources, options(password))
			}
			false => PackTask::new(archive, sources, options(self.typed_password()?)),
		};
		let task: Arc<dyn Task> = Arc::new(task);
		Ok(Box::new(iter::once(Ok(task))))
	}
}

/// The memory packing takes, and how many of the `threads` picked fit in it when
/// not all do.
fn memory_text(memory: &PackMemory, threads: usize) -> String {
	let format = user_format();
	let mut parts = vec![Text::MemoryValue.format(&[&format.bytes(memory.bytes)])];
	if memory.threads < threads {
		let [fitting, picked] = [memory.threads, threads].map(|count| format.count(count as u64));
		parts.push(Text::ThreadsFitValue.format(&[&fitting, &picked]));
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

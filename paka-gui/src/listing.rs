//! The files of the open archive, as the main window shows them.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::mem;
use std::ops::RangeInclusive;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{Archive, ArchivePath, Error, Password, Selection, Statistics, default_threads, report};
use windows::Win32::Storage::FileSystem::{
	FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
	FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::UI::Controls::{LVM_GETCOLUMNWIDTH, LVM_SETCOLUMNWIDTH};

use crate::archive_chart::ArchiveChart;
use crate::controls::{Column, Control, Scale};
use crate::drag_out::Dragged;
use crate::figures::user_format;
use crate::operation_report;
use crate::rows::{self, Row, RunningSums, SEPARATOR};
use crate::selected_part::SelectedPart;
use crate::strings::Text;
use crate::table;

/// Width of the name column at the design resolution, and the least it gets
/// when it takes the room the other columns leave.
const NAME_WIDTH: i32 = 300;

/// All the columns the list can show, in display order.
pub fn columns() -> [Column; COLUMN_COUNT] {
	[
		Column {
			title: Text::NameColumn.load(),
			width: NAME_WIDTH,
			is_right_aligned: false,
		},
		Column {
			title: Text::FilesLabel.load(),
			width: 70,
			is_right_aligned: true,
		},
		Column {
			title: Text::SizeColumn.load(),
			width: 80,
			is_right_aligned: true,
		},
		Column {
			title: Text::PackedColumn.load(),
			width: 80,
			is_right_aligned: true,
		},
		Column {
			title: Text::ModifiedColumn.load(),
			width: 130,
			is_right_aligned: false,
		},
		Column {
			title: Text::AttributesLabel.load(),
			width: 70,
			is_right_aligned: false,
		},
	]
}

const NAME_COLUMN: usize = 0;
const FILES_COLUMN: usize = 1;
const SIZE_COLUMN: usize = 2;
const PACKED_COLUMN: usize = 3;
const MODIFIED_COLUMN: usize = 4;
const ATTRIBUTES_COLUMN: usize = 5;
pub const COLUMN_COUNT: usize = 6;

/// The letters that stand in the list for the attributes of a file or folder.
const ATTRIBUTE_LETTERS: [(FILE_FLAGS_AND_ATTRIBUTES, char); 5] = [
	(FILE_ATTRIBUTE_READONLY, 'R'),
	(FILE_ATTRIBUTE_HIDDEN, 'H'),
	(FILE_ATTRIBUTE_SYSTEM, 'S'),
	(FILE_ATTRIBUTE_DIRECTORY, 'D'),
	(FILE_ATTRIBUTE_ARCHIVE, 'A'),
];

/// What the row that leads out of a folder is called.
const PARENT_NAME: &str = "..";

/// The column the rows are ordered by, and which way; by name, ascending, at first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sorting {
	pub column: usize,
	pub is_descending: bool,
}

impl Sorting {
	/// The order after a click on the title of a column: the other way round for
	/// the column the rows are ordered by, ascending by another one.
	pub fn clicked(self, column: usize) -> Self {
		Sorting {
			column,
			is_descending: column == self.column && !self.is_descending,
		}
	}
}

/// Widens the name column of the list to the room the other columns it shows
/// leave, so long names are not cut while there is space for them.
pub fn stretch_name_column(list: Control, scale: Scale) {
	let others: i32 = (NAME_COLUMN + 1..list.column_count())
		.map(|column| list.send(LVM_GETCOLUMNWIDTH, column, 0) as i32)
		.sum();
	let width = (list.client_width() - others).max(scale.pixels(NAME_WIDTH)) as isize;
	// The list tells of every width set, which leads here again.
	if list.send(LVM_GETCOLUMNWIDTH, NAME_COLUMN, 0) != width {
		list.send(LVM_SETCOLUMNWIDTH, NAME_COLUMN, width);
	}
}

/// Starts a searched text that is the end of the paths to list, as in `*.txt`.
pub const ENDING_MARK: char = '*';

/// A link of the archive that the list shows.
struct ShownLink {
	path: String,
	/// Where it leads.
	target: String,
}

/// An open archive and the rows of its list: the folders and files of one of its
/// folders, or the files of the whole of it that a search found.
pub struct Listing {
	path: PathBuf,
	/// The size of the archive file and when it was last written, before it was
	/// opened or when it was last noted.
	stamp: Option<FileStamp>,
	archive: Arc<Archive>,
	/// What the archive was opened with, to open it again.
	password: Option<Password>,
	statistics: Statistics,
	/// The sizes of the files, to tell what a folder comes to.
	sizes: RunningSums,
	/// The bytes of the archive that hold the data of each file and of no file
	/// before it.
	packed_sizes: RunningSums,
	sorting: Sorting,
	/// The folder shown while nothing is searched for; empty for the top one.
	folder: String,
	searched: String,
	/// The paths of the folders directly in the folder shown that no file lies
	/// below.
	empty_folders: Vec<String>,
	links: Vec<ShownLink>,
	rows: Vec<Row>,
}

/// What of an archive a listing shows, and in which order.
#[derive(Clone, Default)]
pub struct View {
	pub sorting: Sorting,
	/// The folder shown; empty for the top one.
	pub folder: String,
}

impl Listing {
	/// Opens an archive in the view given; it has no rows until it is searched
	/// or shows a folder.
	pub fn open(path: &Path, password: Option<&Password>, view: View) -> Result<Self, Error> {
		let stamp = file_stamp(path);
		let archive = Arc::new(Archive::open_with(path, password)?);
		let statistics = archive.statistics();
		let files = 0..archive.file_count();
		let sizes = RunningSums::of(files.clone().map(|file| archive.entry(file).size));
		let packed_sizes = RunningSums::of(files.map(|file| own_packed_size(&archive, file)));
		Ok(Listing {
			path: path.to_owned(),
			stamp,
			archive,
			password: password.cloned(),
			statistics,
			sizes,
			packed_sizes,
			sorting: view.sorting,
			folder: view.folder,
			searched: String::new(),
			empty_folders: Vec::new(),
			links: Vec::new(),
			rows: Vec::new(),
		})
	}

	/// Whether the archive file has been written since it was opened, as adding
	/// files writes it; not before the adding ends, as until then the archive holds
	/// what it held.
	pub fn is_outdated(&self) -> bool {
		file_stamp(&self.path) != self.stamp
			&& !Archive::has_unfinished_addition(&self.path).unwrap_or(false)
	}

	/// Takes the archive file as it is now for the one listed: the listing is not
	/// outdated until the file is written again.
	pub fn note_file(&mut self) {
		self.stamp = file_stamp(&self.path);
	}

	/// The name of the archive file, without its folder.
	pub fn name(&self) -> String {
		let name = self.path.file_name().unwrap_or(self.path.as_os_str());
		name.to_string_lossy().into_owned()
	}

	pub fn path(&self) -> &Path {
		&self.path
	}

	/// The password the archive was opened with, if any.
	pub fn password(&self) -> Option<&Password> {
		self.password.as_ref()
	}

	pub fn archive(&self) -> &Arc<Archive> {
		&self.archive
	}

	pub fn row_count(&self) -> usize {
		self.rows.len()
	}

	/// What a row shows; nothing for a row the list no longer has.
	pub fn row(&self, row: usize) -> Option<Row> {
		self.rows.get(row).copied()
	}

	/// What dragging rows out of the list takes: their files and folders, with
	/// all that lies below the folders. The Explorer is told the paths from
	/// below the folder shown; what a search found has no such place. Links stay
	/// behind: the Explorer takes files and folders only.
	pub fn dragged(&self, rows: impl Iterator<Item = Row>) -> Dragged {
		let (mut files, mut directories) = (Vec::new(), Vec::new());
		for row in rows {
			files.extend(row.files());
			let listed = self
				.folder_of(row)
				.map(|folder| self.archive.listed_directories(folder));
			directories.extend(listed.into_iter().flatten().map(str::to_owned));
		}
		Dragged {
			files,
			directories,
			path_start: (!self.is_searched()).then(|| self.name_start()),
		}
	}

	/// What extracting rows of the list takes: their files, folders and links,
	/// with all that lies below the folders.
	pub fn selection_of(&self, rows: impl Iterator<Item = Row>) -> Selection {
		let (mut files, mut paths) = (Vec::new(), Vec::new());
		for row in rows {
			match row {
				Row::File(file) => files.push(file),
				Row::Link(link) => paths.push(self.links[link as usize].path.as_str()),
				folder => paths.extend(self.folder_of(folder)),
			}
		}
		let named = self.archive.select_paths(&paths);
		let named = named.expect("the rows show paths of the archive");
		self.archive.select_files(files).with(named)
	}

	/// The folder shown, or the one shown again once nothing is searched for;
	/// empty for the top one.
	pub fn folder(&self) -> &str {
		&self.folder
	}

	pub fn is_searched(&self) -> bool {
		!self.searched.is_empty()
	}

	/// Lists the files of the whole archive whose path contains the searched text,
	/// or ends with what follows `ENDING_MARK` at its start; the folder shown
	/// before for an empty one.
	pub fn search(&mut self, searched: &str) {
		searched.clone_into(&mut self.searched);
		self.list();
	}

	/// Lists a folder of the archive, once nothing is searched for.
	pub fn show_folder(&mut self, folder: &str) {
		folder.clone_into(&mut self.folder);
		self.list();
	}

	fn list(&mut self) {
		// A search finds files only.
		(self.empty_folders, self.links) = match self.is_searched() {
			true => Default::default(),
			false => (self.empty_folders_shown(), self.links_shown()),
		};
		self.rows = match self.searched.strip_prefix(ENDING_MARK) {
			_ if !self.is_searched() => self.folder_rows(),
			Some(ending) => self.archive.find_ending(ending).map(Row::File).collect(),
			None => self.archive.find(&self.searched).map(Row::File).collect(),
		};
		self.order_rows();
	}

	/// The way out of the folder shown, unless it is the top one, and what lies
	/// directly in it.
	fn folder_rows(&self) -> Vec<Row> {
		let (files, parent) = match self.folder.is_empty() {
			true => (0..self.archive.file_count(), None),
			false => (self.archive.directory(&self.folder), Some(Row::Parent)),
		};
		let children = rows::children(files, |file| self.child_folder(file));
		let empty_folders = (0..self.empty_folders.len() as u32).map(Row::EmptyFolder);
		let links = (0..self.links.len() as u32).map(Row::Link);
		let rows = parent.into_iter().chain(children);
		rows.chain(empty_folders).chain(links).collect()
	}

	/// The folders directly in the folder shown that no file lies below: the
	/// archive lists them or folders below them, or links lie below them.
	fn empty_folders_shown(&self) -> Vec<String> {
		let archive = &self.archive;
		let of_links = archive
			.links(&self.folder)
			.map(|link| ArchivePath::from(link.path).directory());
		let listed = archive.listed_directories(&self.folder);
		// Folders of one folder do not follow one another among those below it.
		let children: BTreeSet<&str> = listed
			.chain(of_links)
			.filter_map(|directory| self.child_at(directory))
			.collect();
		let empty = children
			.into_iter()
			.filter(|child| archive.directory(child).is_empty());
		empty.map(str::to_owned).collect()
	}

	/// The links directly in the folder shown.
	fn links_shown(&self) -> Vec<ShownLink> {
		let links = self.archive.links(&self.folder);
		links
			.filter(|link| ArchivePath::from(link.path).directory() == self.folder)
			.map(|link| ShownLink {
				path: link.path.to_owned(),
				target: link.target.to_owned(),
			})
			.collect()
	}

	/// Where in the path of a file below the folder shown the part below that
	/// folder starts.
	fn name_start(&self) -> usize {
		match self.folder.len() {
			0 => 0,
			len => len + SEPARATOR.len_utf8(),
		}
	}

	/// The path of the folder directly in the folder shown that a file below the
	/// folder shown lies in or below; nothing for a file directly in it.
	fn child_folder(&self, file: u32) -> Option<&str> {
		self.child_at(self.archive.entry(file).path.directory())
	}

	/// The path of the folder directly in the folder shown that is a directory
	/// below the folder shown or holds it; nothing for the folder shown itself.
	fn child_at<'a>(&self, directory: &'a str) -> Option<&'a str> {
		let name_start = self.name_start();
		let name = directory.get(name_start..)?.split(SEPARATOR).next()?;
		(!name.is_empty()).then(|| &directory[..name_start + name.len()])
	}

	/// The path of the folder a row shows; nothing for a row that shows none.
	fn folder_of(&self, row: Row) -> Option<&str> {
		match row {
			Row::Folder { first, .. } => self.child_folder(first),
			Row::EmptyFolder(folder) => Some(&self.empty_folders[folder as usize]),
			Row::Parent | Row::File(_) | Row::Link(_) => None,
		}
	}

	/// The folder a row leads to: the one it shows, or for the way out the one
	/// that holds the folder shown. A file and a link lead nowhere.
	pub fn folder_behind(&self, row: usize) -> Option<&str> {
		match *self.rows.get(row)? {
			Row::Parent => self.parent_folder(),
			row => self.folder_of(row),
		}
	}

	/// The folder that holds the one shown; none for the top one, and none while
	/// the rows are what a search found.
	pub fn parent_folder(&self) -> Option<&str> {
		let is_inside = !self.is_searched() && !self.folder.is_empty();
		let parent = self
			.folder
			.rsplit_once(SEPARATOR)
			.map_or("", |(parent, _)| parent);
		is_inside.then_some(parent)
	}

	/// Where the list is: the archive file and, unless the rows are what a search
	/// found, the folder shown.
	pub fn location(&self) -> String {
		let archive = self.path.display().to_string();
		match self.is_searched() || self.folder.is_empty() {
			true => archive,
			false => format!("{archive}{SEPARATOR}{}", self.folder),
		}
	}

	/// The folder of the archive that a typed path names, whatever the case of
	/// its letters; the top one for an empty path.
	pub fn folder_named(&self, typed: &str) -> Option<String> {
		if self.has_folder(typed) {
			return Some(typed.to_owned());
		}
		let archive = &self.archive;
		let of_files = (0..archive.file_count()).map(|file| archive.entry(file).path.directory());
		let mut directories = of_files.chain(archive.listed_directories(""));
		let folder = directories.find_map(|directory| folder_ignoring_case(directory, typed));
		folder.map(str::to_owned)
	}

	/// Whether the archive has files in a folder or lists it; it has the top one.
	fn has_folder(&self, folder: &str) -> bool {
		folder.is_empty()
			|| !self.archive.directory(folder).is_empty()
			|| self.archive.directory_stamp(folder).is_some()
	}

	/// The row that shows a folder.
	pub fn row_of_folder(&self, folder: &str) -> Option<usize> {
		self.rows
			.iter()
			.position(|&row| self.folder_of(row) == Some(folder))
	}

	pub fn sorting(&self) -> Sorting {
		self.sorting
	}

	/// Orders the rows, now and after each search.
	pub fn sort(&mut self, sorting: Sorting) {
		self.sorting = sorting;
		self.order_rows();
	}

	fn order_rows(&mut self) {
		let mut rows = mem::take(&mut self.rows);
		// What a search found are files, which are numbered in path order.
		let name = |row| (!self.is_searched()).then(|| self.name_of(row));
		let key = |&row: &Row| {
			(
				row.rank(),
				self.sorting_key(row),
				name(row),
				row.files().start,
			)
		};
		rows.sort_by_cached_key(key);
		if self.sorting.is_descending {
			rows.chunk_by_mut(|one, other| one.rank() == other.rank())
				.for_each(<[Row]>::reverse);
		}
		self.rows = rows;
	}

	/// What a row is ordered by, besides its name.
	fn sorting_key(&self, row: Row) -> u64 {
		match (self.sorting.column, row) {
			(SIZE_COLUMN, row) => self.sizes.over(row.files()),
			(PACKED_COLUMN, row) => self.packed_sizes.over(row.files()),
			(MODIFIED_COLUMN, row) => self.stamp(row).map_or(0, |(modified, _)| modified),
			(ATTRIBUTES_COLUMN, row) => self
				.stamp(row)
				.map_or(0, |(_, attributes)| u64::from(attributes)),
			(FILES_COLUMN, Row::Folder { first, end }) => u64::from(end - first),
			_ => 0,
		}
	}

	/// When what a row shows was modified, in FILETIME units, and its
	/// attributes; nothing for the way out of a folder, and for a folder the
	/// archive tells nothing of.
	fn stamp(&self, row: Row) -> Option<(u64, u32)> {
		match row {
			Row::Parent | Row::Link(_) => None,
			Row::Folder { .. } | Row::EmptyFolder(_) => {
				let stamp = self.archive.directory_stamp(self.folder_of(row)?)?;
				Some((stamp.modified, stamp.attributes))
			}
			Row::File(file) => {
				let entry = self.archive.entry(file);
				Some((entry.modified, entry.attributes))
			}
		}
	}

	/// The name of what a row shows in the folder shown, by which the rows of a
	/// folder are ordered; empty for the way out.
	fn name_of(&self, row: Row) -> &str {
		match row {
			Row::Parent => "",
			Row::File(file) => self.archive.entry(file).path.name(),
			Row::Link(link) => &self.links[link as usize].path[self.name_start()..],
			folder => {
				let path = self.folder_of(folder).unwrap_or_default();
				&path[self.name_start()..]
			}
		}
	}

	/// The places in the list of the rows that show any of `shown`, ascending.
	pub fn rows_of<'a>(&'a self, shown: &'a HashSet<Row>) -> impl Iterator<Item = usize> + 'a {
		self.rows
			.iter()
			.enumerate()
			.filter(|(_, row)| shown.contains(row))
			.map(|(place, _)| place)
	}

	/// The text of a cell; empty for a row the list no longer has.
	pub fn cell(&self, row: usize, column: usize) -> String {
		let Some(&row) = self.rows.get(row) else {
			return String::new();
		};
		let stamp = || self.stamp(row);
		match (row, column) {
			(Row::Parent, NAME_COLUMN) => PARENT_NAME.to_owned(),
			(_, MODIFIED_COLUMN) => {
				stamp().map_or_else(String::new, |(modified, _)| report::timestamp(modified))
			}
			(_, ATTRIBUTES_COLUMN) => {
				stamp().map_or_else(String::new, |(_, attributes)| attribute_letters(attributes))
			}
			(Row::Folder { .. } | Row::EmptyFolder(_), _) => self.folder_cell(row, column),
			(Row::File(file), _) => self.file_cell(file, column),
			(Row::Link(link), NAME_COLUMN) => {
				let target = &self.links[link as usize].target;
				Text::LinkName.format(&[self.name_of(row), target])
			}
			_ => String::new(),
		}
	}

	/// The path of a file as its row shows it: all of it among what a search
	/// found, the part below the folder shown in that folder.
	fn shown_path(&self, file: u32) -> String {
		let path = self.archive.entry(file).path;
		match self.is_searched() {
			true => path.to_string(),
			false => path.name().to_owned(),
		}
	}

	fn folder_cell(&self, folder: Row, column: usize) -> String {
		let format = user_format();
		let files = folder.files();
		match column {
			NAME_COLUMN => self.name_of(folder).to_owned(),
			SIZE_COLUMN => format.bytes(self.sizes.over(files)),
			PACKED_COLUMN => format.bytes(self.packed_sizes.over(files)),
			FILES_COLUMN => format.count(files.len() as u64),
			_ => String::new(),
		}
	}

	fn file_cell(&self, file: u32, column: usize) -> String {
		let format = user_format();
		let entry = self.archive.entry(file);
		match column {
			NAME_COLUMN => self.shown_path(file),
			SIZE_COLUMN => format.bytes(entry.size),
			PACKED_COLUMN if !entry.is_stored => report::UNKNOWN.to_owned(),
			PACKED_COLUMN if self.archive.original(file).is_some() => Text::DuplicateMark.load(),
			PACKED_COLUMN => format.bytes(self.archive.packed_size(file)),
			_ => String::new(),
		}
	}

	/// The figures about the whole archive: what it holds, its blocks and the
	/// archive file.
	fn figures(&self) -> Vec<table::Row> {
		let mut rows = self.contents_figures();
		rows.extend(self.block_figures());
		rows.extend(self.archive_file_figures());
		rows
	}

	/// The picture of what the archive is made of and how it is packed.
	pub fn chart(&self) -> ArchiveChart {
		ArchiveChart {
			name: self.name(),
			..ArchiveChart::of(&self.archive, &self.statistics, self.figures())
		}
	}

	/// What the files given by their numbers in the archive come to; nothing when
	/// there are none.
	pub fn selected_part(&self, files: &[u32]) -> Option<SelectedPart> {
		SelectedPart::of(&self.archive, self.statistics.size, files)
	}

	/// The files and folders, when the files were modified, their copies and the
	/// files left out.
	fn contents_figures(&self) -> Vec<table::Row> {
		let format = user_format();
		let statistics = &self.statistics;
		let duplicates = match statistics.duplicates {
			0 => format.count(0),
			count => operation_report::duplicates(count, statistics.duplicate_size),
		};
		let dates = statistics
			.modified
			.as_ref()
			.map(|modified| (Text::FileDatesLabel.load(), date_range(modified)));
		let mut rows = vec![
			(Text::FilesLabel.load(), format.count(statistics.files)),
			(
				Text::DirectoriesLabel.load(),
				format.count(statistics.directories),
			),
			(Text::LinksLabel.load(), format.count(statistics.links)),
		];
		rows.extend(dates);
		rows.extend([
			(Text::DuplicatesLabel.load(), duplicates),
			(
				Text::UnstoredLabel.load(),
				format.count(statistics.unstored),
			),
		]);
		rows
	}

	/// The blocks and the memory extracting them takes.
	fn block_figures(&self) -> [table::Row; 2] {
		let format = user_format();
		let statistics = &self.statistics;
		let memory = self
			.archive
			.extract_memory(&self.archive.select_all())
			.bytes(default_threads());
		[
			(
				Text::BlocksLabel.load(),
				Text::BlocksValue.format(&[
					&format.count(u64::from(statistics.blocks)),
					&format.bytes(u64::from(statistics.largest_block)),
				]),
			),
			(
				Text::MemoryLabel.load(),
				Text::UpTo.format(&[&format.bytes(memory)]),
			),
		]
	}

	/// The size of the archive file with that of its index, when it was last
	/// written, and whether a later version of Paka wrote it.
	fn archive_file_figures(&self) -> Vec<table::Row> {
		let format = user_format();
		let statistics = &self.statistics;
		let index = statistics.archive_size.saturating_sub(statistics.packed);
		let mut rows = vec![(
			Text::ArchiveFileLabel.load(),
			Text::ArchiveFileValue
				.format(&[&format.bytes(statistics.archive_size), &format.bytes(index)]),
		)];
		rows.extend(
			self.stamp
				.map(|(_, written)| (Text::ModifiedColumn.load(), report::timestamp(written))),
		);
		if statistics.has_unknown_sections {
			rows.push((Text::FormatLabel.load(), Text::NewerFormat.load()));
		}
		rows
	}
}

/// What a location the user typed names.
#[derive(Debug, PartialEq, Eq)]
pub struct Place {
	/// The archive file the typed path leads through; none for a path that
	/// leads through no file, which is one inside the open archive.
	pub archive: Option<PathBuf>,
	/// The folder inside the archive; empty for the top one.
	pub folder: String,
}

impl Place {
	/// Reads a typed location, with either separator; `is_file` tells whether a
	/// path is that of a file.
	pub fn typed(typed: &str, is_file: impl Fn(&Path) -> bool) -> Self {
		let path = typed.trim().replace('/', &SEPARATOR.to_string());
		let path = path.trim_end_matches(SEPARATOR);
		let archive = Path::new(path).ancestors().find(|part| is_file(part));
		let archive_len = archive.map_or(0, |archive| archive.as_os_str().len());
		Place {
			archive: archive.map(Path::to_owned),
			folder: path[archive_len..].trim_start_matches(SEPARATOR).to_owned(),
		}
	}
}

/// The folder that is the directory or holds it and whose path is the typed
/// one but for the case of its letters.
fn folder_ignoring_case<'a>(directory: &'a str, typed: &str) -> Option<&'a str> {
	let mut rest = directory.char_indices();
	for typed in typed.chars() {
		let (_, actual) = rest.next()?;
		if !actual.to_lowercase().eq(typed.to_lowercase()) {
			return None;
		}
	}
	match rest.next() {
		None => Some(directory),
		Some((end, SEPARATOR)) => Some(&directory[..end]),
		Some(_) => None,
	}
}

/// The dates of the earliest and the latest time; one date when they fall on it.
pub fn date_range(times: &RangeInclusive<u64>) -> String {
	let (earliest, latest) = (report::date(*times.start()), report::date(*times.end()));
	match earliest == latest {
		true => earliest,
		false => Text::DateRange.format(&[&earliest, &latest]),
	}
}

/// The letters of the attributes that are set, such as `RH` for a hidden file
/// that is not to be written.
fn attribute_letters(attributes: u32) -> String {
	ATTRIBUTE_LETTERS
		.iter()
		.filter(|(attribute, _)| attributes & attribute.0 != 0)
		.map(|(_, letter)| letter)
		.collect()
}

/// How many bytes of the archive hold the data of a file and of no file before it:
/// none for a duplicate, whose data its original holds.
pub fn own_packed_size(archive: &Archive, file: u32) -> u64 {
	match archive.original(file) {
		Some(_) => 0,
		None => archive.packed_size(file),
	}
}

/// The size of a file and when it was last written, in FILETIME units: a coarse
/// clock may miss a write that the size shows.
type FileStamp = (u64, u64);

/// The stamp of a file; `None` when it cannot be told.
fn file_stamp(path: &Path) -> Option<FileStamp> {
	let metadata = fs::metadata(path).ok()?;
	Some((metadata.len(), metadata.last_write_time()))
}

#[cfg(test)]
mod tests {
	use std::path::{Path, PathBuf};

	use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY};

	use super::{
		MODIFIED_COLUMN, Place, SIZE_COLUMN, Sorting, attribute_letters, folder_ignoring_case,
	};

	#[test]
	fn a_typed_folder_is_found_whatever_the_case_of_its_letters() {
		let found = folder_ignoring_case("Dev\\Android\\app", "dev\\ANDROID");

		assert_eq!(found, Some("Dev\\Android"));
	}

	#[test]
	fn a_typed_folder_is_not_the_start_of_a_longer_name() {
		assert_eq!(folder_ignoring_case("Dev\\Android", "dev\\and"), None);
		assert_eq!(folder_ignoring_case("Dev", "dev\\android"), None);
	}

	#[test]
	fn a_typed_path_through_a_file_names_that_archive_and_the_folder_in_it() {
		let is_archive = |path: &Path| path == Path::new("D:\\Temp\\Dev.paka");

		let place = Place::typed(" D:/Temp/Dev.paka/Dev/Cpp/ ", is_archive);

		let expected = Place {
			archive: Some(PathBuf::from("D:\\Temp\\Dev.paka")),
			folder: "Dev\\Cpp".to_owned(),
		};
		assert_eq!(place, expected);
	}

	#[test]
	fn a_typed_path_through_no_file_names_a_folder_of_the_open_archive() {
		let place = Place::typed("Dev\\Cpp", |_| false);

		let expected = Place {
			archive: None,
			folder: "Dev\\Cpp".to_owned(),
		};
		assert_eq!(place, expected);
	}

	#[test]
	fn attributes_show_as_the_letters_of_those_that_are_set() {
		let attributes = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_READONLY.0;

		assert_eq!(attribute_letters(attributes), "RH");
		assert_eq!(attribute_letters(0), "");
	}

	#[test]
	fn clicking_the_sorted_column_reverses_the_order() {
		let ascending = Sorting {
			column: SIZE_COLUMN,
			is_descending: false,
		};
		let clicked = ascending.clicked(SIZE_COLUMN);
		assert!(clicked.is_descending);
		assert!(!clicked.clicked(SIZE_COLUMN).is_descending);
	}

	#[test]
	fn clicking_another_column_sorts_by_it_ascending() {
		let descending = Sorting {
			column: SIZE_COLUMN,
			is_descending: true,
		};
		let expected = Sorting {
			column: MODIFIED_COLUMN,
			is_descending: false,
		};
		assert_eq!(descending.clicked(MODIFIED_COLUMN), expected);
	}
}

//! What the test suites share: a scratch directory with sources, an archive and
//! places to extract to.

// Each suite uses its own part of this module.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use paka::{
	Archive, CodecSetting, Compression, ExistingFiles, ExtractOptions, Failure, FixedCompression,
	PackOptions, PackSummary, Progress,
};
use tempfile::TempDir;

pub const KIBIBYTE: usize = 1024;
pub const MEBIBYTE: usize = 1024 * KIBIBYTE;

const LETTERS: u64 = 16;

/// A codec setting for tests that need any fixed one.
pub const DEFAULT_CODEC: CodecSetting = CodecSetting::Zstd { level: 5 };

/// Options that compress every block with `codec`, in blocks of `block_size` bytes.
pub fn fixed(codec: CodecSetting, block_size: u32) -> PackOptions {
	PackOptions {
		compression: Compression::Fixed(FixedCompression { codec, block_size }),
		..PackOptions::default()
	}
}

/// Options that compress every block with `codec`, in blocks of 4 MiB.
pub fn fixed_codec(codec: CodecSetting) -> PackOptions {
	fixed(codec, 4 << 20)
}

/// A scratch directory, removed when the fixture is dropped.
pub struct Fixture {
	directory: TempDir,
}

impl Fixture {
	pub fn new() -> Self {
		Fixture {
			directory: TempDir::new().expect("a scratch directory can be created"),
		}
	}

	pub fn path(&self, relative: &str) -> PathBuf {
		self.directory.path().join(relative)
	}

	fn paths(&self, relative: &[&str]) -> Vec<PathBuf> {
		relative.iter().map(|path| self.path(path)).collect()
	}

	pub fn archive(&self) -> PathBuf {
		self.path("archive.paka")
	}

	/// Writes a file, creating the directories above it.
	pub fn write(&self, relative: &str, contents: &[u8]) -> PathBuf {
		let path = self.path(relative);
		fs::create_dir_all(path.parent().expect("a file has a parent")).expect("directories");
		fs::write(&path, contents).expect("a source file can be written");
		path
	}

	/// Opens the file so that nobody else can.
	pub fn lock(&self, relative: &str) -> File {
		const SHARE_WITH_NO_ONE: u32 = 0;
		let mut options = OpenOptions::new();
		options.read(true).share_mode(SHARE_WITH_NO_ONE);
		options.open(self.path(relative)).unwrap()
	}

	pub fn create_directory(&self, relative: &str) {
		fs::create_dir_all(self.path(relative)).expect("a directory can be created");
	}

	/// Says that the file or directory at `path` was created at the time.
	pub fn set_created(&self, path: &str, created: SystemTime) {
		const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
		// Lets a directory be opened too.
		const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
		let entry = OpenOptions::new()
			.access_mode(FILE_WRITE_ATTRIBUTES)
			.custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
			.open(self.path(path));
		let times = FileTimes::new().set_created(created);
		entry.unwrap().set_times(times).unwrap();
	}

	/// Hides the file or directory at `path`.
	pub fn hide(&self, path: &str) {
		let hidden = Command::new("attrib")
			.arg("+h")
			.arg(self.path(path))
			.status();
		assert!(hidden.expect("attrib can be run").success());
	}

	/// Makes `link` a junction to the directory `target`.
	pub fn create_junction(&self, link: &str, target: &str) {
		let made = Command::new("cmd")
			.args(["/c", "mklink", "/J"])
			.args([self.path(link), self.path(target)])
			.output()
			.expect("mklink can be run");
		assert!(
			made.status.success(),
			"{}",
			String::from_utf8_lossy(&made.stderr)
		);
	}

	/// Packs the `source` directory with the default options.
	pub fn pack(&self) -> PackSummary {
		self.pack_with(&PackOptions::default())
	}

	/// Packs the `source` directory.
	pub fn pack_with(&self, options: &PackOptions) -> PackSummary {
		self.pack_sources(&["source"], options)
			.expect("packing succeeds")
	}

	pub fn pack_sources(
		&self,
		sources: &[&str],
		options: &PackOptions,
	) -> Result<PackSummary, paka::Error> {
		let progress = Progress::new();
		let sources = self.paths(sources);
		paka::scan(&sources, options.threads, &progress)?.pack(&self.archive(), options, &progress)
	}

	/// Adds the sources, named relative to the scratch directory, to the archive
	/// with the default options.
	pub fn add_sources(
		&self,
		sources: &[&str],
		progress: &Progress,
	) -> Result<PackSummary, paka::Error> {
		self.add_sources_with(sources, &PackOptions::default(), progress)
	}

	/// Adds the sources, named relative to the scratch directory, to the archive.
	pub fn add_sources_with(
		&self,
		sources: &[&str],
		options: &PackOptions,
		progress: &Progress,
	) -> Result<PackSummary, paka::Error> {
		let sources = self.paths(sources);
		paka::scan(&sources, options.threads, progress)?.add_to(&self.archive(), options, progress)
	}

	pub fn open(&self) -> Archive {
		Archive::open(&self.archive()).expect("the archive can be opened")
	}

	/// Where and how the tests extract.
	pub fn extract_options(&self) -> ExtractOptions {
		ExtractOptions {
			destination: self.path("extracted"),
			threads: paka::default_threads(),
			existing: ExistingFiles::Skip,
		}
	}

	/// Extracts the whole archive to `extracted`.
	pub fn extract_all(&self) -> Vec<Failure> {
		self.extract_all_with(&Progress::new())
	}

	/// Extracts the whole archive to `extracted`, counting on `progress`.
	pub fn extract_all_with(&self, progress: &Progress) -> Vec<Failure> {
		let archive = self.open();
		let extracted = archive.extract(&archive.select_all(), &self.extract_options(), progress);
		extracted.expect("extracting succeeds")
	}

	/// Extracts the whole archive to `extracted`, in place of the files already there.
	pub fn extract_all_replacing(&self) -> Vec<Failure> {
		let archive = self.open();
		let options = ExtractOptions {
			existing: ExistingFiles::Replace,
			..self.extract_options()
		};
		let extracted = archive.extract(&archive.select_all(), &options, &Progress::new());
		extracted.expect("extracting succeeds")
	}

	/// Extracts the named files and directories to `extracted`.
	pub fn extract_paths(&self, paths: &[&str]) -> Vec<Failure> {
		let archive = self.open();
		let selection = archive.select_paths(paths).expect("the paths are archived");
		let extracted = archive.extract(&selection, &self.extract_options(), &Progress::new());
		extracted.expect("extracting succeeds")
	}

	/// The tree below `source`.
	pub fn source_tree(&self) -> Tree {
		tree(&self.path("source"))
	}

	/// The tree extracted from the archive of `source`.
	pub fn extracted_tree(&self) -> Tree {
		tree(&self.path("extracted\\source"))
	}
}

/// Everything below a directory: relative path to file contents, `None` for a directory.
pub type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

pub fn tree(root: &Path) -> Tree {
	let mut tree = Tree::new();
	add_to_tree(&mut tree, root, root);
	tree
}

fn add_to_tree(tree: &mut Tree, root: &Path, directory: &Path) {
	for entry in fs::read_dir(directory).expect("the directory can be read") {
		let path = entry.expect("the entry can be read").path();
		let relative = path.strip_prefix(root).expect("below the root").to_owned();
		if path.is_dir() {
			tree.insert(relative, None);
			add_to_tree(tree, root, &path);
		} else {
			tree.insert(
				relative,
				Some(fs::read(&path).expect("the file can be read")),
			);
		}
	}
}

/// Reproducible bytes that compress, but not to nothing.
pub fn data(len: usize, seed: u64) -> Vec<u8> {
	let mut state = seed | 1;
	let letters = (0..len).map(|_| {
		state ^= state << 13;
		state ^= state >> 7;
		state ^= state << 17;
		b'a' + (state % LETTERS) as u8
	});
	letters.collect()
}

/// Reproducible bytes that do not compress.
pub fn noise(len: usize, seed: u64) -> Vec<u8> {
	let mut state = seed | 1;
	let bytes = (0..len).map(|_| {
		state ^= state << 13;
		state ^= state >> 7;
		state ^= state << 17;
		(state >> 56) as u8
	});
	bytes.collect()
}

/// The paths of the failures, in the order reported.
pub fn failed_paths(failures: &[Failure]) -> Vec<&str> {
	failures
		.iter()
		.map(|failure| failure.path.as_str())
		.collect()
}

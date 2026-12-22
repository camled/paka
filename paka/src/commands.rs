//! What each command of the command line does.

use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use paka::report;
use paka::{
	Archive, BLOCK_SIZES, Error, ExtractOptions, ExtractTask, IoAction, Link, PackOptions,
	PackTask, Priority, Selection, Task, ZSTD_LEVELS,
};

use crate::arguments::DEFAULT_FIXED_BLOCK_SIZE;
use crate::panel::{print_summary, watch};
use crate::password::{self, PASSWORD_VARIABLE};

/// Whether a command that ran to its end did all of its work.
pub enum Completion {
	/// Everything was done.
	Whole,
	/// Some files were skipped; they have been reported.
	WithSkippedFiles,
}

/// A command given on the command line.
pub trait Command {
	/// Runs the command. Data goes to the standard output; statistics, skipped
	/// files and the summary go to the standard error stream.
	fn run(&self) -> Result<Completion, Error>;
}

/// Describes the command line.
pub fn usage() -> String {
	format!(
		"\
Paka — a file and directory archiver built for speed

Usage:
  paka pack    <archive> <source>... [options]
  paka list    <archive> [directory]
  paka find    <archive> <fragment>
  paka extract <archive> <destination> [path]... [options]

Options:
  -t, --threads N          worker threads; default: one per logical processor
  -p, --priority P         low lets other programs have the processor first, normal
                           competes with them; default low
  -h, --help               show this text
      --version            show the version of Paka

The password of an encrypted archive is asked for, or taken from the environment
variable {PASSWORD_VARIABLE}.

Options of extract:
      --existing E         what becomes of the files already at the destination:
                           skip leaves them and reports them as skipped, replace
                           puts the extracted files in their place; default skip

Options of pack:
  -l, --level L            a1 to a5: adaptive, the codec of each block chosen from
                           its data, from the fastest packing (a1) to the smallest
                           archive (a5); 1 to 5: fixed, one codec for every block,
                           from ZSTD 5 (1) to LZMA2 at its strongest (5); default a3
      --min-speed SIZE     with an adaptive level, keep packing at SIZE a second
                           at least, at the cost of the size of the archive
  -c, --codec C[:L]        one codec for every block, at a level of one's own: zstd
                           from {} (fastest) to {} (strongest), default 5; or lzma,
                           smaller archives slower to pack and to extract, at fast,
                           normal, strong or max, default normal; e.g. zstd:9
  -b, --block SIZE         with a fixed level or a codec, files shorter than SIZE
                           share blocks of up to SIZE, longer ones are cut into
                           blocks of SIZE; smaller blocks make one file faster to
                           extract, larger ones compress better; from {} to {},
                           default {} for a codec of one's own
      --encrypt            encrypt the archive, the names of the files included,
                           with a password; one that is lost cannot be recovered
  SIZE is a number of bytes, or of the unit that follows it: 256K, 4M, 1G

Exit codes: 0 done, 1 done but some files were skipped, 2 failed",
		ZSTD_LEVELS.start(),
		ZSTD_LEVELS.end(),
		report::bytes(u64::from(*BLOCK_SIZES.start())),
		report::bytes(u64::from(*BLOCK_SIZES.end())),
		report::bytes(u64::from(DEFAULT_FIXED_BLOCK_SIZE)),
	)
}

/// `paka --help`
pub struct Help;

impl Command for Help {
	fn run(&self) -> Result<Completion, Error> {
		println!("{}", usage());
		Ok(Completion::Whole)
	}
}

/// `paka --version`
pub struct Version;

impl Command for Version {
	fn run(&self) -> Result<Completion, Error> {
		println!("paka {}", env!("CARGO_PKG_VERSION"));
		Ok(Completion::Whole)
	}
}

/// `paka pack`
pub struct Pack {
	pub archive: PathBuf,
	pub sources: Vec<PathBuf>,
	/// How to pack, but for the password.
	pub options: PackOptions,
	pub is_encrypted: bool,
}

impl Command for Pack {
	fn run(&self) -> Result<Completion, Error> {
		let mut options = self.options.clone();
		if self.is_encrypted {
			options.password = Some(password::new()?);
		}
		let task = PackTask::new(self.archive.clone(), self.sources.clone(), options);
		run_watched(&task)
	}
}

/// A command run at the priority given on the command line.
pub struct Prioritized {
	pub priority: Priority,
	pub command: Box<dyn Command>,
}

impl Command for Prioritized {
	fn run(&self) -> Result<Completion, Error> {
		self.priority.apply()?;
		self.command.run()
	}
}

/// Opens an archive, with its password if it is encrypted; tells when opening it
/// began, once the password was given.
fn open(path: &Path) -> Result<(Archive, Instant), Error> {
	let started = Instant::now();
	match Archive::open(path) {
		Err(Error::PasswordNeeded) => {
			let password = password::existing()?;
			let started = Instant::now();
			Ok((Archive::open_with(path, Some(&password))?, started))
		}
		opened => Ok((opened?, started)),
	}
}

/// `paka list`
pub struct List {
	pub archive: PathBuf,
	pub directory: Option<String>,
}

impl Command for List {
	fn run(&self) -> Result<Completion, Error> {
		let (archive, started) = open(&self.archive)?;
		let files = match &self.directory {
			Some(directory) => archive.directory(directory),
			None => 0..archive.file_count(),
		};
		let completion = print_entries(&archive, files, started)?;
		print_links(archive.links(self.directory.as_deref().unwrap_or_default()))?;
		Ok(completion)
	}
}

/// `paka find`
pub struct Find {
	pub archive: PathBuf,
	pub fragment: String,
}

impl Command for Find {
	fn run(&self) -> Result<Completion, Error> {
		let (archive, started) = open(&self.archive)?;
		print_entries(&archive, archive.find(&self.fragment), started)
	}
}

/// `paka extract`
pub struct Extract {
	pub archive: PathBuf,
	pub options: ExtractOptions,
	/// Files and directories to extract; all of the archive when empty.
	pub paths: Vec<String>,
}

impl Extract {
	fn selection(&self, archive: &Archive) -> Result<Selection, Error> {
		if self.paths.is_empty() {
			Ok(archive.select_all())
		} else {
			archive.select_paths(&self.paths)
		}
	}
}

impl Command for Extract {
	fn run(&self) -> Result<Completion, Error> {
		let (archive, _) = open(&self.archive)?;
		let archive = Arc::new(archive);
		let selection = self.selection(&archive)?;
		run_watched(&ExtractTask::new(archive, selection, self.options.clone()))
	}
}

/// Runs a task under the live statistics, then prints its summary and what it skipped.
fn run_watched(task: &dyn Task) -> Result<Completion, Error> {
	let outcome = watch(task)?;
	print_summary(&outcome.summary);
	for failure in &outcome.failures {
		eprintln!("{failure}");
	}
	Ok(match outcome.failures.is_empty() {
		true => Completion::Whole,
		false => Completion::WithSkippedFiles,
	})
}

/// Writes one line per link: the word `link`, where it leads and its path, separated
/// by tabs.
fn print_links<'a>(links: impl Iterator<Item = Link<'a>>) -> Result<(), Error> {
	let cannot_write = |source| Error::Io {
		action: IoAction::WriteList,
		source,
	};
	let mut output = BufWriter::new(io::stdout().lock());
	for link in links {
		writeln!(output, "link\t{}\t{}", link.target, link.path).map_err(cannot_write)?;
	}
	output.flush().map_err(cannot_write)
}

/// Writes one line per file — size, modification time and path, separated by tabs —
/// and then how many there were.
fn print_entries(
	archive: &Archive,
	files: impl Iterator<Item = u32>,
	started: Instant,
) -> Result<Completion, Error> {
	let cannot_write = |source| Error::Io {
		action: IoAction::WriteList,
		source,
	};
	let mut output = BufWriter::new(io::stdout().lock());
	let mut listed = 0;
	for entry in files.map(|file| archive.entry(file)) {
		let modified = report::timestamp(entry.modified);
		writeln!(output, "{}\t{modified}\t{}", entry.size, entry.path).map_err(cannot_write)?;
		listed += 1;
	}
	output.flush().map_err(cannot_write)?;
	eprintln!(
		"{} files in {}",
		report::count(listed),
		report::seconds(started.elapsed())
	);
	Ok(Completion::Whole)
}

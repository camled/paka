//! Whole operations, from the first step to the summary, the way every front end
//! runs and shows them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::archive::{Archive, Selection};
use crate::archive_path::ArchivePath;
use crate::error::{Error, Failure};
use crate::extract::ExtractOptions;
use crate::pack::{PackOptions, PackSummary};
use crate::progress::Progress;
use crate::report::{ExtractReport, PackReport, Row};
use crate::scan::{Scan, SourceFile, scan};
use crate::win32::process_cpu_time;

/// What a completed task has to show.
pub struct Outcome {
	/// The figures of the operation.
	pub summary: Vec<Row>,
	/// The files and directories that were skipped.
	pub failures: Vec<Failure>,
}

/// An operation that one thread runs while another shows its progress.
pub trait Task: Send + Sync {
	/// The counters of the operation and its cancellation flag.
	fn progress(&self) -> &Progress;

	/// Path of the file the counters refer to by this number; empty while unknown.
	fn path(&self, file: u32) -> ArchivePath<'_>;

	/// Runs the operation. A task runs once.
	fn run(&self) -> Result<Outcome, Error>;
}

/// Writes scanned files into an archive: [`Scan::pack`] or [`Scan::add_to`].
type Packing = fn(&Scan, &Path, &PackOptions, &Progress) -> Result<PackSummary, Error>;

/// Scans the sources and packs them into an archive.
pub struct PackTask {
	archive: PathBuf,
	sources: Vec<PathBuf>,
	options: PackOptions,
	packing: Packing,
	progress: Progress,
	/// Set once the sources are scanned.
	scan: OnceLock<Scan>,
}

impl PackTask {
	/// A task that will pack the sources into a new archive.
	pub fn new(archive: PathBuf, sources: Vec<PathBuf>, options: PackOptions) -> Self {
		Self::with_packing(archive, sources, options, Scan::pack)
	}

	/// A task that will add the sources to an existing archive.
	pub fn add_to(archive: PathBuf, sources: Vec<PathBuf>, options: PackOptions) -> Self {
		Self::with_packing(archive, sources, options, Scan::add_to)
	}

	fn with_packing(
		archive: PathBuf,
		sources: Vec<PathBuf>,
		options: PackOptions,
		packing: Packing,
	) -> Self {
		PackTask {
			archive,
			sources,
			options,
			packing,
			progress: Progress::new(),
			scan: OnceLock::new(),
		}
	}
}

impl Task for PackTask {
	fn progress(&self) -> &Progress {
		&self.progress
	}

	fn path(&self, file: u32) -> ArchivePath<'_> {
		let files = self.scan.get().map_or(&[][..], Scan::files);
		files.get(file as usize).map_or("", SourceFile::path).into()
	}

	fn run(&self) -> Result<Outcome, Error> {
		let started = Instant::now();
		let cpu_started = process_cpu_time();
		let scanned = scan(&self.sources, self.options.threads, &self.progress)?;
		let scan = self.scan.get_or_init(|| scanned);
		let mut summary = (self.packing)(scan, &self.archive, &self.options, &self.progress)?;
		let mut failures = scan.failures().to_vec();
		failures.append(&mut summary.failures);
		let report = PackReport {
			summary: &summary,
			counters: self.progress.counters(),
			options: &self.options,
			skipped: failures.len(),
			time: started.elapsed(),
			tuning: self.progress.tuning(),
			cpu_time: process_cpu_time() - cpu_started,
		};
		Ok(Outcome {
			summary: report.rows(),
			failures,
		})
	}
}

/// Extracts a part of an archive.
pub struct ExtractTask {
	archive: Arc<Archive>,
	selection: Selection,
	options: ExtractOptions,
	progress: Progress,
}

impl ExtractTask {
	/// A task that will extract the selection as the options say.
	pub fn new(archive: Arc<Archive>, selection: Selection, options: ExtractOptions) -> Self {
		ExtractTask {
			archive,
			selection,
			options,
			progress: Progress::new(),
		}
	}
}

impl Task for ExtractTask {
	fn progress(&self) -> &Progress {
		&self.progress
	}

	fn path(&self, file: u32) -> ArchivePath<'_> {
		match file < self.archive.file_count() {
			true => self.archive.entry(file).path,
			false => "".into(),
		}
	}

	fn run(&self) -> Result<Outcome, Error> {
		let started = Instant::now();
		let cpu_started = process_cpu_time();
		let failures = self
			.archive
			.extract(&self.selection, &self.options, &self.progress)?;
		let report = ExtractReport {
			counters: self.progress.counters(),
			skipped: failures.len(),
			time: started.elapsed(),
			cpu_time: process_cpu_time() - cpu_started,
		};
		Ok(Outcome {
			summary: report.rows(),
			failures,
		})
	}
}

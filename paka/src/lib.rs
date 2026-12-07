//! Paka — a file and directory archiver built for speed.
//!
//! Packing: [`scan`] enumerates the sources, [`Scan::pack`] writes a new archive and
//! [`Scan::add_to`] appends them to an existing one.
//! Reading: [`Archive::open`], then searching ([`Archive::find`]) and extracting
//! ([`Archive::extract`]) or reading single files with a [`ContentReader`]. Every
//! operation reports its course through [`Progress`].
//!
//! A front end runs whole operations as a [`Task`] and shows them with [`report`].

mod archive;
mod block;
mod contents;
mod duplicates;
mod error;
mod extract;
mod format;
mod lanes;
mod layout;
mod pack;
mod path_key;
mod positional;
mod priority;
mod progress;
pub mod report;
mod scan;
mod search;
mod statistics;
mod task;
mod win32;
mod workers;

use std::thread;

pub use archive::{Archive, Entry, PackedSize, Selection};
pub use contents::ContentReader;
pub use error::{Error, Failure};
pub use extract::ExtractOptions;
pub use pack::{BLOCK_SIZES, DEFAULT_LEVEL, LEVELS, PackOptions, PackSummary};
pub use priority::Priority;
pub use progress::{Counters, Progress, Stage};
pub use scan::{Scan, SourceFile, scan};
pub use statistics::Statistics;
pub use task::{ExtractTask, Outcome, PackTask, Task};

/// Default number of worker threads: one per logical processor.
pub fn default_threads() -> usize {
	thread::available_parallelism().map_or(1, usize::from)
}

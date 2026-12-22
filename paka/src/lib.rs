//! Paka — a file and directory archiver built for speed.
//!
//! Packing: [`fn@scan`] enumerates the sources, [`Scan::pack`] writes a new archive and
//! [`Scan::add_to`] appends them to an existing one.
//! Reading: [`Archive::open`], then searching ([`Archive::find`]) and extracting
//! ([`Archive::extract`]) or reading single files with a [`ContentReader`]. Every
//! operation reports its course through [`Progress`].
//!
//! A front end runs whole operations as a [`Task`] and shows them with [`report`].

mod archive;
mod archive_path;
mod block;
mod choice;
mod codec;
pub mod colors;
mod contents;
mod disk_gauge;
mod duplicates;
mod encryption;
mod error;
mod extract;
mod format;
#[cfg(test)]
mod lab;
mod ladder;
mod lanes;
mod layout;
mod pace;
mod pack;
mod path_key;
mod positional;
mod priority;
mod probe;
mod progress;
mod regulator;
mod repeats;
pub mod report;
mod resources;
pub mod ribbon;
mod scan;
mod search;
mod similar;
mod statistics;
mod task;
mod tuner;
mod win32;
mod workers;

use std::thread;

pub use archive::{Archive, DirectoryStamp, Entry, Link, Selection};
pub use archive_path::ArchivePath;
pub use choice::Preference;
pub use codec::{CodecSetting, Lzma2Level, ZSTD_LEVELS};
pub use contents::ContentReader;
pub use encryption::Password;
pub use error::{Error, Failure, InvalidInput, IoAction, SkipReason};
pub use extract::{ExistingFiles, ExtractMemory, ExtractOptions};
pub use format::Codec;
pub use pack::{
	AutoCompression, BLOCK_SIZES, Compression, FixedCompression, PackMemory, PackOptions,
	PackSummary,
};
pub use priority::Priority;
pub use progress::{Counters, Progress, SettingUse, Stage, Work};
pub use regulator::Tuning;
pub use scan::{Scan, SourceFile, scan};
pub use statistics::{CodecUse, Statistics};
pub use task::{ExtractTask, Outcome, PackTask, Task};
pub use win32::process_cpu_time;

/// Default number of worker threads: one per logical processor.
pub fn default_threads() -> usize {
	thread::available_parallelism().map_or(1, usize::from)
}

//! Finding the files with the same contents, whose data is stored once.

use std::io::{self, Read};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;

use crate::progress::Progress;
use crate::scan::{Scan, SourceFile};

/// Shorter files are not compared. Comparing means reading a file one more time, and
/// with small files it is opening them that takes the time, while the space their
/// duplicates take is small.
const MIN_LEN: u64 = 64 << 10;

/// What tells the contents of one file from those of another.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Contents {
	len: u64,
	hash: [u8; blake3::OUT_LEN],
	file: u32,
}

/// Which of the scanned files have the same contents.
pub(crate) struct Duplicates {
	/// For every file, the file its data is stored with: the first file with the
	/// same contents, which for most files is the file itself.
	originals: Vec<u32>,
	/// The files stored with another file, ordered by that file and then by number.
	copies: Vec<u32>,
}

impl Duplicates {
	/// For every file, the file its data is stored with.
	pub fn originals(&self) -> &[u32] {
		&self.originals
	}

	/// The other files with the contents of a file that data is stored with.
	pub fn copies(&self, original: u32) -> &[u32] {
		let original_of = |copy: &u32| self.originals[*copy as usize];
		let start = self
			.copies
			.partition_point(|copy| original_of(copy) < original);
		let len = self.copies[start..].partition_point(|copy| original_of(copy) == original);
		&self.copies[start..start + len]
	}
}

/// Finds the files with the same contents by reading the files that may have a
/// duplicate.
pub(crate) fn find(scan: &Scan, threads: usize, progress: &Progress) -> Duplicates {
	let mut originals: Vec<u32> = (0..scan.files().len() as u32).collect();
	let mut contents = hash_candidates(scan, threads, progress);
	contents.sort_unstable();
	for same in contents.chunk_by(|a, b| (a.len, a.hash) == (b.len, b.hash)) {
		for duplicate in &same[1..] {
			originals[duplicate.file as usize] = same[0].file;
		}
	}
	let is_copy = |file: &u32| originals[*file as usize] != *file;
	let mut copies: Vec<u32> = (0..originals.len() as u32).filter(is_copy).collect();
	// A stable sort keeps the files of one original in the order of their numbers.
	copies.sort_by_key(|&copy| originals[copy as usize]);
	Duplicates { originals, copies }
}

/// The files that may have a duplicate: those of a length that another file has too.
fn candidates(files: &[SourceFile]) -> Vec<u32> {
	let len = |file: u32| files[file as usize].size();
	let mut long_enough: Vec<u32> = (0..files.len() as u32)
		.filter(|&file| len(file) >= MIN_LEN)
		.collect();
	long_enough.sort_unstable_by_key(|&file| len(file));
	let same_len = long_enough.chunk_by(|&a, &b| len(a) == len(b));
	same_len
		.filter(|files| files.len() > 1)
		.flatten()
		.copied()
		.collect()
}

fn hash_candidates(scan: &Scan, threads: usize, progress: &Progress) -> Vec<Contents> {
	let candidates = candidates(scan.files());
	let next = AtomicUsize::new(0);
	let hash_remaining = || {
		let mut hashed = Vec::new();
		while !progress.is_cancelled()
			&& let Some(&file) = candidates.get(next.fetch_add(1, Relaxed))
		{
			let source = &scan.files()[file as usize];
			// A file that cannot be read is no duplicate: packing reads it again
			// and reports the failure.
			if let Ok(hash) = hash(scan, source) {
				hashed.push(Contents {
					len: source.size(),
					hash,
					file,
				});
			}
		}
		hashed
	};
	thread::scope(|scope| {
		// Collected so that every worker is started before the first is joined.
		let handles: Vec<_> = (0..threads.min(candidates.len()))
			.map(|_| scope.spawn(hash_remaining))
			.collect();
		let join = |handle: thread::ScopedJoinHandle<Vec<Contents>>| {
			handle.join().expect("a comparing thread panicked")
		};
		handles.into_iter().flat_map(join).collect()
	})
}

/// Hashes the file as the scan found it; a file that has changed since is an error.
fn hash(scan: &Scan, file: &SourceFile) -> io::Result<[u8; blake3::OUT_LEN]> {
	let source = scan.open_unchanged(file)?;
	let mut hasher = blake3::Hasher::new();
	hasher.update_reader(source.take(file.size()))?;
	if hasher.count() != file.size() {
		return Err(io::Error::new(
			io::ErrorKind::UnexpectedEof,
			"the file is shorter than expected",
		));
	}
	Ok(hasher.finalize().into())
}

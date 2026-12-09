//! Finding the files with the same contents, whose data is stored once.

use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use crate::positional::shorter_than_expected;
use crate::progress::Progress;
use crate::scan::{Scan, SourceFile};
use crate::workers;

/// Shorter files are not compared. Comparing means reading a file one more time, and
/// with small files it is opening them that takes the time, while the space their
/// duplicates take is small.
const MIN_LEN: u64 = 64 << 10;
/// The beginning of a file is compared first: files of the same length mostly differ
/// in it, and those are not read further.
const BEGINNING_LEN: u64 = 64 << 10;
/// How much of a file is read at once. Comparing reads past the system's cache,
/// which makes the disks give their most only with large reads: a mebibyte at
/// once gave half as much again as 64 KiB through the cache, while the progress of
/// comparing still moves on while a long file is read.
const READ_LEN: usize = 1 << 20;
/// What reads past the system's cache are aligned to, in the file and in memory:
/// the largest sector of the disks.
const ALIGNMENT: usize = 4096;
const _: () = assert!(BEGINNING_LEN.is_multiple_of(ALIGNMENT as u64));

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

/// Finds the files with the same contents: of the files that share their length
/// with another, reads the beginnings, and the rest of those whose beginnings
/// match another.
pub(crate) fn find(scan: &Scan, threads: usize, progress: &Progress) -> Duplicates {
	let comparing = Comparing {
		scan,
		threads,
		progress,
	};
	let candidates = candidates(scan.files());
	progress.set_bytes_to_compare(candidates.iter().map(|each| comparing.len(each)).sum());
	let alike = comparing.narrow(&candidates, beginning);
	progress.skip_comparing(comparing.rest_bytes(&candidates) - comparing.rest_bytes(&alike));
	let same = comparing.narrow(&alike, rest);
	let mut originals: Vec<u32> = (0..scan.files().len() as u32).collect();
	for group in same.chunk_by(|a, b| a.group == b.group) {
		for duplicate in &group[1..] {
			originals[duplicate.file as usize] = group[0].file;
		}
	}
	let is_copy = |file: &u32| originals[*file as usize] != *file;
	let mut copies: Vec<u32> = (0..originals.len() as u32).filter(is_copy).collect();
	// A stable sort keeps the files of one original in the order of their numbers.
	copies.sort_by_key(|&copy| originals[copy as usize]);
	Duplicates { originals, copies }
}

/// A file that may have a duplicate among the files of its group: those found
/// alike so far.
#[derive(Clone, Copy)]
struct Candidate {
	file: u32,
	group: u32,
}

/// The files that may have a duplicate, each in the group of the files of its
/// length.
fn candidates(files: &[SourceFile]) -> Vec<Candidate> {
	let len = |file: u32| files[file as usize].size();
	let mut long_enough: Vec<u32> = (0..files.len() as u32)
		.filter(|&file| len(file) >= MIN_LEN)
		.collect();
	long_enough.sort_unstable_by_key(|&file| (len(file), file));
	let same_len = long_enough.chunk_by(|&a, &b| len(a) == len(b));
	(0..)
		.zip(same_len.filter(|files| files.len() > 1))
		.flat_map(|(group, files)| files.iter().map(move |&file| Candidate { file, group }))
		.collect()
}

/// The first part of a file `len` bytes long that is compared.
fn beginning(len: u64) -> Range<u64> {
	0..len.min(BEGINNING_LEN)
}

/// The part of a file `len` bytes long compared once its beginning matches.
fn rest(len: u64) -> Range<u64> {
	len.min(BEGINNING_LEN)..len
}

/// Reads the files to compare on the threads, telling how far it got.
struct Comparing<'a> {
	scan: &'a Scan,
	threads: usize,
	progress: &'a Progress,
}

impl Comparing<'_> {
	fn len(&self, candidate: &Candidate) -> u64 {
		self.scan.files()[candidate.file as usize].size()
	}

	/// The bytes of the candidates read once their beginnings match.
	fn rest_bytes(&self, candidates: &[Candidate]) -> u64 {
		let rest_len = |candidate| {
			let part = rest(self.len(candidate));
			part.end - part.start
		};
		candidates.iter().map(rest_len).sum()
	}

	/// Splits the groups of the candidates by what `part` of each holds; leaves out
	/// the files that hold what no other file of their group does, and those that
	/// cannot be read. Returns the groups one after another, the files of each in
	/// the order of their numbers.
	fn narrow(&self, candidates: &[Candidate], part: fn(u64) -> Range<u64>) -> Vec<Candidate> {
		let mut hashed = self.hash_each(candidates, part);
		hashed.sort_unstable_by_key(|(candidate, hash)| (candidate.group, *hash, candidate.file));
		let same =
			hashed.chunk_by(|(a, a_hash), (b, b_hash)| (a.group, a_hash) == (b.group, b_hash));
		(0..)
			.zip(same.filter(|files| files.len() > 1))
			.flat_map(|(group, files)| {
				files.iter().map(move |(candidate, _)| Candidate {
					file: candidate.file,
					group,
				})
			})
			.collect()
	}

	/// Hashes `part` of each candidate on the threads; leaves out the files that
	/// cannot be read.
	fn hash_each(
		&self,
		candidates: &[Candidate],
		part: fn(u64) -> Range<u64>,
	) -> Vec<(Candidate, [u8; blake3::OUT_LEN])> {
		let next = AtomicUsize::new(0);
		let hash_remaining = || {
			let mut reader = Reader {
				comparing: self,
				buffer: AlignedBuffer::new(READ_LEN),
			};
			let mut hashed = Vec::new();
			while !self.progress.is_cancelled()
				&& let Some(&candidate) = candidates.get(next.fetch_add(1, Relaxed))
			{
				let file = &self.scan.files()[candidate.file as usize];
				// A file that cannot be read is no duplicate: packing reads it again
				// and reports the failure.
				if let Ok(hash) = reader.hash(file, part(file.size())) {
					hashed.push((candidate, hash));
				}
			}
			hashed
		};
		let workers = self.threads.min(candidates.len());
		let hashed = workers::run(workers, "a comparing thread panicked", |_| hash_remaining());
		hashed.into_iter().flatten().collect()
	}
}

/// Reads parts of files to compare on one thread.
struct Reader<'a> {
	comparing: &'a Comparing<'a>,
	buffer: AlignedBuffer,
}

impl Reader<'_> {
	/// Hashes the bytes of `range` of the file as the scan found it, counting them
	/// as compared as they are read; a file that has changed since is an error,
	/// and what it leaves unread is not to be compared.
	fn hash(&mut self, file: &SourceFile, range: Range<u64>) -> io::Result<[u8; blake3::OUT_LEN]> {
		let mut hasher = blake3::Hasher::new();
		let hashed = self.hash_into(&mut hasher, file, range.clone());
		let unread = range.end - range.start - hasher.count();
		self.comparing.progress.skip_comparing(unread);
		hashed.map(|()| hasher.finalize().into())
	}

	fn hash_into(
		&mut self,
		hasher: &mut blake3::Hasher,
		file: &SourceFile,
		range: Range<u64>,
	) -> io::Result<()> {
		if range.is_empty() {
			return Ok(());
		}
		let mut source = self.comparing.scan.open_unbuffered_unchanged(file)?;
		source.seek(SeekFrom::Start(range.start))?;
		let len = range.end - range.start;
		while hasher.count() < len {
			// A file of many gigabytes takes long to read.
			if self.comparing.progress.is_cancelled() {
				return Err(io::ErrorKind::Interrupted.into());
			}
			let wanted = (len - hasher.count()).min(READ_LEN as u64) as usize;
			let buffer = self.buffer.covering(wanted);
			let read = source.read(buffer)?;
			// The last sector of the range is read whole; what follows the range in it
			// is not hashed.
			let hashed = read.min(wanted);
			hasher.update(&buffer[..hashed]);
			self.comparing.progress.add_compared(hashed as u64);
			if read < buffer.len() {
				break;
			}
		}
		match hasher.count() == len {
			true => Ok(()),
			false => Err(shorter_than_expected()),
		}
	}
}

/// A buffer whose start is aligned for reads past the system's cache.
struct AlignedBuffer {
	bytes: Vec<u8>,
	start: usize,
}

impl AlignedBuffer {
	fn new(len: usize) -> Self {
		let bytes = vec![0; len + ALIGNMENT];
		let start = bytes.as_ptr().align_offset(ALIGNMENT);
		AlignedBuffer { bytes, start }
	}

	/// The beginning of the buffer that holds `len` bytes, as long as the whole
	/// sectors they take.
	fn covering(&mut self, len: usize) -> &mut [u8] {
		&mut self.bytes[self.start..self.start + len.next_multiple_of(ALIGNMENT)]
	}
}

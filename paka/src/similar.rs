//! The order in which files are stored: files that share contents next to each
//! other, where the compression of a block sees both, however far apart their paths
//! lie; the rest by type, and in the order of their paths within a type.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::duplicates::{BEGINNING_LEN, READ_LEN};
use crate::positional::read_exact_at;
use crate::progress::Progress;
use crate::repeats::{LONGEST_PIECE, PieceKey, finished_pieces, piece_keys};
use crate::scan::Scan;
use crate::workers;

/// A piece found in more files than this, such as a run of zeros, tells nothing of
/// which files are alike.
const MOST_SHARING: usize = 16;
const POISONED: &str = "a thread reading files to order them panicked while holding a lock";

impl Scan {
	/// The numbers of the files in the order of storage. Files of `shared_limit` bytes
	/// and more, which have blocks of their own, come first, so that they do not cut
	/// the shared blocks short. Of the rest, each file is followed by those that share
	/// pieces of contents with it, then by the files that share pieces with those;
	/// the rest go by type, as files of one type are often alike, and keep the order
	/// of their paths within it. The files are read for this on `threads`.
	pub(crate) fn storage_order(
		&self,
		shared_limit: u32,
		threads: usize,
		progress: &Progress,
	) -> Vec<u32> {
		let is_own = |file: u32| self.files()[file as usize].size() >= u64::from(shared_limit);
		let (mut order, mut shared): (Vec<u32>, Vec<u32>) =
			(0..self.files().len() as u32).partition(|&file| is_own(file));
		// The sort is stable, so the files of a type keep the order of their paths.
		shared.sort_by_cached_key(|&file| file_type(self.files()[file as usize].path()));
		let size = |&file: &u32| self.files()[file as usize].size();
		progress.add_bytes_to_arrange(shared.iter().map(size).sum());
		let reading = Reading {
			scan: self,
			files: &shared,
			progress,
			next: AtomicUsize::new(0),
			firsts: Mutex::default(),
		};
		let links = links(&reading.contents(threads));
		order.extend(alike_first(&links).map(|at| shared[at]));
		order
	}
}

/// The extension of a file, whatever its case; none for a file without one.
fn file_type(path: &str) -> Option<String> {
	let extension = Path::new(path).extension()?;
	Some(extension.to_string_lossy().to_lowercase())
}

/// What a file holds, as far as it has to be known to order the files.
#[derive(Clone)]
enum Contents {
	/// The keys of its pieces, each once; none for a file that cannot be read, which
	/// packing reports.
	Pieces(Vec<PieceKey>),
	/// Most likely the same as the file at this place among the files, which has the
	/// same length and beginning: comparing finds later whether it is a copy.
	LikeThatOf(usize),
}

/// Reads the files that share blocks, on several threads.
struct Reading<'a> {
	scan: &'a Scan,
	files: &'a [u32],
	progress: &'a Progress,
	/// The place among the files of the next one to read.
	next: AtomicUsize,
	/// The place of the first file read of every length and beginning.
	firsts: Mutex<HashMap<(u64, blake3::Hash), usize>>,
}

impl Reading<'_> {
	/// The contents of each of the files.
	fn contents(&self, threads: usize) -> Vec<Contents> {
		let read = workers::run(
			threads,
			"a thread reading files to order them panicked",
			|_| self.read_files(),
		);
		let mut contents = vec![Contents::Pieces(Vec::new()); self.files.len()];
		for (at, found) in read.into_iter().flatten() {
			contents[at] = found;
		}
		contents
	}

	/// The contents of the files this thread reads, each with its place.
	fn read_files(&self) -> Vec<(usize, Contents)> {
		let mut found = Vec::new();
		let mut buffer = vec![0; LONGEST_PIECE + READ_LEN];
		loop {
			let at = self.next.fetch_add(1, Relaxed);
			if at >= self.files.len() || self.progress.is_cancelled() {
				return found;
			}
			let file = self.files[at];
			self.progress.file_started(file);
			if let Ok(contents) = self.read(at, &mut buffer) {
				found.push((at, contents));
			}
			self.progress
				.add_arranged_bytes(self.scan.files()[file as usize].size());
		}
	}

	/// Reads the file at a place through `buffer`: whole, unless one of the same
	/// length and beginning was read before.
	fn read(&self, at: usize, buffer: &mut [u8]) -> io::Result<Contents> {
		let source = &self.scan.files()[self.files[at] as usize];
		let file = self.scan.open_unchanged(source)?;
		let beginning_len = source.size().min(BEGINNING_LEN) as usize;
		read_exact_at(&file, 0, &mut buffer[..beginning_len])?;
		if source.size() > BEGINNING_LEN {
			let beginning = (source.size(), blake3::hash(&buffer[..beginning_len]));
			let first = *self
				.firsts
				.lock()
				.expect(POISONED)
				.entry(beginning)
				.or_insert(at);
			if first != at {
				return Ok(Contents::LikeThatOf(first));
			}
		}
		let mut keys = keys_of(&file, source.size(), buffer)?;
		keys.sort_unstable();
		keys.dedup();
		Ok(Contents::Pieces(keys))
	}
}

/// The keys of the pieces of a file of `size` bytes, whose beginning `buffer` holds
/// already. The rest is read through it a part at a time, so that the memory a
/// thread takes does not grow with the file.
fn keys_of(file: &File, size: u64, buffer: &mut [u8]) -> io::Result<Vec<PieceKey>> {
	let mut keys = Vec::new();
	let mut filled = size.min(BEGINNING_LEN) as usize;
	let mut read = filled as u64;
	while read < size {
		let (finished, found) = finished_pieces(&buffer[..filled]);
		keys.extend(found);
		buffer.copy_within(finished..filled, 0);
		filled -= finished;
		let wanted = (size - read).min(READ_LEN as u64) as usize;
		read_exact_at(file, read, &mut buffer[filled..filled + wanted])?;
		read += wanted as u64;
		filled += wanted;
	}
	keys.extend(piece_keys(&buffer[..filled]));
	Ok(keys)
}

/// For every file, the files that share a piece with it or are most likely the
/// same, by their places among the files.
fn links(contents: &[Contents]) -> Vec<Vec<usize>> {
	let mut holders: Vec<(PieceKey, usize)> = Vec::new();
	let mut links = vec![Vec::new(); contents.len()];
	for (at, found) in contents.iter().enumerate() {
		match found {
			Contents::Pieces(keys) => holders.extend(keys.iter().map(|&key| (key, at))),
			&Contents::LikeThatOf(first) => {
				links[at].push(first);
				links[first].push(at);
			}
		}
	}
	holders.sort_unstable();
	for files in holders
		.chunk_by(|one, other| one.0 == other.0)
		.filter(|files| (2..=MOST_SHARING).contains(&files.len()))
	{
		for &(_, at) in files {
			let others = files.iter().map(|&(_, other)| other);
			links[at].extend(others.filter(|&other| other != at));
		}
	}
	for linked in &mut links {
		linked.sort_unstable();
		linked.dedup();
	}
	links
}

/// The places of the files, each followed, breadth first, by the files linked to it
/// that come later in this order; otherwise in their own order.
fn alike_first(links: &[Vec<usize>]) -> impl Iterator<Item = usize> {
	let mut is_placed = vec![false; links.len()];
	let mut order = Vec::with_capacity(links.len());
	for first in 0..links.len() {
		if is_placed[first] {
			continue;
		}
		is_placed[first] = true;
		let mut waiting = VecDeque::from([first]);
		while let Some(at) = waiting.pop_front() {
			order.push(at);
			for &linked in &links[at] {
				if !is_placed[linked] {
					is_placed[linked] = true;
					waiting.push_back(linked);
				}
			}
		}
	}
	order.into_iter()
}

#[cfg(test)]
mod tests {
	use std::fs;
	use std::io::Write;

	use super::*;
	use crate::scan::scan;

	#[test]
	fn a_file_read_in_parts_has_the_pieces_it_has_as_a_whole() {
		let mut data = vec![0; 5 * READ_LEN + 1];
		blake3::Hasher::new().finalize_xof().fill(&mut data);
		let mut file = tempfile::tempfile().expect("a temporary file can be made");
		file.write_all(&data).expect("the file can be written");
		let mut buffer = vec![0; LONGEST_PIECE + READ_LEN];
		let beginning = BEGINNING_LEN as usize;
		buffer[..beginning].copy_from_slice(&data[..beginning]);

		let keys = keys_of(&file, data.len() as u64, &mut buffer);

		assert_eq!(keys.expect("the file can be read"), piece_keys(&data));
	}

	#[test]
	fn files_that_share_nothing_are_stored_by_type_then_by_path() {
		let source = tempfile::tempdir().expect("a temporary folder can be made");
		for name in ["a.txt", "b.rs", "c.TXT", "d.rs", "e"] {
			fs::write(source.path().join(name), name).expect("the file can be written");
		}
		let progress = Progress::new();
		let scan = scan(&[source.path().to_path_buf()], 1, &progress).expect("the folder is read");

		let order = scan.storage_order(u32::MAX, 1, &progress);

		let names: Vec<_> = (order.iter())
			.filter_map(|&file| Path::new(scan.files()[file as usize].path()).file_name())
			.collect();
		assert_eq!(names, ["e", "b.rs", "d.rs", "a.txt", "c.TXT"]);
	}

	#[test]
	fn a_file_is_followed_by_the_files_that_share_pieces_with_it() {
		let links = vec![vec![2], vec![], vec![0, 3], vec![2]];

		let order: Vec<usize> = alike_first(&links).collect();

		assert_eq!(order, [0, 2, 3, 1]);
	}

	#[test]
	fn a_piece_in_too_many_files_links_none_of_them() {
		let common: PieceKey = [7; 16];
		let contents = vec![Contents::Pieces(vec![common]); MOST_SHARING + 1];

		assert!(links(&contents).iter().all(Vec::is_empty));
	}

	#[test]
	fn files_that_share_a_piece_are_linked_both_ways() {
		let contents = [vec![[1; 16]], vec![[2; 16]], vec![[1; 16], [3; 16]]].map(Contents::Pieces);

		assert_eq!(links(&contents), [vec![2], vec![], vec![0]]);
	}

	#[test]
	fn files_most_likely_the_same_are_linked_however_many_they_are() {
		let mut contents = vec![Contents::LikeThatOf(0); MOST_SHARING + 2];
		contents[0] = Contents::Pieces(vec![[1; 16]]);

		let links = links(&contents);

		assert_eq!(links[0], Vec::from_iter(1..contents.len()));
		assert!(links[1..].iter().all(|linked| linked == &[0]));
	}
}

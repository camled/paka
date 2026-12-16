//! The order in which files are stored: files that share contents next to each
//! other, where the compression of a block sees both, however far apart their paths
//! lie; the rest in the order of their paths.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use crate::duplicates::BEGINNING_LEN;
use crate::progress::Progress;
use crate::repeats::{PieceKey, piece_keys};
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
	/// the rest keep the order of their paths, as files of one folder are often
	/// alike. The files are read for this on `threads`.
	pub(crate) fn storage_order(
		&self,
		shared_limit: u32,
		threads: usize,
		progress: &Progress,
	) -> Vec<u32> {
		let is_own = |file: u32| self.files()[file as usize].size() >= u64::from(shared_limit);
		let (mut order, shared): (Vec<u32>, Vec<u32>) =
			(0..self.files().len() as u32).partition(|&file| is_own(file));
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
		let mut data = Vec::new();
		loop {
			let at = self.next.fetch_add(1, Relaxed);
			if at >= self.files.len() || self.progress.is_cancelled() {
				return found;
			}
			let file = self.files[at];
			self.progress.file_started(file);
			if let Ok(contents) = self.read(at, &mut data) {
				found.push((at, contents));
			}
			self.progress
				.add_arranged_bytes(self.scan.files()[file as usize].size());
		}
	}

	/// Reads the file at a place into `data`: whole, unless one of the same length
	/// and beginning was read before.
	fn read(&self, at: usize, data: &mut Vec<u8>) -> io::Result<Contents> {
		let source = &self.scan.files()[self.files[at] as usize];
		let mut file = self.scan.open_unchanged(source)?;
		data.clear();
		file.by_ref().take(BEGINNING_LEN).read_to_end(data)?;
		if source.size() > BEGINNING_LEN {
			let beginning = (source.size(), blake3::hash(data));
			let first = *self
				.firsts
				.lock()
				.expect(POISONED)
				.entry(beginning)
				.or_insert(at);
			if first != at {
				return Ok(Contents::LikeThatOf(first));
			}
			file.read_to_end(data)?;
		}
		let mut keys = piece_keys(data);
		keys.sort_unstable();
		keys.dedup();
		Ok(Contents::Pieces(keys))
	}
}

/// For every file, the files that share a piece with it or are most likely the
/// same, by their places among the files.
fn links(contents: &[Contents]) -> Vec<Vec<usize>> {
	let mut holders: HashMap<PieceKey, Vec<usize>> = HashMap::new();
	let mut links = vec![Vec::new(); contents.len()];
	for (at, found) in contents.iter().enumerate() {
		match found {
			Contents::Pieces(keys) => {
				for &key in keys {
					holders.entry(key).or_default().push(at);
				}
			}
			&Contents::LikeThatOf(first) => {
				links[at].push(first);
				links[first].push(at);
			}
		}
	}
	for files in holders
		.values()
		.filter(|files| (2..=MOST_SHARING).contains(&files.len()))
	{
		for &at in files {
			links[at].extend(files.iter().filter(|&&other| other != at));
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
	use super::*;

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

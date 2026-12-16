//! The order in which files are stored: files that share contents next to each
//! other, where the compression of a block sees both, however far apart their paths
//! lie; the rest in the order of their paths.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use crate::progress::Progress;
use crate::repeats::{PieceKey, piece_keys};
use crate::scan::Scan;
use crate::workers;

/// A piece found in more files than this, such as a run of zeros, tells nothing of
/// which files are alike.
const MOST_SHARING: usize = 16;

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
		let pieces = self.piece_keys_of(&shared, threads, progress);
		order.extend(alike_first(&links(&pieces)).map(|at| shared[at]));
		order
	}

	/// The keys of the pieces of each of the files, each key once; none for a file
	/// that cannot be read, which packing reports.
	fn piece_keys_of(
		&self,
		files: &[u32],
		threads: usize,
		progress: &Progress,
	) -> Vec<Vec<PieceKey>> {
		let next = AtomicUsize::new(0);
		let read = workers::run(
			threads,
			"a thread reading files to order them panicked",
			|_| {
				let mut found = Vec::new();
				let mut data = Vec::new();
				loop {
					let at = next.fetch_add(1, Relaxed);
					if at >= files.len() || progress.is_cancelled() {
						return found;
					}
					let source = &self.files()[files[at] as usize];
					progress.file_started(files[at]);
					data.clear();
					let opened = self.open_unchanged(source);
					if opened
						.and_then(|mut file| file.read_to_end(&mut data))
						.is_ok()
					{
						let mut keys = piece_keys(&data);
						keys.sort_unstable();
						keys.dedup();
						found.push((at, keys));
					}
					progress.add_arranged_bytes(source.size());
				}
			},
		);
		let mut pieces = vec![Vec::new(); files.len()];
		for (at, keys) in read.into_iter().flatten() {
			pieces[at] = keys;
		}
		pieces
	}
}

/// For every file, the files that share a piece with it, by their places among
/// the files.
fn links(pieces: &[Vec<PieceKey>]) -> Vec<Vec<usize>> {
	let mut holders: HashMap<PieceKey, Vec<usize>> = HashMap::new();
	for (at, keys) in pieces.iter().enumerate() {
		for &key in keys {
			holders.entry(key).or_default().push(at);
		}
	}
	let mut links = vec![Vec::new(); pieces.len()];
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
		let pieces = vec![vec![common]; MOST_SHARING + 1];

		assert!(links(&pieces).iter().all(Vec::is_empty));
	}

	#[test]
	fn files_that_share_a_piece_are_linked_both_ways() {
		let pieces = vec![vec![[1; 16]], vec![[2; 16]], vec![[1; 16], [3; 16]]];

		assert_eq!(links(&pieces), [vec![2], vec![], vec![0]]);
	}
}

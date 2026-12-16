//! Finding the files with the same contents, whose data is stored once.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::mpsc::Sender;
use std::sync::{Condvar, Mutex};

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
pub(crate) const BEGINNING_LEN: u64 = 64 << 10;
/// How much of a file is read at once. Comparing reads past the system's cache,
/// which makes the disks give their most only with large reads: a mebibyte at
/// once gave half as much again as 64 KiB through the cache, while the progress of
/// comparing still moves on while a long file is read.
const READ_LEN: usize = 1 << 20;
/// What reads past the system's cache are aligned to, in the file and in memory:
/// the largest sector of the disks.
const ALIGNMENT: usize = 4096;
const _: () = assert!(BEGINNING_LEN.is_multiple_of(ALIGNMENT as u64));
const POISONED: &str = "a comparing thread panicked while holding a lock";

type Hash = [u8; blake3::OUT_LEN];

/// The file whose data a file is stored with: the first file of the same contents,
/// which for most files is the file itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Verdict {
	pub file: u32,
	pub original: u32,
}

impl Verdict {
	/// The verdict on a file that holds what no other file does.
	fn own(file: u32) -> Self {
		Verdict {
			file,
			original: file,
		}
	}
}

/// The files that may have a duplicate: those long enough to compare that share
/// their length with another, in groups of the files of one length, each in the
/// order of their numbers.
pub(crate) struct Candidates(Vec<Vec<u32>>);

impl Candidates {
	/// The files that may have a duplicate, by number.
	pub fn files(&self) -> impl Iterator<Item = u32> + '_ {
		self.0.iter().flatten().copied()
	}

	/// The bytes of the files that are copies if the files of every length hold the
	/// same: those of every group but one file.
	pub fn most_copies(&self, scan: &Scan) -> u64 {
		let spare =
			|group: &Vec<u32>| (group.len() as u64 - 1) * scan.files()[group[0] as usize].size();
		self.0.iter().map(spare).sum()
	}

	/// The groups in the order of the earliest `rank` of their files.
	pub fn ordered_by(mut self, rank: impl Fn(u32) -> u32) -> Self {
		self.0
			.sort_by_cached_key(|group| group.iter().map(|&file| rank(file)).min());
		self
	}
}

/// The files that may have a duplicate among the scanned ones.
pub(crate) fn candidates(scan: &Scan) -> Candidates {
	let files = scan.files();
	let len = |file: u32| files[file as usize].size();
	let mut long_enough: Vec<u32> = (0..files.len() as u32)
		.filter(|&file| len(file) >= MIN_LEN)
		.collect();
	long_enough.sort_unstable_by_key(|&file| (len(file), file));
	let same_len = long_enough.chunk_by(|&a, &b| len(a) == len(b));
	Candidates(
		same_len
			.filter(|files| files.len() > 1)
			.map(<[u32]>::to_vec)
			.collect(),
	)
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
pub(crate) struct Comparing<'a> {
	pub scan: &'a Scan,
	pub threads: usize,
	pub progress: &'a Progress,
}

impl Comparing<'_> {
	/// Finds the files with the same contents among the candidates, one group
	/// after another in their order: reads the beginnings of the files of a group,
	/// and the rest of those whose beginnings match another. Sends the verdicts on
	/// the files of each group once they are compared.
	///
	/// A file that cannot be read is no duplicate: packing reads it again and
	/// reports the failure.
	pub fn compare(&self, candidates: &Candidates, verdicts: &Sender<Vec<Verdict>>) {
		let groups = &candidates.0;
		let schedule = Schedule::new(groups);
		let workers = self.threads.min(groups.iter().map(Vec::len).sum());
		workers::run(workers, "a comparing thread panicked", |_| {
			let mut reader = Reader {
				comparing: self,
				buffer: AlignedBuffer::new(READ_LEN),
			};
			while let Some(task) = schedule.next(self.progress) {
				let file = &self.scan.files()[task.file as usize];
				let hash = reader.hash(file, task.part.range(file.size())).ok();
				if let Some(settled) = schedule.record(task, hash) {
					// Packing that stopped takes no more verdicts.
					let _ = verdicts.send(settled);
				}
			}
		});
	}
}

/// The part of a file a task hashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
	Beginning,
	Rest,
}

impl Part {
	fn range(self, len: u64) -> Range<u64> {
		match self {
			Part::Beginning => beginning(len),
			Part::Rest => rest(len),
		}
	}
}

/// A part of a file to hash, of the group with the given position: the tasks of
/// earlier groups come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Task {
	group: usize,
	part: Part,
	file: u32,
}

/// What is known of the files of a group of one length so far.
#[derive(Default)]
struct Group {
	/// The parts handed out and not hashed yet.
	pending: usize,
	beginnings: Vec<(u32, Hash)>,
	rests: Vec<(u32, Hash)>,
	verdicts: Vec<Verdict>,
}

impl Group {
	/// Takes in the hash of a part of a file, if it could be read; a file that could
	/// not is no duplicate.
	fn take_in(&mut self, task: Task, hash: Option<Hash>) {
		self.pending -= 1;
		match (task.part, hash) {
			(Part::Beginning, Some(hash)) => self.beginnings.push((task.file, hash)),
			(Part::Rest, Some(hash)) => self.rests.push((task.file, hash)),
			(_, None) => self.verdicts.push(Verdict::own(task.file)),
		}
	}

	/// Once the beginnings are hashed: the files whose beginnings match another
	/// file's, whose rests are to be hashed. The others hold what no other file
	/// does.
	fn alike(&mut self) -> Vec<u32> {
		self.beginnings
			.sort_unstable_by_key(|&(file, hash)| (hash, file));
		let mut alike = Vec::new();
		for same in self.beginnings.chunk_by(|a, b| a.1 == b.1) {
			match same {
				[(file, _)] => self.verdicts.push(Verdict::own(*file)),
				_ => alike.extend(same.iter().map(|&(file, _)| file)),
			}
		}
		// For the lookup of the beginning of each file once the rests are hashed.
		self.beginnings.sort_unstable_by_key(|&(file, _)| file);
		alike
	}

	/// Once the rests are hashed: every file of the same beginning and rest as
	/// another is stored with the first of them.
	fn settle(&mut self) -> Vec<Verdict> {
		let beginning = |file: u32| {
			let at = self
				.beginnings
				.binary_search_by_key(&file, |&(each, _)| each)
				.expect("a file with its rest hashed had its beginning hashed");
			self.beginnings[at].1
		};
		let mut keyed: Vec<_> = self
			.rests
			.iter()
			.map(|&(file, rest)| ((beginning(file), rest), file))
			.collect();
		keyed.sort_unstable();
		for same in keyed.chunk_by(|a, b| a.0 == b.0) {
			let original = same[0].1;
			let verdict = |&(_, file): &(_, u32)| Verdict { file, original };
			self.verdicts.extend(same.iter().map(verdict));
		}
		std::mem::take(&mut self.verdicts)
	}
}

/// Hands out the parts of the files to hash, those of earlier groups first, and
/// gathers their hashes.
struct Schedule {
	state: Mutex<ScheduleState>,
	/// Signalled when a task is recorded: it may have brought more tasks, or ended
	/// the work.
	recorded: Condvar,
}

struct ScheduleState {
	tasks: BinaryHeap<Reverse<Task>>,
	groups: Vec<Group>,
	/// The tasks handed out and not recorded yet.
	in_progress: usize,
}

impl Schedule {
	/// The beginnings of the files of every group to hash.
	fn new(groups: &[Vec<u32>]) -> Self {
		let tasks = groups
			.iter()
			.enumerate()
			.flat_map(|(group, files)| {
				files.iter().map(move |&file| {
					Reverse(Task {
						group,
						part: Part::Beginning,
						file,
					})
				})
			})
			.collect();
		let state = groups
			.iter()
			.map(|files| Group {
				pending: files.len(),
				..Group::default()
			})
			.collect();
		Schedule {
			state: Mutex::new(ScheduleState {
				tasks,
				groups: state,
				in_progress: 0,
			}),
			recorded: Condvar::new(),
		}
	}

	/// The next part to hash; waits while the parts handed out may bring more.
	/// `None` once every part is hashed, or comparing is cancelled.
	fn next(&self, progress: &Progress) -> Option<Task> {
		let mut state = self.state.lock().expect(POISONED);
		loop {
			if progress.is_cancelled() {
				return None;
			}
			if let Some(Reverse(task)) = state.tasks.pop() {
				state.in_progress += 1;
				return Some(task);
			}
			if state.in_progress == 0 {
				return None;
			}
			state = self.recorded.wait(state).expect(POISONED);
		}
	}

	/// Takes in the hash of a part; the verdicts on the files of its group once
	/// they are all compared.
	fn record(&self, task: Task, hash: Option<Hash>) -> Option<Vec<Verdict>> {
		let mut state = self.state.lock().expect(POISONED);
		state.in_progress -= 1;
		let state = &mut *state;
		let group = &mut state.groups[task.group];
		group.take_in(task, hash);
		let settled = match (group.pending, task.part) {
			(0, Part::Beginning) => {
				let alike = group.alike();
				group.pending = alike.len();
				state.tasks.extend(alike.into_iter().map(|file| {
					Reverse(Task {
						part: Part::Rest,
						file,
						..task
					})
				}));
				(group.pending == 0).then(|| std::mem::take(&mut group.verdicts))
			}
			(0, Part::Rest) => Some(group.settle()),
			_ => None,
		};
		self.recorded.notify_all();
		settled
	}
}

/// Reads parts of files to compare on one thread.
struct Reader<'a> {
	comparing: &'a Comparing<'a>,
	buffer: AlignedBuffer,
}

impl Reader<'_> {
	/// Hashes the bytes of `range` of the file as the scan found it; a file that
	/// has changed since is an error.
	fn hash(&mut self, file: &SourceFile, range: Range<u64>) -> io::Result<[u8; blake3::OUT_LEN]> {
		let mut hasher = blake3::Hasher::new();
		self.hash_into(&mut hasher, file, range)
			.map(|()| hasher.finalize().into())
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

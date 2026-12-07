//! Measures compression settings on a range of a file, the way Paka packs it: the
//! range is cut into blocks that the threads compress one at a time.
//!
//! `cargo run --release --example ladder -- <file> <offset MB> <length MB> <block MB> <setting>...`
//!
//! A setting is `zstd:<level>`, `zstd:<level>:long`, or
//! `lzma:<fast|normal>:<hc3|hc4|bt2|bt3|bt4>:<dictionary MB>:<nice length>:<depth>`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use liblzma::stream::{Action, Check, Filters, LzmaOptions, MatchFinder, Mode, Status, Stream};

const MB: usize = 1 << 20;

fn main() {
	let arguments: Vec<String> = std::env::args().skip(1).collect();
	let [path, offset, length, block, settings @ ..] = arguments.as_slice() else {
		panic!("usage: ladder <file> <offset MB> <length MB> <block MB> <setting>...");
	};
	let data = read_range(path, megabytes(offset), megabytes(length));
	let block_len = megabytes(block);
	let blocks: Vec<&[u8]> = data.chunks(block_len).collect();
	let threads = std::thread::available_parallelism().unwrap().get();
	println!(
		"{} MB in {} blocks of {block} MB, {threads} threads",
		data.len() / MB,
		blocks.len()
	);
	println!(
		"probe (zstd 1 on 4 slices of 64 KB): {:.2}%",
		100.0 * probe(&blocks)
	);
	for text in settings {
		let setting = Setting::parse(text, block_len);
		measure(&setting, text, &blocks, threads);
	}
}

/// What Paka's probe measures before it picks a setting: Zstandard level 1 on four
/// slices of 64 KB spread over each block.
fn probe(blocks: &[&[u8]]) -> f64 {
	const SLICE: usize = 64 << 10;
	let mut compressor = zstd::bulk::Compressor::new(1).unwrap();
	let (mut raw, mut packed) = (0, 0);
	for block in blocks {
		let last = block.len().saturating_sub(SLICE);
		for slice in 0..4 {
			let start = last * slice / 3;
			let part = &block[start..(start + SLICE).min(block.len())];
			raw += part.len();
			packed += compressor.compress(part).unwrap().len();
		}
	}
	packed as f64 / raw as f64
}

fn megabytes(text: &str) -> usize {
	text.parse::<usize>().expect("a number of megabytes") * MB
}

fn read_range(path: &str, offset: usize, length: usize) -> Vec<u8> {
	let mut file = File::open(path).unwrap();
	file.seek(SeekFrom::Start(offset as u64)).unwrap();
	let mut data = Vec::with_capacity(length);
	file.take(length as u64).read_to_end(&mut data).unwrap();
	data
}

fn measure(setting: &Setting, name: &str, blocks: &[&[u8]], threads: usize) {
	let raw: usize = blocks.iter().map(|block| block.len()).sum();
	let started = Instant::now();
	let (packed, encode_time) = parallel(blocks, threads, |block| setting.encode(block));
	let wall = started.elapsed();
	let packed_refs: Vec<&[u8]> = packed.iter().map(Vec::as_slice).collect();
	let started = Instant::now();
	let largest = blocks.iter().map(|block| block.len()).max().unwrap_or(0);
	let (unpacked, decode_time) = parallel(&packed_refs, threads, |frame| {
		setting.decode(frame, largest)
	});
	let decode_wall = started.elapsed();
	assert!(
		unpacked.iter().zip(blocks).all(|(a, b)| a == b),
		"{name}: round trip failed"
	);
	let size: usize = packed.iter().map(Vec::len).sum();
	let megabytes = raw as f64 / MB as f64;
	println!(
		"{name:32} {:6.2}%  pack {:7.0} MB/s ({:5.0}/thread)  unpack {:7.0} MB/s ({:5.0}/thread)  peak {:5} MB",
		100.0 * size as f64 / raw as f64,
		megabytes / wall.as_secs_f64(),
		megabytes / encode_time.as_secs_f64(),
		megabytes / decode_wall.as_secs_f64(),
		megabytes / decode_time.as_secs_f64(),
		peak_memory() / MB,
	);
}

/// Runs `work` on every item on `threads` threads; gives the results in order and
/// the time all the threads spent in `work`.
fn parallel(
	items: &[&[u8]],
	threads: usize,
	work: impl Fn(&[u8]) -> Vec<u8> + Sync,
) -> (Vec<Vec<u8>>, Duration) {
	let next = AtomicUsize::new(0);
	let mut done: Vec<(usize, Vec<u8>, Duration)> = std::thread::scope(|scope| {
		let handles: Vec<_> = (0..threads)
			.map(|_| {
				scope.spawn(|| {
					let mut done = Vec::new();
					loop {
						let index = next.fetch_add(1, Ordering::Relaxed);
						let Some(item) = items.get(index) else { break };
						let started = Instant::now();
						let result = work(item);
						done.push((index, result, started.elapsed()));
					}
					done
				})
			})
			.collect();
		handles
			.into_iter()
			.flat_map(|handle| handle.join().unwrap())
			.collect()
	});
	done.sort_by_key(|(index, ..)| *index);
	let busy = done.iter().map(|(.., time)| *time).sum();
	(
		done.into_iter().map(|(_, result, _)| result).collect(),
		busy,
	)
}

enum Setting {
	Zstd { level: i32, window_log: Option<u32> },
	Lzma(LzmaSetting),
}

struct LzmaSetting {
	fast: bool,
	finder: String,
	dictionary: u32,
	nice: u32,
	depth: u32,
}

impl LzmaSetting {
	fn options(&self) -> LzmaOptions {
		let mut options = LzmaOptions::new_preset(6).unwrap();
		options
			.mode(if self.fast { Mode::Fast } else { Mode::Normal })
			.match_finder(match self.finder.as_str() {
				"hc3" => MatchFinder::HashChain3,
				"hc4" => MatchFinder::HashChain4,
				"bt2" => MatchFinder::BinaryTree2,
				"bt3" => MatchFinder::BinaryTree3,
				_ => MatchFinder::BinaryTree4,
			})
			.dict_size(self.dictionary)
			.nice_len(self.nice)
			.depth(self.depth);
		options
	}
}

impl Setting {
	fn parse(text: &str, block_len: usize) -> Setting {
		let parts: Vec<&str> = text.split(':').collect();
		match parts.as_slice() {
			["zstd", level] => Setting::Zstd {
				level: level.parse().unwrap(),
				window_log: None,
			},
			["zstd", level, "long"] => Setting::Zstd {
				level: level.parse().unwrap(),
				window_log: Some(block_len.next_power_of_two().trailing_zeros()),
			},
			["lzma", mode, finder, dictionary, nice, depth] => Setting::Lzma(LzmaSetting {
				fast: *mode == "fast",
				finder: finder.to_string(),
				dictionary: (dictionary.parse::<usize>().unwrap() * MB).min(block_len) as u32,
				nice: nice.parse().unwrap(),
				depth: depth.parse().unwrap(),
			}),
			_ => panic!("unknown setting {text}"),
		}
	}

	fn encode(&self, raw: &[u8]) -> Vec<u8> {
		match self {
			Setting::Zstd { level, window_log } => {
				let mut compressor = zstd::bulk::Compressor::new(*level).unwrap();
				compressor
					.set_parameter(zstd::zstd_safe::CParameter::ChecksumFlag(true))
					.unwrap();
				if let Some(log) = window_log {
					compressor
						.set_parameter(zstd::zstd_safe::CParameter::WindowLog(*log))
						.unwrap();
					compressor
						.set_parameter(zstd::zstd_safe::CParameter::EnableLongDistanceMatching(
							true,
						))
						.unwrap();
				}
				compressor.compress(raw).unwrap()
			}
			Setting::Lzma(setting) => {
				let mut filters = Filters::new();
				filters.lzma2(&setting.options());
				let mut stream = Stream::new_stream_encoder(&filters, Check::Crc64).unwrap();
				let mut out = Vec::with_capacity(raw.len() + raw.len() / 16 + 4096);
				let status = stream.process_vec(raw, &mut out, Action::Finish).unwrap();
				assert!(
					matches!(status, Status::StreamEnd),
					"the output buffer was too small"
				);
				out
			}
		}
	}

	fn decode(&self, frame: &[u8], capacity: usize) -> Vec<u8> {
		match self {
			Setting::Zstd { .. } => zstd::bulk::decompress(frame, capacity).unwrap(),
			Setting::Lzma(_) => {
				let mut stream = Stream::new_stream_decoder(u64::MAX, 0).unwrap();
				let mut out = Vec::with_capacity(capacity);
				loop {
					let status = stream
						.process_vec(&frame[stream.total_in() as usize..], &mut out, Action::Run)
						.unwrap();
					if matches!(status, Status::StreamEnd) {
						break out;
					}
					out.reserve(out.capacity());
				}
			}
		}
	}
}

fn peak_memory() -> usize {
	use windows_sys::Win32::System::ProcessStatus::{
		K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
	};
	use windows_sys::Win32::System::Threading::GetCurrentProcess;
	let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
	counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
	// SAFETY: the counters are as large as their cb field says.
	unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
	counters.PeakPagefileUsage
}

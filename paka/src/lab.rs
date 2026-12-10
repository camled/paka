//! The laboratory of the automatic choice: measures every rung on every block of a
//! file, and replays the tuner on the measurements. Run by hand:
//!
//! `$env:PAKA_LAB_SOURCE='<file>'; $env:PAKA_LAB_TABLE='<table.csv>'; cargo test --release -p paka lab::measure -- --ignored --nocapture`
//!
//! `$env:PAKA_LAB_TABLE='<table.csv>'; cargo test --release -p paka lab::replay -- --ignored --nocapture`

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zstd::bulk::Compressor;

use crate::choice::Preference;
use crate::codec::{Encoder, packed_bound};
use crate::disk_gauge::{DiskGauge, DiskSpeed, Moment};
use crate::ladder::{LADDER, Rung};
use crate::lanes::{Lanes, even_starts};
use crate::positional::read_exact_at;
use crate::probe::Probe;
use crate::progress::{BlockReport, Progress};
use crate::tuner::{Advice, Learned, Measurement, Tuner};

const BLOCK_LEN: usize = 64 << 20;
/// The strongest rung is measured on every this many blocks: it takes the longest.
const STRONGEST_EVERY: usize = 4;
/// The ways of probing a block compared: how many slices of how many bytes.
const PROBES: [(usize, usize); 3] = [(4, 64 << 10), (64, 16 << 10), (256, 16 << 10)];

/// A block measured: what the probes found and what every rung made of it.
#[derive(Clone, Debug)]
struct Row {
	len: usize,
	probes: [f64; PROBES.len()],
	/// The size and the seconds of one thread of every rung; none where not measured.
	rungs: Vec<Option<(usize, f64)>>,
}

fn variable(name: &str) -> String {
	std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

#[test]
#[ignore = "measures a file given by hand, for minutes"]
fn measure() {
	let threads = crate::default_threads();
	let source = Source::open(&variable("PAKA_LAB_SOURCE"));
	let mut table = BufWriter::new(File::create(variable("PAKA_LAB_TABLE")).unwrap());
	write_header(&mut table);
	for row in measure_blocks(&source, threads) {
		write_row(&mut table, &row);
	}
}

/// The file measured, read in blocks of [`BLOCK_LEN`].
struct Source {
	file: File,
	len: u64,
}

impl Source {
	fn open(path: &str) -> Self {
		let file = File::open(path).unwrap();
		let len = file.metadata().unwrap().len();
		Source { file, len }
	}

	fn block_count(&self) -> usize {
		self.len.div_ceil(BLOCK_LEN as u64) as usize
	}

	/// Reads a block into `buffer`, of [`BLOCK_LEN`] bytes; the last may be shorter.
	fn read<'b>(&self, block: usize, buffer: &'b mut [u8]) -> &'b [u8] {
		let position = (block * BLOCK_LEN) as u64;
		let len = (self.len - position).min(BLOCK_LEN as u64) as usize;
		read_exact_at(&self.file, position, &mut buffer[..len]).unwrap();
		&buffer[..len]
	}
}

/// Measures every rung on the blocks of the file, one rung after another over all
/// of the file on all the threads at once: as when every thread packs with the same
/// rung, which share the memory bus alike, and keep busy to the end, as in packing;
/// rungs measured on a few blocks at a time make the threads that finish first
/// leave the others faster. As in packing, every thread reads its block and probes
/// it before it compresses it, while the other threads compress theirs.
fn measure_blocks(source: &Source, threads: usize) -> Vec<Row> {
	let started = Instant::now();
	let blocks: Vec<usize> = (0..source.block_count()).collect();
	let mut rows: Vec<Row> = blocks
		.iter()
		.map(|_| Row {
			len: 0,
			probes: [0.0; PROBES.len()],
			rungs: vec![None; LADDER.len()],
		})
		.collect();
	for (block, (len, found)) in on_every_block(source, &blocks, threads, || {
		|raw: &[u8]| (raw.len(), probes(raw))
	}) {
		rows[block].len = len;
		rows[block].probes = found;
	}
	let progress = Progress::new();
	for (rung, ladder) in LADDER.iter().enumerate() {
		let chosen: Vec<usize> = blocks
			.iter()
			.copied()
			.filter(|block| rung + 1 < LADDER.len() || block.is_multiple_of(STRONGEST_EVERY))
			.collect();
		let measured = on_every_block(source, &chosen, threads, || {
			let mut probe = Probe::new().unwrap();
			let mut encoder = Encoder::new(BLOCK_LEN, &progress).unwrap();
			let mut packed = vec![0; packed_bound(BLOCK_LEN)];
			move |raw: &[u8]| {
				// Only for the load packing puts on the memory beside the codec: the
				// table holds the probes of the first pass.
				probe.compressibility(raw).unwrap();
				let started = Instant::now();
				let size = encoder.encode(ladder.setting, raw, &mut packed).unwrap();
				(size, started.elapsed().as_secs_f64())
			}
		});
		for (block, measurement) in measured {
			rows[block].rungs[rung] = Some(measurement);
		}
		eprintln!(
			"{}, {:.0} s",
			ladder.setting,
			started.elapsed().as_secs_f64()
		);
	}
	rows
}

/// Reads the blocks on `threads` at once, each thread its next block into a buffer
/// of its own, and hands every block read to the work `start` gives the thread.
fn on_every_block<T: Send, W: FnMut(&[u8]) -> T>(
	source: &Source,
	blocks: &[usize],
	threads: usize,
	start: impl Fn() -> W + Sync,
) -> Vec<(usize, T)> {
	let results = Mutex::new(Vec::new());
	let next = AtomicUsize::new(0);
	std::thread::scope(|scope| {
		for _ in 0..threads {
			scope.spawn(|| {
				let mut work = start();
				let mut buffer = vec![0; BLOCK_LEN];
				while let Some(&block) = blocks.get(next.fetch_add(1, Ordering::Relaxed)) {
					let result = work(source.read(block, &mut buffer));
					results.lock().unwrap().push((block, result));
				}
			});
		}
	});
	results.into_inner().unwrap()
}

fn probes(block: &[u8]) -> [f64; PROBES.len()] {
	let mut compressor = Compressor::new(1).unwrap();
	PROBES.map(|(count, len)| {
		let len = len.min(block.len());
		let last_start = block.len() - len;
		let (mut raw, mut packed) = (0, 0);
		for slice in 0..count {
			let start = last_start * slice / (count - 1).max(1);
			let part = &block[start..start + len];
			raw += part.len();
			packed += compressor.compress(part).unwrap().len();
		}
		packed as f64 / raw.max(1) as f64
	})
}

fn write_header(table: &mut impl Write) {
	write!(table, "len").unwrap();
	for (count, len) in PROBES {
		write!(table, ",probe {count}x{}K", len >> 10).unwrap();
	}
	for rung in &LADDER {
		let name = column_name(rung);
		write!(table, ",{name} size,{name} seconds").unwrap();
	}
	writeln!(table).unwrap();
}

fn write_row(table: &mut impl Write, row: &Row) {
	write!(table, "{}", row.len).unwrap();
	for probe in row.probes {
		write!(table, ",{probe:.5}").unwrap();
	}
	for rung in &row.rungs {
		match rung {
			Some((size, seconds)) => write!(table, ",{size},{seconds:.4}").unwrap(),
			None => write!(table, ",,").unwrap(),
		}
	}
	writeln!(table).unwrap();
}

/// The name of a rung in the table, which has no comma in it.
fn column_name(rung: &crate::ladder::Rung) -> String {
	rung.setting.to_string().replace(',', "")
}

/// Reads the table; the rungs of the ladder are looked up by name, so that a table
/// measured on more rungs serves.
fn read_table() -> Vec<Row> {
	let mut lines = BufReader::new(File::open(variable("PAKA_LAB_TABLE")).unwrap()).lines();
	let header = lines.next().unwrap().unwrap();
	let columns: Vec<usize> = LADDER
		.iter()
		.map(|rung| {
			let size = format!("{} size", column_name(rung));
			header.split(',').position(|column| column == size).unwrap()
		})
		.collect();
	lines
		.map(|line| {
			let line = line.unwrap();
			let fields: Vec<&str> = line.split(',').collect();
			let probes = std::array::from_fn(|probe| fields[1 + probe].parse().unwrap());
			let rungs = columns
				.iter()
				.map(|&column| match &fields[column..column + 2] {
					[size, seconds] if !size.is_empty() => {
						Some((size.parse().unwrap(), seconds.parse().unwrap()))
					}
					_ => None,
				})
				.collect();
			Row {
				len: fields[0].parse().unwrap(),
				probes,
				rungs,
			}
		})
		.collect()
}

/// The bytes a second the disk reads the source at, unless `PAKA_LAB_DISK` says.
const DISK_SPEED: f64 = 5e9;
/// The bytes a second one thread reads at, however fast the disk, unless
/// `PAKA_LAB_THREAD_READ` says.
const THREAD_READ_SPEED: f64 = 330e6;
/// The bounds of the classes of blocks by what the probe found, for the best a
/// choice from the probe alone could do.
const PROBE_CLASSES: [f64; 9] = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.7, 0.95];

#[test]
#[ignore = "replays a table measured by hand"]
fn replay() {
	let lab = Lab::from_environment();
	let raw: usize = lab.rows.iter().map(|row| row.len).sum();
	println!(
		"{} blocks, {:.1} GB, {} threads, probe {:?}",
		lab.rows.len(),
		raw as f64 / 1e9,
		lab.threads,
		PROBES[lab.probe]
	);
	lab.print_fit();
	let fixed: Vec<Outcome> = (0..LADDER.len())
		.map(|rung| lab.run(&mut Fixed(rung)))
		.collect();
	for (rung, outcome) in fixed.iter().enumerate() {
		println!(
			"{:40} {}",
			LADDER[rung].setting.to_string(),
			outcome.describe(raw, 0.0)
		);
	}
	for preference in Preference::ALL {
		let rate = preference.rate();
		let allowed = preference.rungs().len();
		let best_fixed = (0..allowed)
			.min_by(|&a, &b| fixed[a].cost(rate).total_cmp(&fixed[b].cost(rate)))
			.unwrap();
		let mut tuner = Tuner::new(
			preference,
			preference.rungs(),
			lab.threads,
			raw as u64,
			None,
		);
		let auto = lab.run(&mut tuner);
		println!("== {preference}");
		println!(
			"{:40} {}",
			format!("best fixed: {}", LADDER[best_fixed].setting),
			fixed[best_fixed].describe(raw, rate)
		);
		println!("{:40} {}", "auto", auto.describe(raw, rate));
		println!("{:40} {}", "", auto.shares(raw));
		lab.print_learned(&tuner, allowed);
		let probe_oracle = lab.run(&mut Planned(lab.probe_oracle(allowed, rate)));
		println!(
			"{:40} {}",
			"oracle of the probe",
			probe_oracle.describe(raw, rate)
		);
		println!("{:40} {}", "", probe_oracle.shares(raw));
		let block_oracle = lab.run(&mut Planned(lab.block_oracle(allowed, rate)));
		println!(
			"{:40} {}",
			"oracle of every block",
			block_oracle.describe(raw, rate)
		);
		println!("{:40} {}", "", block_oracle.shares(raw));
	}
}

#[test]
#[ignore = "sweeps the rates over a table measured by hand"]
fn sweep() {
	let lab = Lab::from_environment();
	let raw: usize = lab.rows.iter().map(|row| row.len).sum();
	let allowed = LADDER.len() - 1;
	for megabytes in [
		400.0, 200.0, 120.0, 80.0, 60.0, 40.0, 30.0, 20.0, 15.0, 10.0, 7.0, 5.0, 3.0, 2.0, 1.0,
		0.5, 0.3,
	] {
		let rate = megabytes * 1e6;
		let probe = lab.run(&mut Planned(lab.probe_oracle(allowed, rate)));
		let block = lab.run(&mut Planned(lab.block_oracle(allowed, rate)));
		println!("{megabytes:6.1} MB  probe {}", probe.describe(raw, rate));
		println!("{:10}      {}", "", probe.shares(raw));
		println!("{:10}  block {}", "", block.describe(raw, rate));
	}
}

impl Lab {
	/// For every class of blocks, what the tuner learned of the rungs beside what
	/// the table holds: the geometric means of the size and time ratios.
	fn print_learned(&self, tuner: &Tuner, allowed: usize) {
		let mut classes: Vec<Vec<&Row>> = vec![Vec::new(); PROBE_CLASSES.len() + 1];
		for row in &self.rows {
			let compressibility = row.probes[self.probe];
			classes[PROBE_CLASSES.partition_point(|&bound| bound < compressibility)].push(row);
		}
		for rows in classes.iter().filter(|rows| !rows.is_empty()) {
			let mean_c =
				rows.iter().map(|row| row.probes[self.probe]).sum::<f64>() / rows.len() as f64;
			let Learned {
				rung,
				budget,
				ratios: learned,
			} = tuner.learned(mean_c);
			print!(
				"c {mean_c:.2} x{:3} rung {rung:?} budget {budget:.1e}:",
				rows.len()
			);
			for (index, &(size, time)) in learned.iter().take(allowed).enumerate() {
				let truth = |pick: fn(&Rung, &Row, f64, (usize, f64)) -> f64| {
					let logs: Vec<f64> = rows
						.iter()
						.filter_map(|row| {
							let c = row.probes[self.probe];
							row.rungs[index]
								.map(|measured| pick(&LADDER[index], row, c, measured).ln())
						})
						.collect();
					(logs.iter().sum::<f64>() / logs.len().max(1) as f64).exp()
				};
				let true_size =
					truth(|rung, row, c, (size, _)| size as f64 / row.len as f64 / rung.size(c));
				let true_time = truth(|rung, row, c, (_, seconds)| {
					seconds / row.len as f64 / rung.encode_seconds(c)
				});
				print!("  {size:.2}/{true_size:.2} {time:.2}/{true_time:.2}");
			}
			println!();
		}
	}
}

struct Lab {
	rows: Vec<Row>,
	threads: usize,
	disk_speed: f64,
	thread_read_speed: f64,
	/// How many of the blocks read first come from the system's cache, past the disk.
	cached: usize,
	/// The bytes a second the archive takes, one block at a time.
	write_speed: f64,
	/// Which of the [`PROBES`] the choice sees.
	probe: usize,
}

impl Lab {
	/// The table of `PAKA_LAB_TABLE`, packed as the other variables say.
	fn from_environment() -> Self {
		let setting = |name: &str, default: f64| {
			std::env::var(name).map_or(default, |value| value.parse().unwrap())
		};
		Lab {
			rows: with_strongest_everywhere(read_table()),
			threads: crate::default_threads(),
			disk_speed: setting("PAKA_LAB_DISK", DISK_SPEED),
			thread_read_speed: setting("PAKA_LAB_THREAD_READ", THREAD_READ_SPEED),
			cached: setting("PAKA_LAB_CACHED", 0.0) as usize,
			write_speed: setting("PAKA_LAB_WRITE", f64::INFINITY),
			probe: setting("PAKA_LAB_PROBE", 1.0) as usize,
		}
	}
}

/// Picks the rung of each block and learns from what came of it.
trait Picker {
	fn pick(&mut self, block: usize, raw_len: u64, compressibility: f64) -> Advice;
	fn learn(&mut self, advice: Advice, trial: &Trial);

	/// Whether packing measures the disks for the picker on the first reads.
	fn learns_disk(&self) -> bool {
		false
	}

	fn learn_disk(&mut self, _: DiskSpeed) {}
}

/// What came of a block: of the rung picked, of the trial if any, and of packing.
struct Trial {
	own: Measurement,
	trial: Option<Measurement>,
	report: BlockReport,
}

/// The same rung for every block.
struct Fixed(usize);

impl Picker for Fixed {
	fn pick(&mut self, _: usize, _: u64, compressibility: f64) -> Advice {
		Advice {
			rung: self.0,
			trial: None,
			compressibility,
			moved: false,
		}
	}

	fn learn(&mut self, _: Advice, _: &Trial) {}
}

impl Picker for Tuner {
	fn pick(&mut self, _: usize, raw_len: u64, compressibility: f64) -> Advice {
		self.advise(raw_len, compressibility)
	}

	fn learn(&mut self, advice: Advice, trial: &Trial) {
		self.record(advice, trial.own, trial.trial, &trial.report);
	}

	fn learns_disk(&self) -> bool {
		true
	}

	fn learn_disk(&mut self, disk: DiskSpeed) {
		Tuner::learn_disk(self, disk);
	}
}

/// The rungs planned for the blocks.
struct Planned(Vec<usize>);

impl Picker for Planned {
	fn pick(&mut self, block: usize, _: u64, compressibility: f64) -> Advice {
		Advice {
			rung: self.0[block],
			trial: None,
			compressibility,
			moved: false,
		}
	}

	fn learn(&mut self, _: Advice, _: &Trial) {}
}

/// What packing the table came to.
#[derive(Default)]
struct Outcome {
	packed: f64,
	pack_seconds: f64,
	decode_seconds: f64,
	/// The raw bytes every rung took.
	uses: [f64; LADDER.len()],
	trials: usize,
	/// The seconds of one thread the trials took.
	trial_seconds: f64,
	/// The seconds the last block finished after the one before.
	tail_seconds: f64,
}

impl Outcome {
	/// What the choice weighs: the size and the time at the rate.
	fn cost(&self, rate: f64) -> f64 {
		self.packed + rate * (self.pack_seconds + self.decode_seconds)
	}

	fn describe(&self, raw: usize, rate: f64) -> String {
		format!(
			"{:6.2}%  pack {:6.1} s  unpack {:5.1} s  cost {:6.3} GB",
			100.0 * self.packed / raw as f64,
			self.pack_seconds,
			self.decode_seconds,
			self.cost(rate) / 1e9
		)
	}

	fn shares(&self, raw: usize) -> String {
		let shares: Vec<String> = self
			.uses
			.iter()
			.map(|bytes| format!("{:3.0}", 100.0 * bytes / raw as f64))
			.collect();
		format!(
			"{}  trials {} of {:.1} s a thread, tail {:.1} s",
			shares.join(" "),
			self.trials,
			self.trial_seconds,
			self.tail_seconds
		)
	}

	fn add(&mut self, row: &Row, rung: usize, threads: usize) {
		let (size, seconds) = row.rungs[rung].unwrap();
		self.packed += size as f64;
		self.pack_seconds += seconds / threads as f64;
		self.decode_seconds += row.len as f64 / LADDER[rung].decode_speed / threads as f64;
		self.uses[rung] += row.len as f64;
	}
}

/// Books the archive for a write of `seconds` from `ready` on, in the first gap
/// of `writes` it fits in: the archive takes one block at a time. Tells when the
/// write ends.
fn book_write(writes: &mut Vec<(f64, f64)>, ready: f64, seconds: f64) -> f64 {
	let mut start = ready;
	let mut index = writes.partition_point(|&(_, end)| end <= ready);
	while let Some(&(busy_start, busy_end)) = writes.get(index) {
		if start + seconds <= busy_start {
			break;
		}
		start = start.max(busy_end);
		index += 1;
	}
	writes.insert(index, (start, start + seconds));
	start + seconds
}

impl Lab {
	/// Packs the table as Paka does: every thread reads its next block from the one
	/// disk, has the rung picked, compresses it and writes it to the archive, one
	/// block at a time; the picker learns of every block once it is done.
	fn run(&self, picker: &mut dyn Picker) -> Outcome {
		let mut lanes = vec![0.0_f64; self.threads];
		let starts: Vec<usize> = even_starts(self.threads, self.rows.len()).collect();
		let order = Lanes::new(&starts, self.rows.len());
		let mut disk = 0.0_f64;
		let mut writes = Vec::new();
		let mut claimed = 0;
		let mut pending: Vec<(f64, Advice, Trial)> = Vec::new();
		let mut outcome = Outcome::default();
		// The gate of packing: the first lane reads its first block alone, the others
		// read theirs once it is in.
		let mut gauge =
			(picker.learns_disk() && self.threads > 1).then(|| DiskGauge::new(self.threads));
		let mut first_reads = vec![true; self.threads];
		let started = Instant::now();
		// Reading takes the processors no time.
		let at = |seconds: f64| Moment {
			instant: started + Duration::from_secs_f64(seconds),
			cpu_time: Duration::ZERO,
		};
		loop {
			let (lane, &free) = lanes
				.iter()
				.enumerate()
				.min_by(|a, b| a.1.total_cmp(b.1))
				.unwrap();
			let Some(index) = order.claim(lane) else {
				break;
			};
			let row = &self.rows[index];
			let read_alone = free + row.len as f64 / self.thread_read_speed;
			let ready = if claimed < self.cached {
				read_alone
			} else {
				disk = free.max(disk) + row.len as f64 / self.disk_speed;
				disk.max(read_alone)
			};
			claimed += 1;
			if let Some(gauge) = gauge.as_mut().filter(|_| first_reads[lane]) {
				first_reads[lane] = false;
				if lane == 0 {
					gauge.read_alone(row.len as u64, Duration::from_secs_f64(ready - free));
					gauge.open(at(ready));
					lanes[1..].fill(ready);
				} else if let Some(disk) = gauge.read_in_round(row.len as u64, at(ready)) {
					picker.learn_disk(disk);
				}
			}
			pending.sort_by(|a, b| a.0.total_cmp(&b.0));
			let done = pending.partition_point(|(finish, ..)| *finish <= ready);
			for (_, advice, trial) in pending.drain(..done) {
				picker.learn(advice, &trial);
			}
			let advice = picker.pick(index, row.len as u64, row.probes[self.probe]);
			let measure = |rung: usize| {
				let (size, seconds) = row.rungs[rung].unwrap();
				Measurement {
					packed_bytes: size as u64,
					codec_time: Duration::from_secs_f64(seconds),
				}
			};
			let own = measure(advice.rung);
			let trial = advice.trial.map(measure);
			if let Some(trial) = trial {
				outcome.trials += 1;
				outcome.trial_seconds += trial.codec_time.as_secs_f64();
			}
			let (kept_rung, kept) = match (advice.trial, trial) {
				(Some(other), Some(trial)) if trial.packed_bytes < own.packed_bytes => {
					(other, trial)
				}
				_ => (advice.rung, own),
			};
			let codec_time =
				own.codec_time + trial.map_or(Duration::ZERO, |trial| trial.codec_time);
			let compressed = ready + codec_time.as_secs_f64();
			let own_write_time = kept.packed_bytes as f64 / self.write_speed;
			let finish = book_write(&mut writes, compressed, own_write_time);
			lanes[lane] = finish;
			outcome.add(row, kept_rung, self.threads);
			pending.push((
				finish,
				advice,
				Trial {
					own,
					trial,
					report: BlockReport {
						bytes: row.len as u64,
						packed_bytes: kept.packed_bytes,
						read_time: Duration::from_secs_f64(ready - free),
						codec_time,
						write_time: Duration::from_secs_f64(finish - compressed),
						own_write_time: Duration::from_secs_f64(own_write_time),
						read_end: Duration::from_secs_f64(ready),
						..BlockReport::default()
					},
				},
			));
		}
		lanes.sort_by(f64::total_cmp);
		outcome.pack_seconds = lanes[lanes.len() - 1];
		outcome.tail_seconds = lanes[lanes.len() - 1] - lanes[lanes.len() - 2];
		outcome
	}

	/// The cost of a block packed with a rung, as the choice weighs it, but for its
	/// writing.
	fn block_cost(&self, row: &Row, rung: usize, rate: f64) -> f64 {
		let (size, seconds) = row.rungs[rung].unwrap();
		let decode = row.len as f64 / LADDER[rung].decode_speed;
		size as f64 + rate * (seconds + decode) / self.threads as f64
	}

	/// The rung best for every block, of the first `allowed`.
	fn block_oracle(&self, allowed: usize, rate: f64) -> Vec<usize> {
		self.rows
			.iter()
			.map(|row| {
				(0..allowed)
					.min_by(|&a, &b| {
						self.block_cost(row, a, rate)
							.total_cmp(&self.block_cost(row, b, rate))
					})
					.unwrap()
			})
			.collect()
	}

	/// Every class of blocks by the probe with the rung best for the class: the best
	/// a choice from the probe alone could do.
	fn probe_oracle(&self, allowed: usize, rate: f64) -> Vec<usize> {
		let class =
			|row: &Row| PROBE_CLASSES.partition_point(|&bound| bound < row.probes[self.probe]);
		let best: Vec<usize> = (0..=PROBE_CLASSES.len())
			.map(|which| {
				let cost = |rung: usize| -> f64 {
					self.rows
						.iter()
						.filter(|row| class(row) == which)
						.map(|row| self.block_cost(row, rung, rate))
						.sum()
				};
				(0..allowed)
					.min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
					.unwrap()
			})
			.collect();
		self.rows.iter().map(|row| best[class(row)]).collect()
	}

	/// How well every probe tells the size every rung makes: R² of their logarithms.
	fn print_fit(&self) {
		for (probe, (count, len)) in PROBES.iter().enumerate() {
			let fits: Vec<String> = (0..LADDER.len())
				.map(|rung| {
					let points: Vec<(f64, f64)> = self
						.rows
						.iter()
						.filter_map(|row| {
							let (size, _) = row.rungs[rung]?;
							Some((row.probes[probe].ln(), (size as f64 / row.len as f64).ln()))
						})
						.collect();
					format!("{:.3}", determination(&points))
				})
				.collect();
			println!("R² probe {count}x{}K: {}", len >> 10, fits.join(" "));
		}
	}
}

/// R² of a straight line through the points.
fn determination(points: &[(f64, f64)]) -> f64 {
	let count = points.len() as f64;
	let mean_x = points.iter().map(|p| p.0).sum::<f64>() / count;
	let mean_y = points.iter().map(|p| p.1).sum::<f64>() / count;
	let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
	for (x, y) in points {
		xy += (x - mean_x) * (y - mean_y);
		xx += (x - mean_x).powi(2);
		yy += (y - mean_y).powi(2);
	}
	xy * xy / (xx * yy)
}

/// Fills in the strongest rung where it was not measured, from the rung below it
/// scaled as the two compare where both were.
fn with_strongest_everywhere(mut rows: Vec<Row>) -> Vec<Row> {
	let strongest = LADDER.len() - 1;
	let (mut sizes, mut times) = ((0.0, 0.0), (0.0, 0.0));
	for row in &rows {
		if let (Some((size, seconds)), Some((below_size, below_seconds))) =
			(row.rungs[strongest], row.rungs[strongest - 1])
		{
			sizes = (sizes.0 + size as f64, sizes.1 + below_size as f64);
			times = (times.0 + seconds, times.1 + below_seconds);
		}
	}
	for row in &mut rows {
		if row.rungs[strongest].is_none() {
			let (size, seconds) = row.rungs[strongest - 1].unwrap();
			row.rungs[strongest] = Some((
				(size as f64 * sizes.0 / sizes.1) as usize,
				seconds * times.0 / times.1,
			));
		}
	}
	rows
}

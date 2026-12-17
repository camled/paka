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
use crate::disk_gauge::DiskSpeed;
use crate::ladder::{LADDER, Rung};
use crate::lanes::{Lanes, even_starts};
use crate::positional::read_exact_at;
use crate::probe::Probe;
use crate::progress::{BlockReport, Progress};
use crate::tuner::{
	Advice, CLASS_COUNT, FAST_RATE, Headway, Learned, Measurement, Tuner, class_of,
};

const BLOCK_LEN: usize = 128 << 20;
/// The ways of probing a block compared: how many slices of how many bytes.
const PROBES: [(usize, usize); 3] = [(4, 64 << 10), (64, 16 << 10), (256, 16 << 10)];

/// A block measured: what the probes found and what every rung made of it.
#[derive(Clone, Debug)]
struct Row {
	len: usize,
	probes: [f64; PROBES.len()],
	/// The size and the seconds of one thread of every rung.
	rungs: Vec<(usize, f64)>,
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
			rungs: vec![(0, 0.0); LADDER.len()],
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
		let measured = on_every_block(source, &blocks, threads, || {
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
			rows[block].rungs[rung] = measurement;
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
	for (size, seconds) in &row.rungs {
		write!(table, ",{size},{seconds:.4}").unwrap();
	}
	writeln!(table).unwrap();
}

/// The name of a rung in the table, which has no comma in it.
fn column_name(rung: &crate::ladder::Rung) -> String {
	rung.setting.to_string().replace(',', "")
}

/// Reads the table; the rungs of the ladder are looked up by name, so that a table
/// measured on more rungs serves.
fn read_table(path: &str) -> Vec<Row> {
	let mut lines = BufReader::new(File::open(path).unwrap()).lines();
	let header = lines.next().unwrap().unwrap();
	let columns: Vec<usize> = LADDER
		.iter()
		.map(|rung| {
			let size = format!("{} size", column_name(rung));
			header
				.split(',')
				.position(|column| column == size)
				.unwrap_or_else(|| panic!("no {size} in {path}: measure the table again"))
		})
		.collect();
	lines
		.map(|line| {
			let line = line.unwrap();
			let fields: Vec<&str> = line.split(',').collect();
			let probes = std::array::from_fn(|probe| fields[1 + probe].parse().unwrap());
			let rungs = columns
				.iter()
				.map(|&column| {
					let (size, seconds) = (fields[column], fields[column + 1]);
					(size.parse().unwrap(), seconds.parse().unwrap())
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
/// The percent by which the automatic choice may cost more than the best fixed
/// rung: less is within what repeated packing of the same data differs by.
const COST_TOLERANCE: f64 = 1.0;
/// The percent by which the automatic choice may take longer than the fastest
/// fixed rung under the fast preference.
const TIME_TOLERANCE: f64 = 3.0;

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
	let mut autos = Vec::new();
	for preference in Preference::ALL {
		let mut tuner = Tuner::new(preference, lab.threads, raw as u64, None);
		let auto = lab.run(&mut tuner);
		println!("== {preference}");
		println!("{:40} {}", "auto", auto.describe(raw, 0.0));
		println!("{:40} {}", "", auto.shares(raw));
		lab.print_learned(&tuner);
		if let Some(rate) = end_rate(preference, lab.threads) {
			lab.print_verdict(preference, rate, &fixed, &auto);
		}
		autos.push(auto);
	}
	let [fast, .., strong] = &autos[..] else {
		unreachable!("the fast preference and the strong one");
	};
	for (preference, auto) in Preference::ALL.iter().zip(&autos) {
		println!(
			"{preference:8} saves {:4.0}% of what strong saves over fast, in {:6.1} s",
			100.0 * (fast.packed - auto.packed) / (fast.packed - strong.packed),
			auto.pack_seconds
		);
	}
}

/// Where the tables are packed in [`survey`]: on how many threads of a machine how
/// many times slower, the data repeated and its blocks joined how many times, read
/// and written at how many bytes a second.
struct Scene {
	name: &'static str,
	threads: usize,
	slowness: f64,
	/// How many times slower yet Zstandard and LZMA2 are than measuring the pace
	/// before packing tells: what else runs on the machine takes them unevenly.
	untold_slowness: [f64; 2],
	repeats: usize,
	joined: usize,
	disk_speed: f64,
	write_speed: f64,
}

const PLAIN: Scene = Scene {
	name: "24 threads",
	threads: 24,
	slowness: 1.0,
	untold_slowness: [1.0; 2],
	repeats: 1,
	joined: 1,
	disk_speed: DISK_SPEED,
	write_speed: f64::INFINITY,
};

const SCENES: [Scene; 11] = [
	PLAIN,
	Scene {
		name: "data x4",
		repeats: 4,
		..PLAIN
	},
	Scene {
		name: "data x4, blocks x2",
		repeats: 4,
		joined: 2,
		..PLAIN
	},
	Scene {
		name: "data x16",
		repeats: 16,
		..PLAIN
	},
	Scene {
		name: "8 threads 3x slower",
		threads: 8,
		slowness: 3.0,
		..PLAIN
	},
	Scene {
		name: "4 threads, data x4",
		threads: 4,
		repeats: 4,
		..PLAIN
	},
	Scene {
		name: "32 threads 2x faster, data x4",
		threads: 32,
		slowness: 0.5,
		repeats: 4,
		..PLAIN
	},
	Scene {
		name: "source 150 MB/s, data x4",
		repeats: 4,
		disk_speed: 150e6,
		..PLAIN
	},
	Scene {
		name: "archive 100 MB/s, data x4",
		repeats: 4,
		write_speed: 100e6,
		..PLAIN
	},
	Scene {
		name: "busy machine",
		slowness: 1.45,
		untold_slowness: [1.7, 3.4],
		..PLAIN
	},
	Scene {
		name: "busy machine, data x4",
		slowness: 1.45,
		untold_slowness: [1.7, 3.4],
		repeats: 4,
		..PLAIN
	},
];

impl Scene {
	/// The rows of a table as the scene packs them.
	fn rows(&self, table: &[Row]) -> Vec<Row> {
		let repeated: Vec<&Row> = (0..self.repeats).flat_map(|_| table).collect();
		repeated
			.chunks(self.joined)
			.map(|rows| {
				let len: usize = rows.iter().map(|row| row.len).sum();
				let mean = |probe: usize| {
					rows.iter()
						.map(|row| row.probes[probe] * row.len as f64)
						.sum::<f64>()
						/ len as f64
				};
				Row {
					len,
					probes: std::array::from_fn(mean),
					rungs: (0..LADDER.len())
						.map(|rung| {
							let size = rows.iter().map(|row| row.rungs[rung].0).sum();
							let seconds: f64 = rows.iter().map(|row| row.rungs[rung].1).sum();
							let is_lzma2 =
								matches!(LADDER[rung].setting, crate::CodecSetting::Lzma2(_));
							let untold = self.untold_slowness[usize::from(is_lzma2)];
							(size, seconds * self.slowness * untold)
						})
						.collect(),
				}
			})
			.collect()
	}
}

/// The seconds a mix of fixed rungs takes to reach `packed` bytes: between the
/// two rungs around it no other mix beats, or of the fastest rung that small.
fn mixed_seconds(fixed: &[Outcome], packed: f64) -> f64 {
	let mut hull: Vec<&Outcome> = Vec::new();
	for outcome in fixed {
		if hull
			.last()
			.is_some_and(|last| outcome.packed >= last.packed)
		{
			continue;
		}
		while let [.., before, last] = hull[..]
			&& (before.packed - last.packed) * (outcome.pack_seconds - last.pack_seconds)
				<= (last.packed - outcome.packed) * (last.pack_seconds - before.pack_seconds)
		{
			hull.pop();
		}
		hull.push(outcome);
	}
	let Some(above) = hull.iter().position(|outcome| outcome.packed <= packed) else {
		return f64::INFINITY;
	};
	let Some(below) = above.checked_sub(1) else {
		return hull[0].pack_seconds;
	};
	let (fast, strong) = (hull[below], hull[above]);
	let share = (fast.packed - packed) / (fast.packed - strong.packed);
	fast.pack_seconds + share * (strong.pack_seconds - fast.pack_seconds)
}

#[test]
#[ignore = "replays every table of a folder measured by hand"]
fn survey() {
	let folder = variable("PAKA_LAB_TABLES");
	let mut tables: Vec<_> = std::fs::read_dir(&folder)
		.unwrap()
		.map(|entry| entry.unwrap().path())
		.filter(|path| path.extension().is_some_and(|extension| extension == "csv"))
		.collect();
	tables.sort();
	for path in tables {
		let table = read_table(path.to_str().unwrap());
		let stem = path.file_stem().unwrap().to_str().unwrap();
		for scene in &SCENES {
			let title = format!("{stem} | {}", scene.name);
			if std::env::var("PAKA_LAB_ONLY").is_ok_and(|only| !title.contains(&only)) {
				continue;
			}
			let lab = Lab {
				rows: scene.rows(&table),
				threads: scene.threads,
				disk_speed: scene.disk_speed,
				thread_read_speed: THREAD_READ_SPEED,
				cached: 0,
				write_speed: scene.write_speed,
				feed: Feed {
					start: f64::INFINITY,
					speed: f64::INFINITY,
					end: f64::INFINITY,
				},
				probe: 1,
				pace: scene.slowness,
			};
			lab.print_survey(&title);
		}
	}
}

impl Lab {
	/// One line for every preference: what it came to, where between the fast and
	/// the strong one, and beside the mix of fixed rungs of the same size.
	fn print_survey(&self, title: &str) {
		let raw: usize = self.rows.iter().map(|row| row.len).sum();
		let fixed: Vec<Outcome> = (0..LADDER.len())
			.map(|rung| self.run(&mut Fixed(rung)))
			.collect();
		let autos: Vec<Outcome> = Preference::ALL
			.iter()
			.map(|&preference| {
				self.run(&mut Tuner::new(preference, self.threads, raw as u64, None))
			})
			.collect();
		let fixed_line: Vec<String> = fixed
			.iter()
			.map(|outcome| {
				format!(
					"{:.2}%/{:.0}s",
					100.0 * outcome.packed / raw as f64,
					outcome.pack_seconds
				)
			})
			.collect();
		println!(
			"## {title} | {} blocks | fixed {}",
			self.rows.len(),
			fixed_line.join(" ")
		);
		let (fast, strong) = (&autos[0], &autos[autos.len() - 1]);
		for (preference, auto) in Preference::ALL.iter().zip(&autos) {
			let mixed = mixed_seconds(&fixed, auto.packed);
			println!(
				"{preference:7} {:6.2}% {:7.1} s  at {:4.0}%  busy {:4.1}  tail {:5.1} s  mix of fixed {:7.1} s ({:+4.0}%)  {}",
				100.0 * auto.packed / raw as f64,
				auto.pack_seconds,
				100.0 * (fast.packed - auto.packed) / (fast.packed - strong.packed),
				auto.busy_seconds / auto.pack_seconds,
				auto.tail_seconds,
				mixed,
				100.0 * (auto.pack_seconds / mixed - 1.0),
				auto.uses
					.iter()
					.map(|bytes| format!("{:3.0}", 100.0 * bytes / raw as f64))
					.collect::<Vec<_>>()
					.join(" "),
			);
		}
	}
}

/// The bytes a second of packing on `threads` has to save under a preference
/// that prices the second.
fn end_rate(preference: Preference, threads: usize) -> Option<f64> {
	let rate = match preference {
		Preference::FAST => FAST_RATE,
		Preference::STRONG => preference.strong_rate(),
		_ => return None,
	};
	Some(rate * threads as f64)
}

#[test]
#[ignore = "sweeps the rates over a table measured by hand"]
fn sweep() {
	let lab = Lab::from_environment();
	let raw: usize = lab.rows.iter().map(|row| row.len).sum();
	for megabytes in [
		400.0, 200.0, 120.0, 80.0, 60.0, 40.0, 30.0, 20.0, 15.0, 10.0, 7.0, 5.0, 3.0, 2.0, 1.0,
		0.5, 0.3,
	] {
		let rate = megabytes * 1e6;
		let probe = lab.run(&mut Planned(lab.probe_oracle(rate)));
		let block = lab.run(&mut Planned(lab.block_oracle(rate)));
		println!("{megabytes:6.1} MB  probe {}", probe.describe(raw, rate));
		println!("{:10}      {}", "", probe.shares(raw));
		println!("{:10}  block {}", "", block.describe(raw, rate));
	}
}

impl Lab {
	/// The automatic choice of a preference that prices the second at `rate`
	/// beside the best fixed rung and the choices that know the blocks beforehand.
	fn print_verdict(&self, preference: Preference, rate: f64, fixed: &[Outcome], auto: &Outcome) {
		let raw: usize = self.rows.iter().map(|row| row.len).sum();
		let best_fixed = (0..LADDER.len())
			.min_by(|&a, &b| fixed[a].cost(rate).total_cmp(&fixed[b].cost(rate)))
			.unwrap();
		println!(
			"{:40} {}",
			format!("best fixed: {}", LADDER[best_fixed].setting),
			fixed[best_fixed].describe(raw, rate)
		);
		println!("{:40} {}", "auto at its price", auto.describe(raw, rate));
		println!(
			"{:40} {}",
			"verdict",
			verdict(preference, rate, fixed, auto)
		);
		for (name, plan) in [
			("oracle of the probe", self.probe_oracle(rate)),
			("oracle of every block", self.block_oracle(rate)),
		] {
			let oracle = self.run(&mut Planned(plan));
			println!("{name:40} {}", oracle.describe(raw, rate));
			println!("{:40} {}", "", oracle.shares(raw));
		}
	}

	/// For every class of blocks, what the tuner learned of the rungs beside what
	/// the table holds: the geometric means of the size and time ratios.
	fn print_learned(&self, tuner: &Tuner) {
		let mut classes: Vec<Vec<&Row>> = vec![Vec::new(); CLASS_COUNT];
		for row in &self.rows {
			classes[class_of(row.probes[self.probe])].push(row);
		}
		for rows in classes.iter().filter(|rows| !rows.is_empty()) {
			let mean_c =
				rows.iter().map(|row| row.probes[self.probe]).sum::<f64>() / rows.len() as f64;
			let Learned {
				ends,
				budget,
				ratios: learned,
			} = tuner.learned(mean_c);
			print!(
				"c {mean_c:.2} x{:3} ends {ends:?} budget {budget:.1e}:",
				rows.len()
			);
			for (index, &(size, time)) in learned.iter().enumerate() {
				let truth = |pick: fn(&Rung, &Row, f64, (usize, f64)) -> f64| {
					let logs: Vec<f64> = rows
						.iter()
						.map(|row| {
							let c = row.probes[self.probe];
							pick(&LADDER[index], row, c, row.rungs[index]).ln()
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
	/// When planning hands the blocks out.
	feed: Feed,
	/// Which of the [`PROBES`] the choice sees.
	probe: usize,
	/// The time compressing takes over that of the table, as measured before
	/// packing.
	pace: f64,
}

/// How planning hands the blocks out while comparing settles which files are
/// copies of others: `PAKA_LAB_FEED_START` bytes at once, a block for every thread
/// unless it says, then `PAKA_LAB_FEED` bytes a second, and the rest once comparing
/// ends, `PAKA_LAB_FEED_END` seconds in. Unless they say, every block at once.
struct Feed {
	start: f64,
	speed: f64,
	end: f64,
}

impl Feed {
	/// When the block that ends `bytes` into the data is handed out.
	fn handed_out(&self, bytes: f64) -> f64 {
		((bytes - self.start).max(0.0) / self.speed).min(self.end)
	}
}

impl Lab {
	/// The table of `PAKA_LAB_TABLE`, packed as the other variables say.
	fn from_environment() -> Self {
		let setting = |name: &str, default: f64| {
			std::env::var(name).map_or(default, |value| value.parse().unwrap())
		};
		let threads = crate::default_threads();
		Lab {
			rows: read_table(&variable("PAKA_LAB_TABLE")),
			threads,
			disk_speed: setting("PAKA_LAB_DISK", DISK_SPEED),
			thread_read_speed: setting("PAKA_LAB_THREAD_READ", THREAD_READ_SPEED),
			cached: setting("PAKA_LAB_CACHED", 0.0) as usize,
			write_speed: setting("PAKA_LAB_WRITE", f64::INFINITY),
			feed: Feed {
				start: setting("PAKA_LAB_FEED_START", (threads * BLOCK_LEN) as f64),
				speed: setting("PAKA_LAB_FEED", f64::INFINITY),
				end: setting("PAKA_LAB_FEED_END", f64::INFINITY),
			},
			probe: setting("PAKA_LAB_PROBE", 1.0) as usize,
			pace: 1.0,
		}
	}
}

/// Picks the rung of each block and learns from what came of it.
trait Picker {
	fn pick(
		&mut self,
		block: usize,
		raw_len: u64,
		compressibility: f64,
		read_end: Duration,
	) -> Advice;
	fn learn(&mut self, advice: Advice, trial: &Trial);

	/// Whether packing measures the disks for the picker.
	fn learns_disk(&self) -> bool {
		false
	}

	fn learn_disk(&mut self, _: DiskSpeed) {}

	fn learn_pace(&mut self, _: f64) {}

	fn learn_headway(&mut self, _: &mut Advice, _: u64, _: Headway) {}

	fn unnoticed_trial(&self, _: &Advice, _: u64, _: Measurement) -> Option<usize> {
		None
	}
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
	fn pick(&mut self, _: usize, _: u64, compressibility: f64, _: Duration) -> Advice {
		Advice::settled(self.0, compressibility)
	}

	fn learn(&mut self, _: Advice, _: &Trial) {}
}

impl Picker for Tuner {
	fn pick(&mut self, _: usize, raw_len: u64, compressibility: f64, read_end: Duration) -> Advice {
		self.advise(raw_len, compressibility, read_end)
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

	fn learn_pace(&mut self, pace: f64) {
		Tuner::learn_pace(self, pace);
	}

	fn learn_headway(&mut self, advice: &mut Advice, raw_len: u64, headway: Headway) {
		Tuner::learn_headway(self, advice, raw_len, headway);
	}

	fn unnoticed_trial(&self, advice: &Advice, raw_len: u64, own: Measurement) -> Option<usize> {
		Tuner::unnoticed_trial(self, advice, raw_len, own)
	}
}

/// The rungs planned for the blocks.
struct Planned(Vec<usize>);

impl Picker for Planned {
	fn pick(&mut self, block: usize, _: u64, compressibility: f64, _: Duration) -> Advice {
		Advice::settled(self.0[block], compressibility)
	}

	fn learn(&mut self, _: Advice, _: &Trial) {}
}

/// The shares of a block at which it tells how far compressing it got.
const HEADWAY_SHARES: [f64; 4] = [1.0 / 16.0, 1.0 / 8.0, 1.0 / 4.0, 1.0 / 2.0];

/// A block a thread is at.
#[derive(Clone, Copy)]
struct Job {
	index: usize,
	/// When the thread was free for the block, handed it out, and had it read.
	free: f64,
	handed_out: f64,
	own_read_seconds: f64,
	ready: f64,
	advice: Advice,
	/// When compressing with the rung of the advice started.
	started: f64,
	/// The seconds compressing took with a rung given up.
	lost: f64,
	/// How many times the block told how far it got.
	checks: usize,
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
	/// The blocks compressed again with a faster rung.
	redone: usize,
	/// The seconds of one thread the trials took.
	trial_seconds: f64,
	/// The seconds the last block finished after the one before.
	tail_seconds: f64,
	/// The seconds the threads read, compressed and wrote, without their waiting
	/// for planning, the disk and the archive.
	busy_seconds: f64,
}

/// Whether the automatic choice is as good as the best fixed rung it may take: by
/// what the choice weighs, and under the fast preference by the time as well.
fn verdict(preference: Preference, rate: f64, fixed: &[Outcome], auto: &Outcome) -> String {
	let least = |of: &dyn Fn(&Outcome) -> f64| fixed.iter().map(of).fold(f64::INFINITY, f64::min);
	let percent_over = |value: f64, least: f64| 100.0 * (value / least - 1.0);
	let cost = percent_over(auto.cost(rate), least(&|outcome| outcome.cost(rate)));
	let time = percent_over(auto.pack_seconds, least(&|outcome| outcome.pack_seconds));
	let passes =
		cost <= COST_TOLERANCE && (preference != Preference::FAST || time <= TIME_TOLERANCE);
	format!(
		"{}: cost {cost:+.1}% of the best fixed, time {time:+.1}% of the fastest fixed",
		if passes { "PASS" } else { "FAIL" }
	)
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
			"{}  trials {} of {:.1} s a thread, {} redone, tail {:.1} s, {:.1} threads busy",
			shares.join(" "),
			self.trials,
			self.trial_seconds,
			self.redone,
			self.tail_seconds,
			self.busy_seconds / self.pack_seconds
		)
	}

	fn add(&mut self, row: &Row, rung: usize, threads: usize) {
		let (size, seconds) = row.rungs[rung];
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
	/// What measuring the one disk tells before packing: a sample read alone, then
	/// one on every other thread at once; reading takes the processors no time.
	fn measured_disk(&self) -> DiskSpeed {
		let others = (self.threads - 1) as f64;
		DiskSpeed {
			solo_seconds: 1.0 / self.thread_read_speed.min(self.disk_speed),
			concurrent_speed: self.disk_speed.min(others * self.thread_read_speed),
			idle_share: 1.0,
		}
	}

	/// Packs the table as Paka does: every thread waits for planning to hand its
	/// next block out, reads it from the one disk, has the rung picked, compresses
	/// it and writes it to the archive, one block at a time; the picker learns of
	/// every block once it is done.
	fn run(&self, picker: &mut dyn Picker) -> Outcome {
		let mut lanes = vec![0.0_f64; self.threads];
		let mut due = lanes.clone();
		let mut jobs: Vec<Option<Job>> = vec![None; self.threads];
		let starts: Vec<usize> = even_starts(self.threads, self.rows.len()).collect();
		let order = Lanes::new(&starts, self.rows.len());
		let mut disk = 0.0_f64;
		let mut writes = Vec::new();
		let mut claimed = 0;
		let mut claimed_bytes = 0.0;
		let mut pending: Vec<(f64, Advice, Trial)> = Vec::new();
		let mut outcome = Outcome::default();
		if picker.learns_disk() && self.threads > 1 {
			picker.learn_disk(self.measured_disk());
			picker.learn_pace(self.pace);
		}
		let learn_until =
			|picker: &mut dyn Picker, pending: &mut Vec<(f64, Advice, Trial)>, time: f64| {
				pending.sort_by(|a, b| a.0.total_cmp(&b.0));
				let done = pending.partition_point(|(finish, ..)| *finish <= time);
				for (_, advice, trial) in pending.drain(..done) {
					picker.learn(advice, &trial);
				}
			};
		loop {
			let (lane, &free) = due
				.iter()
				.enumerate()
				.min_by(|a, b| a.1.total_cmp(b.1))
				.unwrap();
			if free == f64::INFINITY {
				break;
			}
			let job = match jobs[lane].take() {
				Some(mut job) => {
					// The block tells how far it got.
					let row = &self.rows[job.index];
					let share = HEADWAY_SHARES[job.checks];
					let headway = Headway {
						share,
						seconds: share * row.rungs[job.advice.rung].1,
						now: free,
					};
					learn_until(picker, &mut pending, free);
					job.checks += 1;
					let rung = job.advice.rung;
					picker.learn_headway(&mut job.advice, row.len as u64, headway);
					if job.advice.rung != rung {
						job.lost += headway.seconds;
						job.started = free;
						job.checks = HEADWAY_SHARES.len();
					}
					job
				}
				None => {
					let Some(index) = order.claim(lane) else {
						due[lane] = f64::INFINITY;
						continue;
					};
					let row = &self.rows[index];
					claimed_bytes += row.len as f64;
					let handed_out = free.max(self.feed.handed_out(claimed_bytes));
					let own_read_seconds = row.len as f64 / self.thread_read_speed;
					let read_alone = handed_out + own_read_seconds;
					let ready = if claimed < self.cached {
						read_alone
					} else {
						disk = handed_out.max(disk) + row.len as f64 / self.disk_speed;
						disk.max(read_alone)
					};
					claimed += 1;
					learn_until(picker, &mut pending, ready);
					let advice = picker.pick(
						index,
						row.len as u64,
						row.probes[self.probe],
						Duration::from_secs_f64(ready),
					);
					Job {
						index,
						free,
						handed_out,
						own_read_seconds,
						ready,
						advice,
						started: ready,
						lost: 0.0,
						checks: if advice.trial.is_some() {
							HEADWAY_SHARES.len()
						} else {
							0
						},
					}
				}
			};
			let row = &self.rows[job.index];
			if let Some(share) = HEADWAY_SHARES.get(job.checks) {
				due[lane] = job.started + share * row.rungs[job.advice.rung].1;
				jobs[lane] = Some(job);
				continue;
			}
			let Job {
				free,
				handed_out,
				own_read_seconds,
				ready,
				mut advice,
				..
			} = job;
			let measure = |rung: usize| {
				let (size, seconds) = row.rungs[rung];
				Measurement {
					packed_bytes: size as u64,
					codec_time: Duration::from_secs_f64(seconds),
				}
			};
			let own = measure(advice.rung);
			if advice.trial.is_none() {
				advice.trial = picker.unnoticed_trial(&advice, row.len as u64, own);
			}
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
			let codec_time = Duration::from_secs_f64(job.lost)
				+ own.codec_time
				+ trial.map_or(Duration::ZERO, |trial| trial.codec_time);
			let compressed = ready + codec_time.as_secs_f64();
			let own_write_time = kept.packed_bytes as f64 / self.write_speed;
			let finish = book_write(&mut writes, compressed, own_write_time);
			lanes[lane] = finish;
			due[lane] = finish;
			if job.lost > 0.0 {
				outcome.redone += 1;
			}
			outcome.add(row, kept_rung, self.threads);
			outcome.busy_seconds += own_read_seconds + codec_time.as_secs_f64() + own_write_time;
			pending.push((
				finish,
				advice,
				Trial {
					own,
					trial,
					report: BlockReport {
						bytes: row.len as u64,
						coded_bytes: row.len as u64,
						packed_bytes: kept.packed_bytes,
						read_time: Duration::from_secs_f64(ready - handed_out),
						codec_time,
						write_time: Duration::from_secs_f64(finish - compressed),
						own_write_time: Duration::from_secs_f64(own_write_time),
						read_end: Duration::from_secs_f64(ready),
						planning_wait: Duration::from_secs_f64(handed_out - free),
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
		let (size, seconds) = row.rungs[rung];
		let decode = row.len as f64 / LADDER[rung].decode_speed;
		size as f64 + rate * (seconds + decode) / self.threads as f64
	}

	/// The rung best for every block.
	fn block_oracle(&self, rate: f64) -> Vec<usize> {
		self.rows
			.iter()
			.map(|row| {
				(0..LADDER.len())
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
	fn probe_oracle(&self, rate: f64) -> Vec<usize> {
		let class = |row: &Row| class_of(row.probes[self.probe]);
		let best: Vec<usize> = (0..CLASS_COUNT)
			.map(|which| {
				let cost = |rung: usize| -> f64 {
					self.rows
						.iter()
						.filter(|row| class(row) == which)
						.map(|row| self.block_cost(row, rung, rate))
						.sum()
				};
				(0..LADDER.len())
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
						.map(|row| {
							let (size, _) = row.rungs[rung];
							(row.probes[probe].ln(), (size as f64 / row.len as f64).ln())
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

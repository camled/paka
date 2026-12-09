//! The console view of the work: live statistics redrawn in place while it runs —
//! a map of the blocks as wide as the console, coloured by the settings that
//! compressed them, and the figures, the settings and the duplicates marked with
//! their colours on the map — and the summary, marked the same.

use std::fmt::{self, Display, Write as _};
use std::io::{self, IsTerminal};
use std::iter;
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use paka::colors::{MapColors, Rgb};
use paka::report::{self, LiveFacts, Mark, Row, Sampler, Snapshot};
use paka::ribbon::{CodecRibbon, MapCell};
use paka::{Error, Outcome, Task, process_cpu_time};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
	CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
	GetConsoleScreenBufferInfo, SetConsoleMode,
};

const REFRESH_INTERVAL: Duration = Duration::from_millis(100);
/// Used when the console does not tell its width.
const FALLBACK_WIDTH: usize = 80;
const CELL_DONE: char = '█';
/// A cell done for one to seven eighths of its width.
const CELL_PARTS: [char; 7] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉'];
const CELL_LEFT: char = '░';
const CELL_DUPLICATES: char = '▒';
const SWATCH: char = '█';
const ESCAPE: char = '\x1b';
const DEFAULT_COLOR: &str = "\x1b[39m";
const ERASE_LINE_END: &str = "\x1b[K";
const ERASE_BELOW: &str = "\x1b[J";

/// Runs the task and, when the standard error stream is a console, shows the
/// statistics of its progress until it ends.
pub fn watch(task: &dyn Task) -> Result<Outcome, Error> {
	let Some(console) = Console::open() else {
		return task.run();
	};
	let mut panel = Panel::new(console);
	thread::scope(|scope| {
		let (sender, receiver) = mpsc::channel();
		scope.spawn(move || sender.send(task.run()));
		let mut sampler = Sampler::new();
		loop {
			match receiver.recv_timeout(REFRESH_INTERVAL) {
				Ok(result) => {
					panel.finish(task);
					return result;
				}
				Err(RecvTimeoutError::Timeout) => {
					let snapshot = sampler.sample(task.progress().counters());
					panel.show(&snapshot, task);
				}
				Err(RecvTimeoutError::Disconnected) => panic!("the worker thread panicked"),
			}
		}
	})
}

/// Prints the rows of a summary on the standard error stream; a console that
/// shows colours marks the settings and the duplicates with theirs on the map.
pub fn print_summary(rows: &[Row]) {
	let console = Console::open();
	for row in rows {
		let line = match &console {
			Some(console) => console.colored_line(row),
			None => report::line(row),
		};
		eprintln!("{line}");
	}
}

/// The standard error stream as a console that redraws in place and shows colours,
/// those of the block map for the theme of the system.
struct Console {
	handle: HANDLE,
	colors: MapColors,
}

impl Console {
	/// `None` when the standard error stream is not such a console.
	fn open() -> Option<Self> {
		let stderr = io::stderr();
		if !stderr.is_terminal() {
			return None;
		}
		let handle = stderr.as_raw_handle();
		let mut mode = 0;
		// SAFETY: the handle of the standard error stream stays valid for the whole
		// process, and `mode` is a live variable.
		let can_redraw = unsafe {
			GetConsoleMode(handle, &mut mode) != 0
				&& SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
		};
		can_redraw.then(|| Console {
			handle,
			colors: MapColors::of_system(),
		})
	}

	/// Width of the console window in characters, at least one.
	fn width(&self) -> usize {
		let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
		// SAFETY: the handle of the standard error stream stays valid for the whole
		// process, and `info` is a live structure.
		if unsafe { GetConsoleScreenBufferInfo(self.handle, &mut info) } == 0 {
			return FALLBACK_WIDTH;
		}
		let columns = info.srWindow.Right - info.srWindow.Left + 1;
		usize::try_from(columns).map_or(FALLBACK_WIDTH, |columns| columns.max(1))
	}

	/// The row with its mark before the value, if it has one: a swatch of the
	/// colour of its setting, or a cell of the duplicates.
	fn colored_line(&self, row: &Row) -> String {
		let mark = match row.mark {
			Some(Mark::Setting(setting)) => paint(SWATCH, self.colors.of(setting)),
			Some(Mark::Duplicates) => paint(CELL_DUPLICATES, self.colors.duplicates()),
			None => return report::line(row),
		};
		report::line(&Row {
			label: row.label,
			value: format!("{mark} {}", row.value),
			mark: None,
		})
	}
}

/// `signs` in `color`.
fn paint(signs: impl Display, color: Rgb) -> String {
	format!("{}{signs}{DEFAULT_COLOR}", Foreground(color))
}

/// The signs, each in its colour or in the default one where it has none; a colour
/// is set only where it changes.
fn paint_each(signs: impl Iterator<Item = (char, Option<Rgb>)>) -> String {
	let mut painted = String::new();
	let mut current = None;
	for (sign, color) in signs {
		if color != current {
			match color {
				Some(color) => write!(painted, "{}", Foreground(color))
					.expect("writing to a string cannot fail"),
				None => painted.push_str(DEFAULT_COLOR),
			}
			current = color;
		}
		painted.push(sign);
	}
	if current.is_some() {
		painted.push_str(DEFAULT_COLOR);
	}
	painted
}

/// The escape sequence that sets the colour of the text.
struct Foreground(Rgb);

impl Display for Foreground {
	fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
		let Rgb { red, green, blue } = self.0;
		write!(formatter, "\x1b[38;2;{red};{green};{blue}m")
	}
}

struct Panel {
	console: Console,
	ribbon: CodecRibbon,
	started: Instant,
	/// The processor time the process took before the task started.
	cpu_started: Duration,
	/// Reused for every redraw.
	frame: String,
}

impl Panel {
	fn new(console: Console) -> Self {
		Panel {
			console,
			ribbon: CodecRibbon::default(),
			started: Instant::now(),
			cpu_started: process_cpu_time(),
			frame: String::new(),
		}
	}

	/// Draws the statistics over the previous ones and leaves the cursor on their
	/// first line.
	fn show(&mut self, snapshot: &Snapshot, task: &dyn Task) {
		let counters = &snapshot.counters;
		let progress = task.progress();
		let settings = progress.settings();
		let cpu_time = process_cpu_time() - self.cpu_started;
		let rows = snapshot.rows(&LiveFacts {
			current_path: task.path(counters.current_file),
			settings: &settings,
			tuning: progress.tuning(),
			busy_processors: report::busy_processors(cpu_time, self.started.elapsed()),
		});
		self.ribbon.follow(counters, settings);
		let width = self.width();
		let mut lines = vec![self.map(width)];
		lines.extend(rows.iter().map(|row| self.console.colored_line(row)));
		self.draw(&lines, width);
		write!(self.frame, "\x1b[{}A", lines.len()).expect("writing to a string cannot fail");
		eprint!("{}", self.frame);
	}

	/// Leaves the map of the work as it ended in place of the statistics, and the
	/// cursor under it.
	fn finish(&mut self, task: &dyn Task) {
		let progress = task.progress();
		self.ribbon
			.follow(&progress.counters(), progress.settings());
		let width = self.width();
		let map = [self.map(width)];
		self.draw(&map, width);
		eprint!("{}", self.frame);
	}

	/// Width of the lines: one column is left free, as a line that fills the
	/// console wraps, and the cursor would no longer return to the first line.
	fn width(&self) -> usize {
		self.console.width() - 1
	}

	/// Puts the lines into the frame over those of the previous one, and erases
	/// what is left of it below.
	fn draw(&mut self, lines: &[String], width: usize) {
		self.frame.clear();
		for line in lines {
			self.push_line(line, width);
		}
		self.frame.push_str(ERASE_BELOW);
	}

	/// The work of the stage in `width` cells, each in the colour of the setting
	/// that compressed it, then the duplicates.
	fn map(&self, width: usize) -> String {
		let work_cells = self.ribbon.work_cells(width);
		let duplicates = (CELL_DUPLICATES, Some(self.console.colors.duplicates()));
		let cells = self.ribbon.cells(work_cells).map(|cell| self.cell(cell));
		paint_each(cells.chain(iter::repeat_n(duplicates, width - work_cells)))
	}

	/// The sign of the cell and the colour of its setting, the paler the less its
	/// bytes compressed; none where nothing compressed them.
	fn cell(&self, cell: MapCell) -> (char, Option<Rgb>) {
		let colors = &self.console.colors;
		let sign = match (cell.filled * 8.0).round() as usize {
			0 => return (CELL_LEFT, Some(colors.undone())),
			8 => CELL_DONE,
			eighths => CELL_PARTS[eighths - 1],
		};
		let color = cell
			.setting
			.map(|setting| colors.of_compressed(setting, cell.ratio));
		(sign, color)
	}

	/// Adds the line cut to `width` characters; the escape sequences take no room
	/// and stay, so that the colours end where they should.
	fn push_line(&mut self, line: &str, width: usize) {
		self.frame.push('\r');
		let mut shown = 0;
		let mut chars = line.chars();
		while let Some(char) = chars.next() {
			if char == ESCAPE {
				self.frame.push(char);
				for char in chars.by_ref() {
					self.frame.push(char);
					if char.is_ascii_alphabetic() {
						break;
					}
				}
			} else if shown < width {
				self.frame.push(char);
				shown += 1;
			}
		}
		self.frame.push_str(ERASE_LINE_END);
		self.frame.push('\n');
	}
}

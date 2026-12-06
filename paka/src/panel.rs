//! Live statistics in the console, redrawn in place while the work runs.

use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use paka::report::{self, Sampler, Snapshot};
use paka::{Error, Outcome, Task};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
	CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
	GetConsoleScreenBufferInfo, SetConsoleMode,
};

const REFRESH_INTERVAL: Duration = Duration::from_millis(100);
/// Used when the console does not tell its width.
const FALLBACK_WIDTH: usize = 80;
const BAR_WIDTH: usize = 40;
const BAR_DONE: &str = "█";
const BAR_LEFT: &str = "░";
const ERASE_LINE_END: &str = "\x1b[K";
const ERASE_BELOW: &str = "\x1b[J";

/// Runs the task and, when the standard error stream is a console, shows the
/// statistics of its progress until it ends.
pub fn watch(task: &dyn Task) -> Result<Outcome, Error> {
	let Some(mut panel) = Panel::open() else {
		return task.run();
	};
	thread::scope(|scope| {
		let (sender, receiver) = mpsc::channel();
		scope.spawn(move || sender.send(task.run()));
		let mut sampler = Sampler::new();
		loop {
			match receiver.recv_timeout(REFRESH_INTERVAL) {
				Ok(result) => {
					panel.erase();
					return result;
				}
				Err(RecvTimeoutError::Timeout) => {
					let snapshot = sampler.sample(task.progress().counters());
					panel.show(&snapshot, task.path(snapshot.counters.current_file));
				}
				Err(RecvTimeoutError::Disconnected) => panic!("the worker thread panicked"),
			}
		}
	})
}

struct Panel {
	console: HANDLE,
	/// Reused for every redraw.
	frame: String,
}

impl Panel {
	/// The panel on the standard error stream; `None` when that is not a console
	/// that can redraw in place.
	fn open() -> Option<Self> {
		let stderr = io::stderr();
		if !stderr.is_terminal() {
			return None;
		}
		let console = stderr.as_raw_handle();
		let mut mode = 0;
		// SAFETY: the handle of the standard error stream stays valid for the whole
		// process, and `mode` is a live variable.
		let can_redraw = unsafe {
			GetConsoleMode(console, &mut mode) != 0
				&& SetConsoleMode(console, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
		};
		can_redraw.then(|| Panel {
			console,
			frame: String::new(),
		})
	}

	/// Draws the statistics over the previous ones and leaves the cursor on their
	/// first line.
	fn show(&mut self, snapshot: &Snapshot, current_path: &str) {
		// One column is left free: a line that fills the console wraps, and the
		// cursor would no longer return to the first line.
		let width = self.width() - 1;
		let rows = snapshot.rows(current_path);
		self.frame.clear();
		self.push_line(&bar(snapshot.fraction()), width);
		for row in &rows {
			self.push_line(&report::line(row), width);
		}
		write!(self.frame, "\x1b[{}A", rows.len() + 1).expect("writing to a string cannot fail");
		eprint!("{}", self.frame);
	}

	fn erase(&self) {
		eprint!("\r{ERASE_BELOW}");
	}

	fn push_line(&mut self, line: &str, width: usize) {
		self.frame.push('\r');
		self.frame.extend(line.chars().take(width));
		self.frame.push_str(ERASE_LINE_END);
		self.frame.push('\n');
	}

	/// Width of the console window in characters, at least one.
	fn width(&self) -> usize {
		let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
		// SAFETY: the handle of the standard error stream stays valid for the whole
		// process, and `info` is a live structure.
		if unsafe { GetConsoleScreenBufferInfo(self.console, &mut info) } == 0 {
			return FALLBACK_WIDTH;
		}
		let columns = info.srWindow.Right - info.srWindow.Left + 1;
		usize::try_from(columns).map_or(FALLBACK_WIDTH, |columns| columns.max(1))
	}
}

fn bar(fraction: f64) -> String {
	let done = (fraction * BAR_WIDTH as f64) as usize;
	BAR_DONE.repeat(done) + &BAR_LEFT.repeat(BAR_WIDTH - done)
}

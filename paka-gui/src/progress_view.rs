//! The progress bar and the report box of a window, and the task they show.

use std::cell::RefCell;
use std::error::Error;
use std::sync::Arc;

use paka::report::{self, Row};
use paka::{Outcome, Task};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::PBM_SETPOS;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::controls::{Control, Fonts, PROGRESS_RANGE, Rectangle};
use crate::job::Job;
use crate::strings::Text;

/// The timer that ticks in the window while a task runs.
const REFRESH_TIMER: usize = 1;
const REFRESH_INTERVAL_MILLISECONDS: u32 = 100;

/// How a task ended, when it did not fail.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ending {
	/// Every file was processed.
	Whole,
	/// Some files were skipped, or the task was cancelled.
	Partial,
}

/// The progress bar, the report box and the task that runs while they show it.
pub struct ProgressView {
	window: HWND,
	bar: Control,
	report: Control,
	job: RefCell<Option<Job>>,
}

impl ProgressView {
	pub fn new(window: HWND) -> Self {
		ProgressView {
			window,
			bar: Control::progress_bar(window),
			report: Control::report(window),
			job: RefCell::default(),
		}
	}

	pub fn set_fonts(&self, fonts: Fonts) {
		self.report.set_font(fonts.fixed_width);
	}

	pub fn place(&self, bar: Rectangle, report: Rectangle) {
		self.bar.place(bar);
		self.report.place(report);
	}

	/// Shows a text in the report box.
	pub fn show(&self, text: &str) {
		self.report.set_text(text);
	}

	/// Runs the task; the window gets `WM_JOB_DONE` when it ends and should pass
	/// the result to [`ProgressView::finish`].
	pub fn start(&self, task: Arc<dyn Task>) {
		self.job.replace(Some(Job::start(task, self.window)));
		// SAFETY: the window is live; the timer is killed when the job ends.
		unsafe {
			SetTimer(
				Some(self.window),
				REFRESH_TIMER,
				REFRESH_INTERVAL_MILLISECONDS,
				None,
			)
		};
	}

	pub fn is_running(&self) -> bool {
		self.job.borrow().is_some()
	}

	/// Asks the running task to stop.
	pub fn cancel(&self) {
		if let Some(job) = self.job.borrow().as_ref() {
			job.cancel();
		}
	}

	/// Shows how far the task got; called on every tick of the timer.
	pub fn refresh(&self) {
		let shown = self.job.borrow_mut().as_mut().map(|job| {
			let snapshot = job.snapshot();
			let rows = snapshot.rows(job.current_path(&snapshot));
			(snapshot.fraction(), rows)
		});
		if let Some((fraction, rows)) = shown {
			self.bar
				.send(PBM_SETPOS, (fraction * PROGRESS_RANGE as f64) as usize, 0);
			self.report.set_text(&lines(&rows, &[]));
		}
	}

	/// Shows how the task ended.
	pub fn finish(&self, result: Result<Outcome, paka::Error>) -> Result<Ending, Box<dyn Error>> {
		self.job.replace(None);
		// SAFETY: the window is live and the timer was set by `start`.
		unsafe { KillTimer(Some(self.window), REFRESH_TIMER)? };
		let bar_position = match result {
			Ok(_) => PROGRESS_RANGE as usize,
			Err(_) => 0,
		};
		self.bar.send(PBM_SETPOS, bar_position, 0);
		match result {
			Ok(outcome) => {
				self.report
					.set_text(&lines(&outcome.summary, &outcome.failures));
				match outcome.failures.is_empty() {
					true => Ok(Ending::Whole),
					false => Ok(Ending::Partial),
				}
			}
			Err(paka::Error::Cancelled) => {
				self.report.set_text(&Text::Cancelled.load());
				Ok(Ending::Partial)
			}
			Err(error) => {
				self.report.set_text(&error.to_string());
				Err(error.into())
			}
		}
	}
}

/// The text of the report box: the rows, then what was skipped.
fn lines(rows: &[Row], failures: &[paka::Failure]) -> String {
	let rows = rows.iter().map(report::line);
	let failures = failures.iter().map(ToString::to_string);
	rows.chain(failures).collect::<Vec<_>>().join("\r\n")
}

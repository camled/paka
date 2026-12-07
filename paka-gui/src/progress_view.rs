//! The progress bar and the statistics table of a task window, and the task
//! they show.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use paka::{Failure, Outcome, Task};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::controls::{Control, Fonts, Rectangle};
use crate::job::Job;
use crate::operation_report::{self, Ending, Totals};
use crate::table::{Row, Table};
use crate::taskbar::TaskbarProgress;

/// The timer that ticks in the window while a task runs.
const REFRESH_TIMER: usize = 1;
const REFRESH_INTERVAL_MILLISECONDS: u32 = 100;
/// Width of the labels of the table at the design resolution.
const LABEL_WIDTH: i32 = 110;

/// The progress bar, the statistics and the task that runs while they show it.
pub struct ProgressView {
	window: HWND,
	bar: Control,
	table: Table,
	taskbar: TaskbarProgress,
	job: RefCell<Option<Job>>,
	totals: Cell<Totals>,
	failures: RefCell<Vec<Failure>>,
}

impl ProgressView {
	pub fn new(window: HWND) -> Self {
		ProgressView {
			window,
			bar: Control::progress_bar(window),
			table: Table::new(window, LABEL_WIDTH),
			taskbar: TaskbarProgress::new(window),
			job: RefCell::default(),
			totals: Cell::default(),
			failures: RefCell::default(),
		}
	}

	pub fn set_fonts(&self, fonts: Fonts) {
		self.table.set_font(fonts.text);
	}

	pub fn place(&self, bar: Rectangle, table: Rectangle) {
		self.bar.place(bar);
		self.table.place(table);
	}

	/// Shows rows in the table, such as what the window is about to do.
	pub fn show(&self, rows: &[Row]) {
		self.table.show(rows);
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
			let rows = operation_report::live(&snapshot, job.current_path(&snapshot));
			(snapshot.fraction(), rows)
		});
		if let Some((fraction, rows)) = shown {
			self.bar.set_progress(fraction);
			self.taskbar.show(fraction);
			self.table.show(&rows);
		}
	}

	/// Adds the figures of the task that ended to the totals; returns how it ended.
	pub fn finish(&self, result: Result<Outcome, paka::Error>) -> Ending {
		if let Some(mut job) = self.job.take() {
			let mut totals = self.totals.get();
			totals.add(&job.snapshot().counters, job.elapsed());
			self.totals.set(totals);
		}
		// SAFETY: the window is live; a timer that is no longer set is no harm.
		let _killed = unsafe { KillTimer(Some(self.window), REFRESH_TIMER) };
		match result {
			Ok(outcome) if outcome.failures.is_empty() => Ending::Whole,
			Ok(outcome) => {
				self.failures.borrow_mut().extend(outcome.failures);
				Ending::Partial
			}
			Err(paka::Error::Cancelled) => Ending::Cancelled,
			Err(error) => Ending::Failed(error.to_string()),
		}
	}

	/// Shows the summary of all the tasks that ran.
	pub fn show_summary(&self, ending: &Ending) {
		let rows = operation_report::summary(&self.totals.get(), ending, &self.failures.borrow());
		self.table.show(&rows);
		self.bar.set_progress(match ending {
			Ending::Whole => 1.0,
			_ => 0.0,
		});
		self.taskbar.clear();
	}
}

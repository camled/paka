//! The progress bar, the figures and the file list of a task window, and the
//! task they show. The figures take the height of their rows, the files the
//! rest.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use paka::{Failure, Outcome, Task};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::controls::{Control, Fonts, Rectangle, Scale};
use crate::file_list::FileList;
use crate::job::Job;
use crate::layout::SECTION_GAP;
use crate::operation_report::{self, Ending, Totals};
use crate::strings::Text;
use crate::table::{Row, Table};
use crate::taskbar::TaskbarProgress;

/// The timer that ticks in the window while a task runs.
const REFRESH_TIMER: usize = 1;
const REFRESH_INTERVAL_MILLISECONDS: u32 = 100;
/// Width of the labels of the table at the design resolution.
const LABEL_WIDTH: i32 = 110;

/// The progress bar, the figures, the files and the task that runs while they
/// show it.
pub struct ProgressView {
	window: HWND,
	bar: Control,
	figures: Table,
	files: FileList,
	/// Where the figures and the files go, in pixels.
	area: Cell<Rectangle>,
	/// Between the figures and the files, in pixels.
	gap: i32,
	taskbar: TaskbarProgress,
	job: RefCell<Option<Job>>,
	totals: RefCell<Totals>,
	failures: RefCell<Vec<Failure>>,
}

impl ProgressView {
	pub fn new(window: HWND) -> Self {
		ProgressView {
			window,
			bar: Control::progress_bar(window),
			figures: Table::new(window, LABEL_WIDTH),
			files: FileList::new(window),
			area: Cell::default(),
			gap: Scale::of(window).pixels(SECTION_GAP),
			taskbar: TaskbarProgress::new(window),
			job: RefCell::default(),
			totals: RefCell::default(),
			failures: RefCell::default(),
		}
	}

	pub fn set_fonts(&self, fonts: &Fonts) {
		self.figures.set_font(fonts.text);
		self.files.set_font(fonts.text);
	}

	/// Places the bar, and the figures with the files in `area`.
	pub fn place(&self, bar: Rectangle, area: Rectangle) {
		self.bar.place(bar);
		self.area.set(area);
		self.arrange();
	}

	/// Shows the files and folders the window is about to work on, each with the
	/// folder it is in.
	pub fn show_plan(&self, rows: &[Row]) {
		let titles = [Text::NameColumn, Text::FolderColumn];
		self.files.show(titles, rows);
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
			let rows =
				operation_report::live(&snapshot, &job.settings(), job.current_path(&snapshot));
			(snapshot.fraction(), rows)
		});
		if let Some((fraction, rows)) = shown {
			self.bar.set_progress(fraction);
			self.taskbar.show(fraction);
			self.show_figures(&rows);
		}
	}

	/// Adds the figures of the task that ended to the totals; returns how it ended.
	pub fn finish(&self, result: Result<Outcome, paka::Error>) -> Ending {
		if let Some(mut job) = self.job.take() {
			let settings = result
				.as_ref()
				.map_or(&[][..], |outcome| &outcome.settings[..]);
			let counters = job.snapshot().counters;
			self.totals
				.borrow_mut()
				.add(&counters, job.elapsed(), settings);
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

	/// How the tasks that ran to the end ended together: partly when any of them
	/// skipped something.
	pub fn completion(&self) -> Ending {
		match self.failures.borrow().is_empty() {
			true => Ending::Whole,
			false => Ending::Partial,
		}
	}

	/// Shows the summary of all the tasks that ran.
	pub fn show_summary(&self, ending: &Ending) {
		let failures = self.failures.borrow();
		let figures = operation_report::summary(&self.totals.borrow(), ending, failures.len());
		self.show_figures(&figures);
		if !failures.is_empty() {
			let titles = [Text::SkippedColumn, Text::ReasonColumn];
			self.files
				.show(titles, &operation_report::skipped(&failures));
		}
		self.bar.set_progress(match ending {
			Ending::Whole => 1.0,
			_ => 0.0,
		});
		self.taskbar.clear();
	}

	/// Shows the figures; the files make room when their number of rows changes.
	fn show_figures(&self, rows: &[Row]) {
		let is_resized = rows.len() != self.figures.row_count();
		self.figures.show(rows);
		if is_resized {
			self.arrange();
		}
	}

	fn arrange(&self) {
		let area = self.area.get();
		let figures_height = self.figures.fitting_height();
		self.figures.place(Rectangle {
			height: figures_height,
			..area
		});
		let files_top = match figures_height {
			0 => area.y,
			height => area.y + height + self.gap,
		};
		self.files.place(Rectangle {
			y: files_top,
			height: area.y + area.height - files_top,
			..area
		});
	}
}

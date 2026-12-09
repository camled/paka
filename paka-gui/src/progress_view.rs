//! The pictures of the progress, the figures and the file list of a task window,
//! and the task they show. The block map shows the work of the current stage,
//! coloured by the settings that compressed it, the legend names the settings,
//! and the chart shows how fast the work went. The figures take the height of
//! their rows, the files the rest, but no less than a few rows.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use paka::report::Snapshot;
use paka::{Counters, Failure, Outcome, SettingUse, Stage, Task, Work};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::codec_ribbon::CodecRibbon;
use crate::controls::{Control, Fonts, Rectangle, Scale};
use crate::file_list::FileList;
use crate::job::Job;
use crate::layout::{GAP, SECTION_GAP};
use crate::messages;
use crate::operation_report::{self, Ending, Totals};
use crate::speed_chart::SpeedChart;
use crate::strings::Text;
use crate::table::{Row, Table};
use crate::taskbar::TaskbarProgress;
use crate::theme::{self, BLOCK_MAP_HEIGHT, SPEED_CHART_HEIGHT, Theme};

/// The timer that ticks in the window while a task runs.
const REFRESH_TIMER: usize = 1;
const REFRESH_INTERVAL_MILLISECONDS: u32 = 100;
/// The least height of the files at the design resolution: their titles and three
/// rows, with a scroll bar under them.
const LEAST_FILES_HEIGHT: i32 = 110;

/// The pictures of the progress, the figures, the files and the task that runs
/// while they show it.
pub struct ProgressView {
	window: HWND,
	legend: Control,
	chart: Control,
	map: Control,
	/// What the legend and the block map show.
	ribbon: RefCell<CodecRibbon>,
	/// The rows the legend took when the window was last arranged.
	legend_rows: Cell<usize>,
	/// What the chart shows.
	speed_chart: RefCell<SpeedChart>,
	/// The bytes of the duplicates the block map shows after the work.
	duplicate_bytes: Cell<u64>,
	figures: Table,
	files: FileList,
	/// Where the pictures, the figures and the files go, in pixels.
	area: Cell<Rectangle>,
	scale: Scale,
	/// The least height of the files, in pixels.
	least_files_height: i32,
	taskbar: TaskbarProgress,
	job: RefCell<Option<Job>>,
	totals: RefCell<Totals>,
	failures: RefCell<Vec<Failure>>,
}

impl ProgressView {
	pub fn new(window: HWND) -> Self {
		let scale = Scale::of(window);
		ProgressView {
			window,
			legend: Control::owner_drawn(window),
			chart: Control::owner_drawn(window),
			map: Control::owner_drawn(window),
			ribbon: RefCell::default(),
			legend_rows: Cell::default(),
			speed_chart: RefCell::default(),
			duplicate_bytes: Cell::default(),
			figures: Table::new(window, operation_report::LABELS),
			files: FileList::new(window),
			area: Cell::default(),
			scale,
			least_files_height: scale.pixels(LEAST_FILES_HEIGHT),
			taskbar: TaskbarProgress::new(window),
			job: RefCell::default(),
			totals: RefCell::default(),
			failures: RefCell::default(),
		}
	}

	pub fn set_fonts(&self, fonts: &Fonts) {
		self.legend.set_font(fonts.small);
		self.chart.set_font(fonts.small);
		self.figures.set_font(fonts.text);
		self.files.set_font(fonts.text);
	}

	/// Places the pictures, the figures and the files in `area`.
	pub fn place(&self, area: Rectangle) {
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
		self.change_ribbon(|ribbon| *ribbon = CodecRibbon::default());
		self.speed_chart.replace(SpeedChart::default());
		self.duplicate_bytes.set(0);
		self.chart.redraw();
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
			let progress = job.progress();
			let settings = progress.settings();
			let disk_speed = progress.tuning().map(|tuning| tuning.disk.concurrent_speed);
			let rows = operation_report::live(&snapshot, job, &settings);
			(snapshot, settings, disk_speed, rows)
		});
		if let Some((snapshot, settings, disk_speed, rows)) = shown {
			self.follow_duplicates(&snapshot.counters);
			self.follow_work(snapshot.counters.stage_work(), settings);
			self.follow_speed(&snapshot, disk_speed);
			self.taskbar.show(snapshot.fraction());
			self.show_figures(&rows);
		}
	}

	/// Draws the item when it is one of the pictures; returns whether it was.
	pub fn draw(&self, item: &DRAWITEMSTRUCT, theme: &Theme) -> bool {
		let control = Control::from(item.hwndItem);
		let ribbon = self.ribbon.borrow();
		match control {
			_ if control == self.legend => theme.draw_legend(item, &ribbon),
			_ if control == self.chart => theme.draw_speed_chart(item, &self.speed_chart.borrow()),
			_ if control == self.map => {
				theme.draw_block_map(item, &ribbon, self.duplicate_bytes.get())
			}
			_ => return false,
		}
		true
	}

	/// Adds the figures of the task that ended to the totals; returns how it ended.
	pub fn finish(&self, result: Result<Outcome, paka::Error>) -> Ending {
		if let Some(job) = self.job.take() {
			// The legend and the map show the work the last tick of the timer missed.
			let progress = job.progress();
			self.follow_work(progress.counters().stage_work(), progress.settings());
			self.totals.borrow_mut().add(&job);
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
			Err(error) => Ending::Failed(messages::error(&error)),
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

	/// Shows the summary of all the tasks that ran; the pictures keep showing how
	/// far the last of them got.
	pub fn show_summary(&self, ending: &Ending) {
		let failures = self.failures.borrow();
		let figures = operation_report::summary(&self.totals.borrow(), ending, failures.len());
		self.show_figures(&figures);
		if !failures.is_empty() {
			let titles = [Text::SkippedColumn, Text::ReasonColumn];
			self.files
				.show(titles, &operation_report::skipped(&failures));
		}
		self.taskbar.clear();
	}

	/// Has the legend and the map show the work of the stage and the settings as just
	/// read.
	fn follow_work(&self, work: Work, settings: Vec<SettingUse>) {
		self.change_ribbon(|ribbon| ribbon.record(work, settings));
	}

	/// Has the map show the duplicates after the work while packing, which leaves
	/// them out of its work.
	fn follow_duplicates(&self, counters: &Counters) {
		let bytes = match counters.stage {
			Stage::Packing | Stage::Indexing => counters.duplicate_bytes,
			_ => 0,
		};
		self.duplicate_bytes.set(bytes);
	}

	/// Has the chart show the speed as just read, in the colour of the setting
	/// of the latest work.
	fn follow_speed(&self, snapshot: &Snapshot, disk_speed: Option<f64>) {
		let setting = self.ribbon.borrow().latest_setting();
		self.speed_chart
			.borrow_mut()
			.record(snapshot, setting, disk_speed);
		self.chart.redraw();
	}

	/// Changes what the legend and the map show; the figures and the files make
	/// room when the legend takes another number of rows.
	fn change_ribbon(&self, change: impl FnOnce(&mut CodecRibbon)) {
		change(&mut self.ribbon.borrow_mut());
		self.map.redraw();
		match self.legend_rows() == self.legend_rows.get() {
			true => self.legend.redraw(),
			false => self.arrange(),
		}
	}

	fn legend_rows(&self) -> usize {
		let ribbon = self.ribbon.borrow();
		let width = self.area.get().width;
		theme::legend_rows(self.legend, &ribbon, width, self.scale)
	}

	/// Shows the figures; the files make room when their number of rows changes.
	fn show_figures(&self, rows: &[Row]) {
		let is_resized = rows.len() != self.figures.row_count();
		self.figures.show(rows);
		if is_resized {
			self.arrange();
		}
	}

	/// The chart at the top, the map and the legend under it take their heights,
	/// the legend none while it has no rows; under them, the figures take the
	/// height of their rows and the files the rest.
	fn arrange(&self) {
		let whole = self.area.get();
		let mut top = whole.y;
		self.legend_rows.set(self.legend_rows());
		let pictures = [
			(self.chart, SPEED_CHART_HEIGHT),
			(self.map, BLOCK_MAP_HEIGHT),
			(self.legend, theme::legend_height(self.legend_rows.get())),
		];
		for (picture, height) in pictures {
			let height = self.scale.pixels(height);
			picture.place(Rectangle {
				y: top,
				height,
				..whole
			});
			if height > 0 {
				top += height + self.scale.pixels(GAP);
			}
		}
		let area = Rectangle {
			y: top,
			height: whole.y + whole.height - top,
			..whole
		};
		let gap = self.scale.pixels(SECTION_GAP);
		let room = area.height - gap - self.least_files_height;
		let figures_height = self.figures.fitting_height().min(room.max(0));
		self.figures.place(Rectangle {
			height: figures_height,
			..area
		});
		let files_top = match figures_height {
			0 => area.y,
			height => area.y + height + gap,
		};
		self.files.place(Rectangle {
			y: files_top,
			height: area.y + area.height - files_top,
			..area
		});
	}
}

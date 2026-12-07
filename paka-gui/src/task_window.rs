//! A small window that runs what its form describes: OK starts the tasks one
//! after another and shows their progress; when they end, the window shows
//! their summary until the user closes it. The priority picked in the window
//! is given to the process when the tasks start and whenever it is changed.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paka::{Priority, Task};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
	BM_SETSTYLE, BN_CLICKED, BS_DEFPUSHBUTTON, CBN_SELCHANGE, DestroyWindow, IDCANCEL, IDOK,
	PostMessageW, WM_CLOSE, WM_COMMAND, WM_SIZE, WM_TIMER,
};

use crate::controls::{Control, Fonts, Scale};
use crate::dialogs::{self, Handled};
use crate::job::{WM_JOB_DONE, take_result};
use crate::layout::{Frame, GAP, ROW_HEIGHT, SECTION_GAP};
use crate::operation_report::Ending;
use crate::progress_view::ProgressView;
use crate::strings::Text;
use crate::table::Row;
use crate::top_window::{self, Blueprint, Handler};

/// Height of the progress bar at the design resolution.
const BAR_HEIGHT: i32 = 8;
/// `BM_SETSTYLE` redraws the button when told so.
const REDRAW: isize = 1;
/// Width of the priority list at the design resolution.
const PRIORITY_WIDTH: i32 = 140;
/// The identifier of the priority list; the forms use identifiers from 100.
const ID_PRIORITY: u16 = 90;
/// The priorities to pick from, in the order of the list; the default first.
const PRIORITIES: [Priority; 2] = [Priority::Low, Priority::Normal];

/// The tasks a form describes, created as they are run.
pub type Tasks = Box<dyn Iterator<Item = Result<Arc<dyn Task>, paka::Error>>>;

/// The controls above the progress bar, which say what to do.
pub trait Form {
	fn set_fonts(&self, fonts: Fonts);
	fn set_enabled(&self, is_enabled: bool);
	/// Places the controls from the top of the frame; returns where they end.
	fn lay_out(&self, frame: &Frame) -> i32;
	/// Handles a command from one of the form's own controls.
	fn run_command(&self, id: u16, notification: u32) -> Handled;
	/// What the window will work on, shown until it starts.
	fn plan(&self) -> Vec<Row>;
	/// What the form describes; an error tells the user what to correct.
	fn tasks(&self) -> Result<Tasks, Box<dyn Error>>;
}

/// Creates and shows a window with the form `make_form` builds.
pub fn open<F: Form + 'static>(
	blueprint: &Blueprint,
	make_form: impl FnOnce(HWND) -> F,
) -> windows::core::Result<HWND> {
	top_window::open(blueprint, |window| {
		TaskWindow::new(window, make_form(window))
	})
}

/// Rows naming the files or folders a window works on, and where they are.
pub fn path_rows(paths: &[PathBuf]) -> Vec<Row> {
	let row = |path: &PathBuf| {
		let name = path.file_name().unwrap_or(path.as_os_str());
		let folder = path.parent().unwrap_or(Path::new(""));
		(
			name.to_string_lossy().into_owned(),
			folder.to_string_lossy().into_owned(),
		)
	};
	paths.iter().map(row).collect()
}

/// Presses OK in the window once the messages are being dispatched.
pub fn confirm(window: HWND) -> windows::core::Result<()> {
	let command = WPARAM(IDOK.0 as usize | (BN_CLICKED as usize) << 16);
	// SAFETY: the window is live; the message carries plain values.
	unsafe { PostMessageW(Some(window), WM_COMMAND, command, LPARAM(0)) }
}

struct TaskWindow<F> {
	window: HWND,
	scale: Scale,
	form: F,
	ok: Control,
	cancel: Control,
	priority: Control,
	progress: ProgressView,
	/// The tasks not started yet, from OK until the last of them ends.
	tasks: RefCell<Option<Tasks>>,
	/// Whether the tasks ended and the window shows their summary.
	is_finished: Cell<bool>,
}

impl<F: Form> Handler for TaskWindow<F> {
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
		match message {
			WM_COMMAND => {
				let (id, notification) = (wparam.0 as u16, (wparam.0 >> 16) as u16);
				dialogs::show_failure(self.window, self.run_command(id, u32::from(notification)));
			}
			WM_CLOSE => self.cancel_or_close(),
			WM_TIMER => self.progress.refresh(),
			WM_JOB_DONE => {
				// SAFETY: the message comes from the job, and this is the only place
				// that takes its result.
				let result = unsafe { take_result(lparam) };
				dialogs::show_failure(self.window, self.finish_task(result));
			}
			WM_SIZE => self.lay_out(),
			_ => return false,
		}
		true
	}
}

impl<F: Form> TaskWindow<F> {
	fn new(window: HWND, form: F) -> Self {
		let scale = Scale::of(window);
		let task_window = TaskWindow {
			window,
			scale,
			form,
			ok: Control::default_button(window, &Text::Ok.load(), IDOK.0 as u16),
			cancel: Control::button(window, &Text::Cancel.load(), IDCANCEL.0 as u16),
			priority: Control::choice(window, ID_PRIORITY, &PRIORITIES.map(priority_name)),
			progress: ProgressView::new(window),
			tasks: RefCell::default(),
			is_finished: Cell::new(false),
		};
		let fonts = Fonts::new(scale);
		task_window.form.set_fonts(fonts);
		task_window.ok.set_font(fonts.text);
		task_window.cancel.set_font(fonts.text);
		task_window.priority.set_font(fonts.text);
		task_window.progress.set_fonts(fonts);
		task_window.progress.show_plan(&task_window.form.plan());
		task_window
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (i32::from(id), notification) {
			(id, BN_CLICKED) if id == IDOK.0 && self.is_finished.get() => self.close(),
			(id, BN_CLICKED) if id == IDOK.0 => self.start_tasks(),
			(id, BN_CLICKED) if id == IDCANCEL.0 => {
				self.cancel_or_close();
				Ok(())
			}
			(id, CBN_SELCHANGE) if id == i32::from(ID_PRIORITY) => self.apply_priority(),
			_ => {
				self.form.run_command(id, notification)?;
				self.progress.show_plan(&self.form.plan());
				Ok(())
			}
		}
	}

	fn start_tasks(&self) -> Handled {
		self.tasks.replace(Some(self.form.tasks()?));
		self.apply_priority()?;
		self.start_next_task()
	}

	fn apply_priority(&self) -> Handled {
		PRIORITIES[self.priority.picked()].apply()?;
		Ok(())
	}

	/// Starts the next task, or shows the summary when there is none.
	fn start_next_task(&self) -> Handled {
		let next = self.tasks.borrow_mut().as_mut().and_then(Iterator::next);
		match next {
			Some(Ok(task)) => {
				self.set_busy(true);
				self.progress.start(task);
			}
			Some(Err(error)) => self.end(&Ending::Failed(error.to_string())),
			None => self.end(&Ending::Whole),
		}
		Ok(())
	}

	fn finish_task(&self, result: Result<paka::Outcome, paka::Error>) -> Handled {
		self.set_busy(false);
		match self.progress.finish(result) {
			Ending::Whole => self.start_next_task(),
			ending => {
				self.end(&ending);
				Ok(())
			}
		}
	}

	/// Shows the summary; from now on the window can only be closed.
	fn end(&self, ending: &Ending) {
		self.tasks.replace(None);
		self.is_finished.set(true);
		self.progress.show_summary(ending);
		self.form.set_enabled(false);
		self.priority.set_enabled(false);
		self.ok.set_visible(false);
		self.cancel.set_text(&Text::Close.load());
		self.cancel
			.send(BM_SETSTYLE, BS_DEFPUSHBUTTON as usize, REDRAW);
	}

	fn cancel_or_close(&self) {
		if self.progress.is_running() {
			self.progress.cancel();
		} else {
			self.close()
				.expect("a live window of this thread can be destroyed");
		}
	}

	fn close(&self) -> Handled {
		// SAFETY: the window is live and belongs to this thread.
		unsafe { DestroyWindow(self.window)? };
		Ok(())
	}

	fn set_busy(&self, is_busy: bool) {
		self.form.set_enabled(!is_busy);
		self.ok.set_enabled(!is_busy);
	}

	fn lay_out(&self) {
		let frame = Frame::of(self.window, self.scale);
		let [gap, section_gap, row, bar] =
			[GAP, SECTION_GAP, ROW_HEIGHT, BAR_HEIGHT].map(|size| frame.pixels(size));
		let bar_top = self.form.lay_out(&frame) + section_gap;
		let table_top = bar_top + bar + gap;
		let buttons_top = frame.bottom - row;
		frame.buttons_at_right(buttons_top, &[self.ok, self.cancel]);
		let priority_width = frame.pixels(PRIORITY_WIDTH);
		self.priority
			.place_choice(frame.cell(frame.left, buttons_top, priority_width));
		self.progress.place(
			frame.span(bar_top, bar),
			frame.span(table_top, buttons_top - section_gap - table_top),
		);
	}
}

fn priority_name(priority: Priority) -> String {
	match priority {
		Priority::Low => Text::LowPriority.load(),
		Priority::Normal => Text::NormalPriority.load(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_priority_list_starts_with_the_default_priority() {
		assert_eq!(PRIORITIES[0], Priority::default());
	}
}

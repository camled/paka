//! A small window that runs what its form describes: OK starts the tasks one
//! after another and shows their progress; the window closes once all of them
//! processed every file, and stays open with the report otherwise.

use std::cell::RefCell;
use std::error::Error;
use std::sync::Arc;

use paka::Task;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
	BN_CLICKED, DestroyWindow, IDCANCEL, IDOK, PostMessageW, PostQuitMessage, WM_CLOSE, WM_COMMAND,
	WM_DESTROY, WM_SIZE, WM_TIMER,
};

use crate::controls::{Control, Fonts, Rectangle, Scale};
use crate::dialogs::{self, Handled};
use crate::job::{WM_JOB_DONE, take_result};
use crate::layout::{BUTTON_WIDTH, Frame, GAP, ROW_HEIGHT};
use crate::progress_view::{Ending, ProgressView};
use crate::strings::Text;
use crate::top_window::{self, Blueprint, Handler};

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
	progress: ProgressView,
	/// The tasks not started yet, from OK until one of them ends partially.
	tasks: RefCell<Option<Tasks>>,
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
			// SAFETY: the function only takes the exit code.
			WM_DESTROY => unsafe { PostQuitMessage(0) },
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
			progress: ProgressView::new(window),
			tasks: RefCell::default(),
		};
		let fonts = Fonts::new(scale);
		task_window.form.set_fonts(fonts);
		task_window.ok.set_font(fonts.text);
		task_window.cancel.set_font(fonts.text);
		task_window.progress.set_fonts(fonts);
		task_window
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (i32::from(id), notification) {
			(id, BN_CLICKED) if id == IDOK.0 => self.start_tasks(),
			(id, BN_CLICKED) if id == IDCANCEL.0 => {
				self.cancel_or_close();
				Ok(())
			}
			_ => self.form.run_command(id, notification),
		}
	}

	fn start_tasks(&self) -> Handled {
		self.tasks.replace(Some(self.form.tasks()?));
		self.start_next_task()
	}

	/// Starts the next task, or closes the window when there is none.
	fn start_next_task(&self) -> Handled {
		let next = self.tasks.borrow_mut().as_mut().and_then(Iterator::next);
		match next {
			Some(Ok(task)) => {
				self.set_busy(true);
				self.progress.start(task);
			}
			Some(Err(error)) => {
				self.tasks.replace(None);
				return Err(error.into());
			}
			// SAFETY: the window is live and belongs to this thread.
			None => unsafe { DestroyWindow(self.window)? },
		}
		Ok(())
	}

	fn finish_task(&self, result: Result<paka::Outcome, paka::Error>) -> Handled {
		self.set_busy(false);
		let ending = self.progress.finish(result);
		if let Ok(Ending::Whole) = ending {
			return self.start_next_task();
		}
		self.tasks.replace(None);
		ending.map(drop)
	}

	fn cancel_or_close(&self) {
		if self.progress.is_running() {
			self.progress.cancel();
		} else {
			// SAFETY: the window is live and belongs to this thread.
			let destroyed = unsafe { DestroyWindow(self.window) };
			destroyed.expect("a live window of this thread can be destroyed");
		}
	}

	fn set_busy(&self, is_busy: bool) {
		self.form.set_enabled(!is_busy);
		self.ok.set_enabled(!is_busy);
	}

	fn lay_out(&self) {
		let frame = Frame::of(self.window, self.scale);
		let [gap, row, button] = [GAP, ROW_HEIGHT, BUTTON_WIDTH].map(|size| frame.pixels(size));
		let bar_top = self.form.lay_out(&frame) + gap;
		let buttons_top = frame.bottom - row;
		self.cancel.place(frame.at_right(buttons_top));
		self.ok.place(Rectangle {
			x: frame.right - 2 * button - gap,
			..frame.at_right(buttons_top)
		});
		let report_top = bar_top + row + gap;
		self.progress.place(
			frame.span(bar_top, row),
			frame.span(report_top, buttons_top - gap - report_top),
		);
	}
}

//! A small window that runs what its form describes: OK starts the tasks one
//! after another and shows their progress; when they end, the window shows
//! their summary until the user closes it. While the tasks run, the window asks
//! for the low priority of the process when it is ticked.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use paka::{Priority, Task};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, NMCUSTOMDRAW};
use windows::Win32::UI::WindowsAndMessaging::{
	BM_SETSTYLE, BN_CLICKED, BS_DEFPUSHBUTTON, DestroyWindow, IDCANCEL, IDOK, PostMessageW,
	WM_CLOSE, WM_COMMAND, WM_SIZE, WM_TIMER,
};

use crate::controls::{Control, Fonts, Scale};
use crate::dialogs::{self, Handled};
use crate::fields::CheckBoxField;
use crate::job::{WM_JOB_DONE, take_result};
use crate::layout::{Frame, ROW_HEIGHT, SECTION_GAP};
use crate::messages;
use crate::operation_report::Ending;
use crate::priority_request::LowPriorityRequest;
use crate::progress_view::ProgressView;
use crate::strings::Text;
use crate::theme::Theme;
use crate::top_window::{self, Blueprint, Handler};

/// The width a window of tasks opens at and cannot be made narrower than, at the
/// design resolution: the rows of the forms of packing and of extracting fit in
/// it.
pub const WIDTH: i32 = 600;
/// The height a window of tasks opens at and cannot be made lower than, at the
/// design resolution: the form, the pictures, the figures every task has, the
/// least of the files and the buttons fit in it.
pub const HEIGHT: i32 = 634;
/// `BM_SETSTYLE` redraws the button when told so.
const REDRAW: isize = 1;
/// The identifier of the low priority check box; the forms use identifiers from 100.
const ID_PRIORITY: u16 = 90;

/// The tasks a form describes, created as they are run.
pub type Tasks = Box<dyn Iterator<Item = Result<Arc<dyn Task>, paka::Error>>>;

/// The controls above the progress, which say what to do.
pub trait Form {
	fn set_fonts(&self, fonts: &Fonts);
	fn set_enabled(&self, is_enabled: bool);
	/// Places the controls from the top of the frame, with `priority`, the
	/// window's own check box, beside the number of threads; returns where they
	/// end.
	fn lay_out(&self, frame: &Frame, priority: CheckBoxField) -> i32;
	/// Places the form's own buttons at the left of the row of the window's
	/// buttons at `y`; the form has none by default.
	fn place_buttons(&self, _frame: &Frame, _y: i32) {}
	/// Hides the form's own buttons once the work starts; the form has none by
	/// default.
	fn hide_buttons(&self) {}
	/// What the button that starts the work says it does.
	fn action(&self) -> Text;
	/// Handles a command from one of the form's own controls.
	fn run_command(&self, id: u16, notification: u32) -> Handled;
	/// The files and folders the window works on, shown in its list of files.
	fn plan(&self) -> Vec<PathBuf>;
	/// What the form describes; an error tells the user what to correct.
	fn tasks(&self) -> Result<Tasks, Box<dyn Error>>;
	/// Keeps what the user picked for the next time the window opens; nothing by
	/// default.
	fn remember_choices(&self) {}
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

/// The check box that sets the low priority, ticked when it is the default.
fn priority_box(window: HWND) -> CheckBoxField {
	let low_priority =
		CheckBoxField::new(window, Text::LowPriority, Text::LowPriorityTip, ID_PRIORITY);
	low_priority.set_checked(Priority::default() == Priority::Low);
	low_priority
}

/// Presses OK in the window once the messages are being dispatched; returns the
/// window.
pub fn confirmed(window: HWND) -> windows::core::Result<HWND> {
	let command = WPARAM(IDOK.0 as usize | (BN_CLICKED as usize) << 16);
	// SAFETY: the window is live; the message carries plain values.
	unsafe { PostMessageW(Some(window), WM_COMMAND, command, LPARAM(0))? };
	Ok(window)
}

struct TaskWindow<F> {
	window: HWND,
	scale: Scale,
	form: F,
	ok: Control,
	cancel: Control,
	/// Ticked for the low priority.
	priority: CheckBoxField,
	low_priority: LowPriorityRequest,
	progress: ProgressView,
	/// The plan of the form the progress view shows.
	shown_plan: RefCell<Vec<PathBuf>>,
	/// The tasks not started yet, from OK until the last of them ends.
	tasks: RefCell<Option<Tasks>>,
	/// Whether the tasks ended and the window shows their summary.
	is_finished: Cell<bool>,
	fonts: Fonts,
}

impl<F: Form> Handler for TaskWindow<F> {
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
		match message {
			WM_COMMAND => {
				let (id, notification) = top_window::command(wparam);
				dialogs::show_failure(self.window, self.run_command(id, notification));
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

	fn draw(&self, item: &DRAWITEMSTRUCT, theme: &Theme) -> bool {
		self.progress.draw(item, theme)
	}

	fn draw_custom(&self, draw: &NMCUSTOMDRAW, theme: &Theme) -> Option<LRESULT> {
		self.progress.draw_custom(draw, theme)
	}
}

impl<F: Form> TaskWindow<F> {
	fn new(window: HWND, form: F) -> Self {
		let scale = Scale::of(window);
		let action = form.action().load();
		let task_window = TaskWindow {
			window,
			scale,
			form,
			priority: priority_box(window),
			low_priority: LowPriorityRequest::default(),
			ok: Control::default_button(window, &action, IDOK.0 as u16),
			cancel: Control::button(window, &Text::Cancel.load(), IDCANCEL.0 as u16),
			progress: ProgressView::new(window),
			shown_plan: RefCell::default(),
			tasks: RefCell::default(),
			is_finished: Cell::new(false),
			fonts: Fonts::new(scale),
		};
		let fonts = &task_window.fonts;
		task_window.form.set_fonts(fonts);
		task_window.priority.set_fonts(fonts);
		task_window.ok.set_font(fonts.text);
		task_window.cancel.set_font(fonts.text);
		task_window.progress.set_fonts(fonts);
		task_window.show_plan(task_window.form.plan());
		task_window
	}

	fn show_plan(&self, plan: Vec<PathBuf>) {
		self.progress.show_plan(&plan);
		self.shown_plan.replace(plan);
	}

	fn run_command(&self, id: u16, notification: u32) -> Handled {
		match (i32::from(id), notification) {
			(id, BN_CLICKED) if id == IDOK.0 && self.is_finished.get() => self.close(),
			// Enter means OK also while the tasks run and the button is hidden.
			(id, BN_CLICKED) if id == IDOK.0 && self.tasks.borrow().is_some() => Ok(()),
			(id, BN_CLICKED) if id == IDOK.0 => self.start_tasks(),
			(id, BN_CLICKED) if id == IDCANCEL.0 => {
				self.cancel_or_close();
				Ok(())
			}
			(id, BN_CLICKED) if id == i32::from(ID_PRIORITY) => self.follow_priority_box(),
			_ => {
				self.form.run_command(id, notification)?;
				// Most commands of the form, a key typed among them, leave its plan as it is.
				let plan = self.form.plan();
				if *self.shown_plan.borrow() != plan {
					self.show_plan(plan);
				}
				Ok(())
			}
		}
	}

	fn start_tasks(&self) -> Handled {
		self.tasks.replace(Some(self.form.tasks()?));
		self.ok.set_visible(false);
		self.form.hide_buttons();
		self.cancel.set_text(&Text::Stop.load());
		// The button takes the width of its new text.
		self.lay_out();
		self.form.remember_choices();
		self.request_priority()?;
		self.start_next_task()
	}

	/// Follows the check box while the tasks run; before, OK makes the request.
	fn follow_priority_box(&self) -> Handled {
		match self.tasks.borrow().is_some() {
			true => self.request_priority(),
			false => Ok(()),
		}
	}

	/// Asks for the low priority when it is ticked, and withdraws the request
	/// otherwise.
	fn request_priority(&self) -> Handled {
		self.low_priority.set(self.priority.is_checked())?;
		Ok(())
	}

	/// Starts the next task, or shows the summary when there is none.
	fn start_next_task(&self) -> Handled {
		let next = self.tasks.borrow_mut().as_mut().and_then(Iterator::next);
		match next {
			Some(Ok(task)) => {
				self.set_busy(true);
				self.progress.start(task);
				// Stop pressed as the task before ended stopped nothing.
				self.cancel.set_enabled(true);
				Ok(())
			}
			Some(Err(error)) => self.end(&Ending::Failed(messages::error(&error))),
			None => self.end(&self.progress.completion()),
		}
	}

	fn finish_task(&self, result: Result<paka::Outcome, paka::Error>) -> Handled {
		self.set_busy(false);
		match self.progress.finish(result) {
			Ending::Whole | Ending::Partial => self.start_next_task(),
			ending => self.end(&ending),
		}
	}

	/// Shows the summary and withdraws the request for the low priority; from
	/// now on the window can only be closed.
	fn end(&self, ending: &Ending) -> Handled {
		self.tasks.replace(None);
		self.is_finished.set(true);
		self.progress.show_summary(ending);
		self.form.set_enabled(false);
		self.priority.set_enabled(false);
		self.cancel.set_text(&Text::Close.load());
		// The button takes the width of its new text.
		self.lay_out();
		self.cancel.set_enabled(true);
		self.cancel
			.send(BM_SETSTYLE, BS_DEFPUSHBUTTON as usize, REDRAW);
		self.low_priority.set(false)?;
		Ok(())
	}

	fn cancel_or_close(&self) {
		if self.progress.is_running() {
			self.progress.cancel();
			self.cancel.set_enabled(false);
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
		let [section_gap, row] = [SECTION_GAP, ROW_HEIGHT].map(|size| frame.pixels(size));
		let progress_top = self.form.lay_out(&frame, self.priority) + section_gap;
		let buttons_top = frame.bottom - row;
		frame.buttons_at_right(buttons_top, &[self.ok, self.cancel]);
		self.form.place_buttons(&frame, buttons_top);
		self.progress
			.place(frame.span(progress_top, buttons_top - section_gap - progress_top));
	}
}

//! A task running on its own thread while the window shows its progress.

use std::ffi::c_void;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use paka::report::{Sampler, Snapshot};
use paka::{Error, Outcome, Progress, Task, process_cpu_time};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the window when the task ends; the `LPARAM` carries the result,
/// to be taken with [`take_result`].
pub const WM_JOB_DONE: u32 = WM_APP;

type JobResult = Result<Outcome, Error>;

/// The task the window is running.
pub struct Job {
	task: Arc<dyn Task>,
	sampler: Sampler,
	started: Instant,
	/// The processor time the process took before the task started.
	cpu_started: Duration,
}

impl Job {
	/// Starts the task; the window gets [`WM_JOB_DONE`] when it ends.
	pub fn start(task: Arc<dyn Task>, window: HWND) -> Self {
		let worker_task = Arc::clone(&task);
		// A window handle is an address that only the system interprets, so it may
		// cross to the worker thread as a number.
		let window = window.0 as usize;
		let cpu_started = process_cpu_time();
		let started = Instant::now();
		thread::spawn(move || post_result(window, worker_task.run()));
		Job {
			task,
			sampler: Sampler::new(),
			started,
			cpu_started,
		}
	}

	/// The statistics of the task right now.
	pub fn snapshot(&mut self) -> Snapshot {
		self.sampler.sample(self.task.progress().counters())
	}

	/// The progress of the task.
	pub fn progress(&self) -> &Progress {
		self.task.progress()
	}

	/// Time since the task started.
	pub fn elapsed(&self) -> Duration {
		self.started.elapsed()
	}

	/// The processor time the process took since the task started.
	pub fn cpu_time(&self) -> Duration {
		process_cpu_time() - self.cpu_started
	}

	/// Path of the file the task is working on.
	pub fn current_path(&self, snapshot: &Snapshot) -> String {
		let path = self.task.path(snapshot.counters.current_file);
		path.to_string()
	}

	/// Asks the task to stop; it still ends with [`WM_JOB_DONE`].
	pub fn cancel(&self) {
		self.task.progress().cancel();
	}
}

fn post_result(window: usize, result: JobResult) {
	let result = Box::into_raw(Box::new(result));
	// SAFETY: posting a message is allowed from any thread; the pointer stays valid
	// until the receiver, or the failure branch below, takes it back.
	let posted = unsafe {
		PostMessageW(
			Some(HWND(window as *mut c_void)),
			WM_JOB_DONE,
			WPARAM(0),
			LPARAM(result as isize),
		)
	};
	if posted.is_err() {
		// The window is gone and nobody will read the result.
		// SAFETY: the message was not posted, so this is the only owner.
		drop(unsafe { Box::from_raw(result) });
	}
}

/// Takes the result out of a [`WM_JOB_DONE`] message.
///
/// # Safety
///
/// `lparam` must come from a `WM_JOB_DONE` message, and each message may be
/// passed here only once.
pub unsafe fn take_result(lparam: LPARAM) -> JobResult {
	// SAFETY: guaranteed by the caller; `post_result` made the pointer from a box.
	*unsafe { Box::from_raw(lparam.0 as *mut JobResult) }
}

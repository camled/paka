//! The progress of a window shown on its taskbar button.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{ITaskbarList3, TBPF_NOPROGRESS, TaskbarList};

/// The button counts in thousandths of the work.
const PROGRESS_RANGE: u64 = 1000;

/// The taskbar button of a window, filled as far as the work of the window got.
pub struct TaskbarProgress {
	window: HWND,
	/// None where the shell offers no taskbar, which only costs the user the view.
	list: Option<ITaskbarList3>,
}

impl TaskbarProgress {
	pub fn new(window: HWND) -> Self {
		// SAFETY: plain COM calls on an object this function owns.
		let list = unsafe {
			CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
				.and_then(|list| list.HrInit().map(|()| list))
		};
		TaskbarProgress {
			window,
			list: list.ok(),
		}
	}

	/// Fills the button up to `fraction`, from 0 to 1.
	pub fn show(&self, fraction: f64) {
		let done = (fraction.clamp(0.0, 1.0) * PROGRESS_RANGE as f64) as u64;
		if let Some(list) = &self.list {
			// SAFETY: the window is live; the call takes plain values.
			let _shown = unsafe { list.SetProgressValue(self.window, done, PROGRESS_RANGE) };
		}
	}

	/// Shows the button without progress.
	pub fn clear(&self) {
		if let Some(list) = &self.list {
			// SAFETY: the window is live; the call takes plain values.
			let _cleared = unsafe { list.SetProgressState(self.window, TBPF_NOPROGRESS) };
		}
	}
}

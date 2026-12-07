//! The priority of the process, shared by the task windows: it is low while the
//! running tasks of any window ask for it, and normal otherwise.

use std::cell::Cell;

use paka::Priority;

thread_local! {
	/// The requests for the low priority made; all of them belong to the thread
	/// of the message loop.
	static LOW_PRIORITY_REQUESTS: Cell<usize> = const { Cell::new(0) };
}

/// The request of one task window for the low priority of the process.
#[derive(Default)]
pub struct LowPriorityRequest {
	is_made: Cell<bool>,
}

impl LowPriorityRequest {
	/// Makes or withdraws the request, and gives the process the priority the
	/// requests of all windows make.
	pub fn set(&self, is_made: bool) -> Result<(), paka::Error> {
		if self.is_made.replace(is_made) == is_made {
			return Ok(());
		}
		let requests = match is_made {
			true => LOW_PRIORITY_REQUESTS.get() + 1,
			false => LOW_PRIORITY_REQUESTS.get() - 1,
		};
		LOW_PRIORITY_REQUESTS.set(requests);
		let priority = match requests {
			0 => Priority::Normal,
			_ => Priority::Low,
		};
		priority.apply()
	}
}

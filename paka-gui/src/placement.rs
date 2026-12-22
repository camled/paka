//! Where a top-level window is on the screen, kept in the registry between runs.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
	GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::WindowsAndMessaging::{
	GetCursorPos, GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNORMAL,
	SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT,
	WPF_RESTORETOMAXIMIZED,
};
use windows::core::Result;

use crate::{debug_log, registry};

/// What a window keeps of its place on the screen when it closes.
#[derive(Clone, Copy)]
pub enum Memory {
	/// Where it was, its size and whether it was maximized.
	Place,
	/// Only its size; it opens in the middle of the screen the mouse is on.
	Size,
}

/// The place of a window that is neither minimized nor maximized, and whether it
/// was maximized.
struct Placement {
	/// In workspace coordinates, as `GetWindowPlacement` gives them.
	normal: RECT,
	is_maximized: bool,
}

/// Shows the window where it was when it closed last, as far as `memory` keeps;
/// in the middle of the screen with the mouse, `size` big, while nothing is kept.
pub fn show(window: HWND, name: &str, memory: Memory, size: POINT) -> Result<()> {
	match (memory, remembered(name)) {
		(Memory::Place, Some(placement)) => placement.restore(window),
		(Memory::Size, Some(placement)) => show_centered(window, placement.size()),
		(_, None) => show_centered(window, size),
	}
}

/// Keeps the place of the window under `name` for the next time it opens.
pub fn remember(window: HWND, name: &str) {
	let kept = Placement::of(window).and_then(|placement| placement.keep(name));
	if let Err(error) = kept {
		debug_log::write(&format!("the place of window {name} was not kept: {error}"));
	}
}

/// The registry value with the place of the window named `name`.
fn value_name(name: &str) -> String {
	format!("{name}Placement")
}

fn remembered(name: &str) -> Option<Placement> {
	match registry::text(&value_name(name)) {
		Ok(text) => text.as_deref().and_then(Placement::parse),
		Err(error) => {
			debug_log::write(&format!("the place of window {name} was not read: {error}"));
			None
		}
	}
}

/// Shows the window `size` big, or as big as fits, in the middle of the work area
/// of the monitor with the mouse.
pub fn show_centered(window: HWND, size: POINT) -> Result<()> {
	let area = work_area_under_cursor()?;
	let (area_width, area_height) = (area.right - area.left, area.bottom - area.top);
	let (width, height) = (size.x.min(area_width), size.y.min(area_height));
	// SAFETY: the window is live and belongs to this thread.
	unsafe {
		SetWindowPos(
			window,
			None,
			area.left + (area_width - width) / 2,
			area.top + (area_height - height) / 2,
			width,
			height,
			SWP_NOZORDER | SWP_SHOWWINDOW,
		)
	}
}

fn work_area_under_cursor() -> Result<RECT> {
	let mut cursor = POINT::default();
	let mut monitor_info = MONITORINFO {
		cbSize: size_of::<MONITORINFO>() as u32,
		..Default::default()
	};
	// SAFETY: the structures outlive the calls; the nearest monitor always exists.
	unsafe {
		GetCursorPos(&mut cursor)?;
		let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
		GetMonitorInfoW(monitor, &mut monitor_info).ok()?;
	}
	Ok(monitor_info.rcWork)
}

impl Placement {
	fn of(window: HWND) -> Result<Self> {
		let mut placement = WINDOWPLACEMENT {
			length: size_of::<WINDOWPLACEMENT>() as u32,
			..Default::default()
		};
		// SAFETY: the window is live; the structure is as long as it says.
		unsafe { GetWindowPlacement(window, &mut placement)? };
		let show = placement.showCmd as i32;
		// A window minimized from maximized comes back maximized.
		let restores_maximized =
			show == SW_SHOWMINIMIZED.0 && placement.flags.contains(WPF_RESTORETOMAXIMIZED);
		Ok(Placement {
			normal: placement.rcNormalPosition,
			is_maximized: show == SW_SHOWMAXIMIZED.0 || restores_maximized,
		})
	}

	/// Reads the text `keep` writes; `None` for any other.
	fn parse(text: &str) -> Option<Self> {
		let numbers: Vec<i32> = text
			.split_whitespace()
			.map(str::parse)
			.collect::<std::result::Result<_, _>>()
			.ok()?;
		let [left, top, right, bottom, maximized] = numbers[..] else {
			return None;
		};
		Some(Placement {
			normal: RECT {
				left,
				top,
				right,
				bottom,
			},
			is_maximized: maximized != 0,
		})
	}

	fn keep(&self, name: &str) -> Result<()> {
		let RECT {
			left,
			top,
			right,
			bottom,
		} = self.normal;
		let maximized = i32::from(self.is_maximized);
		let text = format!("{left} {top} {right} {bottom} {maximized}");
		registry::set_text(&value_name(name), &text)
	}

	fn size(&self) -> POINT {
		POINT {
			x: self.normal.right - self.normal.left,
			y: self.normal.bottom - self.normal.top,
		}
	}

	/// Shows the window where it was; the system moves it onto a screen when that
	/// place is off every screen now.
	fn restore(&self, window: HWND) -> Result<()> {
		let show = if self.is_maximized {
			SW_SHOWMAXIMIZED
		} else {
			SW_SHOWNORMAL
		};
		let placement = WINDOWPLACEMENT {
			length: size_of::<WINDOWPLACEMENT>() as u32,
			showCmd: show.0 as u32,
			rcNormalPosition: self.normal,
			..Default::default()
		};
		// SAFETY: the window is live; the structure is as long as it says.
		unsafe { SetWindowPlacement(window, &placement) }
	}
}

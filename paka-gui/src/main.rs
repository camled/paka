//! The window of the Paka archiver: a thin front end over the library.

#![windows_subsystem = "windows"]

mod add_window;
mod archive_chart;
mod column_widths;
mod command_bar;
mod compression_choice;
mod controls;
mod debug_log;
mod dialogs;
mod drag_out;
mod extract_window;
mod fields;
mod figures;
mod file_icons;
mod file_list;
mod job;
mod launch;
mod layout;
mod listing;
mod menu_theme;
mod messages;
mod naming;
mod opened_files;
mod operation_report;
mod password_window;
mod placement;
mod popup_menu;
mod posted;
mod preset;
mod priority_request;
mod progress_view;
mod registry;
mod rows;
mod selected_part;
mod shown_columns;
mod speed_chart;
mod strings;
mod table;
mod task_window;
mod taskbar;
mod theme;
mod top_window;
mod window;

use std::env;
use std::error::Error;

use dialogs::Handled;
use launch::{Launch, take_list};
use paka::Priority;
use strings::Text;
use top_window::KeptRunning;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{
	ICC_BAR_CLASSES, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
	InitCommonControlsEx,
};
use windows::Win32::UI::HiDpi::{
	DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG};

fn main() {
	dialogs::show_failure(HWND::default(), run());
}

fn run() -> Result<(), Box<dyn Error>> {
	Priority::default().apply()?;
	let controls = INITCOMMONCONTROLSEX {
		dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
		dwICC: ICC_BAR_CLASSES | ICC_LISTVIEW_CLASSES | ICC_STANDARD_CLASSES,
	};
	// SAFETY: process-wide initialization, done once before any window exists.
	unsafe {
		// The layout is computed once for the resolution of the system; on a monitor
		// with another one Windows scales the finished window.
		SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE)?;
		// Dragging files out needs OLE, which also starts COM in this thread.
		OleInitialize(None)?;
		let _registered = InitCommonControlsEx(&controls);
	}
	menu_theme::follow_system();
	{
		// A window that asks for a password closes before the one that needs it
		// opens; if none opens, the program ends. The failure is shown before that, as
		// a message box closes at once when the program is told to end.
		let _starting = KeptRunning::new();
		dialogs::show_failure(HWND::default(), open_window());
	}
	let mut message = MSG::default();
	// SAFETY: the message structure is a live variable; the loop ends when the
	// last window posts the quit message, or on an error (a negative result).
	unsafe {
		while GetMessageW(&mut message, None, 0, 0).0 > 0 {
			top_window::dispatch(&message);
		}
	}
	Ok(())
}

/// Opens the window the command line asks for.
fn open_window() -> Handled {
	let launch =
		launch::parse(env::args_os().skip(1)).ok_or_else(|| Text::BadCommandLine.load())?;
	match launch {
		Launch::Window => window::open()?,
		Launch::Archive(archive) => window::open_with_archive(&archive)?,
		Launch::Add { folder, list } => add_window::open(&folder, take_list(&list)?)?,
		Launch::AddTo { archive, list } => add_window::pack_into(archive, take_list(&list)?)?,
		Launch::Extract { list } => extract_window::open(take_list(&list)?)?,
		Launch::ExtractHere { folder, list } => {
			extract_window::extract_here(&folder, take_list(&list)?)?
		}
		Launch::ExtractIntoFolders { folder, list } => {
			extract_window::extract_into_folders(&folder, take_list(&list)?)?
		}
	};
	Ok(())
}

//! The plumbing every top-level window of the program shares: its class, its
//! procedure, its theme and the state the procedure hands the messages to. A
//! window opens where it was when it closed last, as far as its class remembers;
//! the program ends when its last top-level window is closed and nothing else
//! keeps it running.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use paka::report;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
	RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, NMCUSTOMDRAW};
use windows::Win32::UI::Input::KeyboardAndMouse::{
	EnableWindow, GetFocus, IsWindowEnabled, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::{
	CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
	DispatchMessageW, GA_ROOT, GWLP_USERDATA, GetAncestor, GetMessageW, GetPropW,
	GetWindowLongPtrW, HACCEL, IDC_ARROW, IsChild, IsDialogMessageW, IsWindowVisible,
	LoadAcceleratorsW, LoadCursorW, LoadIconW, MINMAXINFO, MSG, PostThreadMessageW,
	RegisterClassExW, RemovePropW, SetPropW, SetWindowLongPtrW, TranslateAcceleratorW,
	TranslateMessage, WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_DRAWITEM,
	WM_GETMINMAXINFO, WM_NCDESTROY, WM_NOTIFY, WM_QUIT, WM_SETCURSOR, WM_SETFOCUS,
	WM_SETTINGCHANGE, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT,
	WS_OVERLAPPEDWINDOW, WS_SYSMENU,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::controls::Scale;
use crate::dialogs;
use crate::menu_theme;
use crate::placement::{self, Memory};
use crate::strings::Text;
use crate::theme::{self, Palette, Theme};

/// The icon in res/paka-gui.rc.
const APPLICATION_ICON: PCWSTR = PCWSTR(1 as _);
/// The property of a window that holds the table of its shortcuts.
const SHORTCUTS_PROPERTY: PCWSTR = w!("PakaShortcuts");
/// The notification code of a `WM_COMMAND` message that a shortcut sends.
pub const SHORTCUT: u32 = 1;

/// How many [`KeptRunning`] there are.
static KEPT_RUNNING: AtomicUsize = AtomicUsize::new(0);
/// The thread of the message loop, which opens the first window.
static MESSAGE_LOOP: OnceLock<u32> = OnceLock::new();

/// Keeps the program running, as every open window does: the program ends when the
/// last of these is dropped, on any thread.
pub struct KeptRunning {
	message_loop: u32,
}

impl KeptRunning {
	pub fn new() -> Self {
		KEPT_RUNNING.fetch_add(1, Relaxed);
		KeptRunning {
			// SAFETY: the function only tells the thread it runs on.
			message_loop: *MESSAGE_LOOP.get_or_init(|| unsafe { GetCurrentThreadId() }),
		}
	}
}

impl Drop for KeptRunning {
	fn drop(&mut self) {
		if KEPT_RUNNING.fetch_sub(1, Relaxed) == 1 {
			// SAFETY: the message carries no pointers.
			let ending =
				unsafe { PostThreadMessageW(self.message_loop, WM_QUIT, WPARAM(0), LPARAM(0)) };
			ending.expect("the thread of the message loop takes messages");
		}
	}
}

/// The program, its version and when it was built: every window shows it, so
/// that builds of the same version tell apart.
pub fn program() -> String {
	let built: u64 = env!("PAKA_BUILT")
		.parse()
		.expect("the build script gives the time of the build as a FILETIME");
	format!(
		"{} {} ({})",
		dialogs::TITLE,
		env!("CARGO_PKG_VERSION"),
		report::timestamp(built)
	)
}

/// The title of a window of a task, such as packing: the task, then the program.
pub fn task_title(task: Text) -> String {
	title_of(&task.load())
}

/// The title of a window that shows `subject`: the subject, then the program.
pub fn title_of(subject: &str) -> String {
	format!("{subject} — {}", program())
}

/// The state of a window, which gets the messages of the window.
pub trait Handler {
	/// Handles a message; false leaves it to the default procedure.
	fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool;

	/// Draws a control of the window that the window draws itself, in the colours
	/// of `theme`; false when the window has no such control.
	fn draw(&self, _item: &DRAWITEMSTRUCT, _theme: &Theme) -> bool {
		false
	}

	/// Answers a custom draw notification of a control of the window that the
	/// window helps draw, in the colours of `theme`; `None` for the others.
	fn draw_custom(&self, _draw: &NMCUSTOMDRAW, _theme: &Theme) -> Option<LRESULT> {
		None
	}
}

/// The identifier of the control and the notification code that the parameter
/// of a `WM_COMMAND` message carries.
pub fn command(wparam: WPARAM) -> (u16, u32) {
	(wparam.0 as u16, u32::from((wparam.0 >> 16) as u16))
}

/// Lets the shortcuts of the table `resource` in res/paka-gui.rc send their
/// commands to the window while it or a control of it has the keyboard.
pub fn add_shortcuts(window: HWND, resource: PCWSTR) -> Result<()> {
	// SAFETY: the table is a resource of the program, freed with it; the window is
	// live and owned by this thread, and loses the property when it is destroyed.
	unsafe {
		let instance = GetModuleHandleW(None)?;
		let table = LoadAcceleratorsW(Some(instance.into()), resource)?;
		SetPropW(window, SHORTCUTS_PROPERTY, Some(HANDLE(table.0)))
	}
}

/// Sends `window` the command of the shortcut that the message presses, if the
/// window has shortcuts and the message presses one; whether it did.
fn send_shortcut(window: HWND, message: &MSG) -> bool {
	// SAFETY: the property, when the window has it, is a table `add_shortcuts` loaded.
	unsafe {
		let table = GetPropW(window, SHORTCUTS_PROPERTY);
		!table.is_invalid() && TranslateAcceleratorW(window, HACCEL(table.0), message) != 0
	}
}

/// Hands a message to the window it is for.
pub fn dispatch(message: &MSG) {
	// SAFETY: the message came from the queue of this thread.
	unsafe {
		// Lets Tab move between the controls of the window.
		let window = GetAncestor(message.hwnd, GA_ROOT);
		if !send_shortcut(window, message) && !IsDialogMessageW(window, message).as_bool() {
			let _translated = TranslateMessage(message);
			DispatchMessageW(message);
		}
	}
}

/// Runs a [`Kind::Dialog`] over its owner until it is answered, and closes it.
pub fn run_dialog(window: HWND, owner: Option<HWND>, is_answered: impl Fn() -> bool) -> Result<()> {
	let enable_owner = |is_enabled: bool| {
		if let Some(owner) = owner {
			// SAFETY: the owner is a live window of this thread.
			let _was_disabled = unsafe { EnableWindow(owner, is_enabled) };
		}
	};
	enable_owner(false);
	let mut message = MSG::default();
	// SAFETY: the message structure is a live variable.
	while !is_answered() && unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
		dispatch(&message);
	}
	// Before the dialog closes, so that the owner is what gets active then.
	enable_owner(true);
	// SAFETY: the window is live and belongs to this thread.
	unsafe { DestroyWindow(window) }
}

/// How a window stands to the others.
#[derive(Clone, Copy)]
pub enum Kind {
	/// It stands on its own, and opens where the memory says.
	Main(Memory),
	/// It is of a fixed size and lies over its owner, if it has one; it opens in the
	/// middle of the screen the mouse is on.
	Dialog { owner: Option<HWND> },
}

impl Kind {
	fn style(self) -> WINDOW_STYLE {
		match self {
			Kind::Main(_) => WS_OVERLAPPEDWINDOW,
			Kind::Dialog { .. } => WS_CAPTION | WS_SYSMENU,
		}
	}

	/// The window to lie over. One that is not shown yet would keep the dialog off
	/// the taskbar.
	fn shown_owner(self) -> Option<HWND> {
		match self {
			Kind::Main(_) => None,
			Kind::Dialog { owner } => {
				// SAFETY: the function only reads the window handle.
				owner.filter(|&owner| unsafe { IsWindowVisible(owner) }.as_bool())
			}
		}
	}
}

/// What a new window is.
pub struct Blueprint<'a> {
	pub class: PCWSTR,
	pub title: &'a str,
	/// Size at the design resolution.
	pub width: i32,
	pub height: i32,
	/// The smallest size the user can make it, at the design resolution.
	pub minimum_width: i32,
	pub minimum_height: i32,
	pub kind: Kind,
}

/// The handler of a window and the theme it is painted in.
struct Window<H> {
	handler: H,
	theme: RefCell<Theme>,
	/// The control that had the keyboard when another window took it.
	focused: Cell<HWND>,
	scale: Scale,
	/// The smallest size, in pixels.
	minimum: POINT,
	/// The name of the class, under which the place of the window is kept.
	class_name: String,
	kind: Kind,
	_kept_running: KeptRunning,
}

/// Creates and shows a window whose messages go to the state `make` builds.
pub fn open<H: Handler>(blueprint: &Blueprint, make: impl FnOnce(HWND) -> H) -> Result<HWND> {
	// SAFETY: the class structure and the strings outlive the calls; the window
	// procedure matches the signature the system expects.
	let window = unsafe {
		let instance = GetModuleHandleW(None)?.into();
		let class = WNDCLASSEXW {
			cbSize: size_of::<WNDCLASSEXW>() as u32,
			// The controls move when the size changes, so all of the window is
			// painted again, not only the part the change uncovers.
			style: CS_HREDRAW | CS_VREDRAW,
			lpfnWndProc: Some(window_procedure::<H>),
			hInstance: instance,
			hIcon: LoadIconW(Some(instance), APPLICATION_ICON)?,
			hCursor: LoadCursorW(None, IDC_ARROW)?,
			lpszClassName: blueprint.class,
			..Default::default()
		};
		// Fails harmlessly when the class is already registered.
		RegisterClassExW(&class);
		CreateWindowExW(
			WS_EX_CONTROLPARENT,
			blueprint.class,
			&HSTRING::from(blueprint.title),
			blueprint.kind.style() | WS_CLIPCHILDREN,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			blueprint.kind.shown_owner(),
			None,
			Some(instance),
			None,
		)?
	};
	let kept_running = KeptRunning::new();
	// SAFETY: the class is a NUL-terminated string that outlives the call.
	let class_name = unsafe { blueprint.class.to_hstring() }.to_string_lossy();
	let scale = Scale::of(window);
	let state = Box::new(Window {
		handler: make(window),
		theme: RefCell::new(Theme::new(Palette::of_system(), scale)),
		focused: Cell::default(),
		scale,
		minimum: POINT {
			x: scale.pixels(blueprint.minimum_width),
			y: scale.pixels(blueprint.minimum_height),
		},
		class_name: class_name.clone(),
		kind: blueprint.kind,
		_kept_running: kept_running,
	});
	let size = POINT {
		x: scale.pixels(blueprint.width),
		y: scale.pixels(blueprint.height),
	};
	state.theme.borrow().apply(window);
	// SAFETY: the window is live and owned by this thread. The state is freed by the
	// window procedure when the window is destroyed.
	unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(state) as isize) };
	match blueprint.kind {
		Kind::Main(memory) => placement::show(window, &class_name, memory, size)?,
		Kind::Dialog { .. } => placement::show_centered(window, size)?,
	}
	Ok(window)
}

impl<H: Handler> Window<H> {
	fn handle(
		&self,
		window: HWND,
		message: u32,
		wparam: WPARAM,
		lparam: LPARAM,
	) -> Option<LRESULT> {
		if message == WM_SETTINGCHANGE && theme::is_color_set_change(lparam) {
			self.follow_system_theme(window);
		}
		// SAFETY: the function only reads the window handle.
		if message == WM_CLOSE && !unsafe { IsWindowEnabled(window) }.as_bool() {
			// Another program asks for it while a dialog over the window is open, and
			// what opened the dialog still needs the window.
			return Some(LRESULT(0));
		}
		if message == WM_ACTIVATE && wparam.0 as u16 == WA_INACTIVE as u16 {
			// SAFETY: the function only reads what has the keyboard.
			self.focused.set(unsafe { GetFocus() });
		}
		if message == WM_SETFOCUS && self.focus_again(window) {
			return Some(LRESULT(0));
		}
		if message == WM_DESTROY {
			if let Kind::Main(_) = self.kind {
				placement::remember(window, &self.class_name);
			}
			// SAFETY: the window is live; it may have no such property.
			let _removed = unsafe { RemovePropW(window, SHORTCUTS_PROPERTY) };
		}
		if message == WM_GETMINMAXINFO {
			// SAFETY: the parameter of WM_GETMINMAXINFO points to this structure.
			let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
			limits.ptMinTrackSize = self.minimum;
			return Some(LRESULT(0));
		}
		if message == WM_DRAWITEM {
			// SAFETY: the parameter of WM_DRAWITEM points to this structure.
			let item = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
			let is_drawn = self.handler.draw(item, &self.theme.borrow());
			return is_drawn.then_some(LRESULT(1));
		}
		if message == WM_NOTIFY
			// SAFETY: the parameter is that of WM_NOTIFY.
			&& let Some(draw) = unsafe { theme::custom_draw(lparam) }
			&& let Some(answer) = self.handler.draw_custom(draw, &self.theme.borrow())
		{
			return Some(answer);
		}
		let painted = self.theme.borrow().answer(window, message, wparam, lparam);
		painted.or_else(|| {
			self.handler
				.handle(message, wparam, lparam)
				.then_some(answer_to(message))
		})
	}

	/// Gives the keyboard back to the control that had it; whether there is one.
	fn focus_again(&self, window: HWND) -> bool {
		let focused = self.focused.get();
		// SAFETY: the functions check that the control is a live child of the window.
		unsafe { IsChild(window, focused).as_bool() && SetFocus(Some(focused)).is_ok() }
	}

	fn follow_system_theme(&self, window: HWND) {
		let theme = Theme::new(Palette::of_system(), self.scale);
		theme.apply(window);
		menu_theme::refresh();
		self.theme.replace(theme);
		let everything = RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN;
		// SAFETY: the window is live and belongs to this thread.
		let _redrawn = unsafe { RedrawWindow(Some(window), None, None, everything) };
	}
}

/// The answer that says the window handled the message.
fn answer_to(message: u32) -> LRESULT {
	match message {
		// Otherwise the control under the mouse sets a cursor of its own.
		WM_SETCURSOR => LRESULT(1),
		_ => LRESULT(0),
	}
}

unsafe extern "system" fn window_procedure<H: Handler>(
	window: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
) -> LRESULT {
	// SAFETY: the user data is null until `open` stores the state, and afterwards it
	// points to the state until this function frees it below. Messages reach the
	// window on its own thread only, and the state is used through shared references.
	unsafe {
		let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Window<H>;
		if message == WM_NCDESTROY && !state.is_null() {
			SetWindowLongPtrW(window, GWLP_USERDATA, 0);
			drop(Box::from_raw(state));
		} else if let Some(state) = state.as_ref()
			&& let Some(result) = state.handle(window, message, wparam, lparam)
		{
			return result;
		}
		DefWindowProcW(window, message, wparam, lparam)
	}
}

#[cfg(test)]
mod tests {
	use std::thread;

	use windows::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};

	use super::*;

	/// Whether the message loop of this thread was told to end.
	fn is_ending() -> bool {
		let mut message = MSG::default();
		// SAFETY: the message structure is a live variable.
		let is_there = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) };
		is_there.as_bool() && message.message == WM_QUIT
	}

	#[test]
	fn the_program_runs_until_no_thread_keeps_it_running() {
		let window = KeptRunning::new();
		let copying = thread::spawn(KeptRunning::new).join().unwrap();

		drop(window);
		assert!(!is_ending());

		thread::spawn(|| drop(copying)).join().unwrap();
		assert!(is_ending());
	}
}

//! The window that asks for the password of an encrypted archive, over the window
//! that needs it.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use paka::{Error, IoAction, Password};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
	BN_CLICKED, IDCANCEL, IDOK, WM_CLOSE, WM_COMMAND, WM_SETFOCUS, WM_SIZE,
};
use windows::core::w;

use crate::controls::{Control, Fonts, Scale};
use crate::layout::{Frame, LABEL_GAP, LABEL_HEIGHT, ROW_HEIGHT};
use crate::messages;
use crate::strings::Text;
use crate::top_window::{self, Blueprint, Handler, Kind};

// Sizes at the design resolution: the reason, the password and the buttons fit.
const WIDTH: i32 = 360;
const HEIGHT: i32 = 134;

/// Opens an archive with `open`: without a password, and if it is encrypted, with the
/// one `known`, if any, and then with those the user gives until one is right. Gives
/// the password it took along, and ends with [`Error::Cancelled`] when the user gives
/// up.
pub fn unlock<T>(
	owner: Option<HWND>,
	archive: &Path,
	known: Option<Password>,
	open: impl Fn(Option<&Password>) -> Result<T, Error>,
) -> Result<(T, Option<Password>), Error> {
	let open_with = |password: Option<Password>| {
		let opened = open(password.as_ref())?;
		Ok((opened, password))
	};
	let mut opened = open_with(None);
	if let (Err(Error::PasswordNeeded), Some(known)) = (&opened, known) {
		opened = match open_with(Some(known)) {
			// The user has not typed that password for this archive.
			Err(Error::WrongPassword) => Err(Error::PasswordNeeded),
			opened => opened,
		};
	}
	loop {
		match opened {
			Err(reason @ (Error::PasswordNeeded | Error::WrongPassword)) => {
				let password = ask(owner, archive, &messages::error(&reason))?;
				opened = open_with(Some(password));
			}
			opened => return opened,
		}
	}
}

/// Asks for the password of an archive, telling the reason.
fn ask(owner: Option<HWND>, archive: &Path, reason: &str) -> Result<Password, Error> {
	let name = archive.file_name().unwrap_or(archive.as_os_str());
	let blueprint = Blueprint {
		class: w!("PakaPasswordWindow"),
		title: &top_window::title_of(&name.to_string_lossy()),
		width: WIDTH,
		height: HEIGHT,
		minimum_width: WIDTH,
		minimum_height: HEIGHT,
		kind: Kind::Dialog { owner },
	};
	let answer = Answer::default();
	let show = || {
		let window = top_window::open(&blueprint, |window| {
			PasswordWindow::new(window, reason, Rc::clone(&answer))
		})?;
		top_window::run_dialog(window, owner, || answer.borrow().is_some())
	};
	show().map_err(|error| Error::Io {
		action: IoAction::AskPassword,
		source: error.into(),
	})?;
	answer.take().unwrap_or(Err(Error::Cancelled))
}

/// What the user answered, once they did: a password, or that they gave up.
type Answer = Rc<RefCell<Option<Result<Password, Error>>>>;

struct PasswordWindow {
	window: HWND,
	scale: Scale,
	reason: Control,
	password: Control,
	ok: Control,
	cancel: Control,
	answer: Answer,
	fonts: Fonts,
}

impl PasswordWindow {
	fn new(window: HWND, reason: &str, answer: Answer) -> Self {
		let scale = Scale::of(window);
		let password_window = PasswordWindow {
			window,
			scale,
			reason: Control::label(window, reason),
			password: Control::password(window),
			ok: Control::default_button(window, &Text::Ok.load(), IDOK.0 as u16),
			cancel: Control::button(window, &Text::Cancel.load(), IDCANCEL.0 as u16),
			answer,
			fonts: Fonts::new(scale),
		};
		for control in [
			password_window.reason,
			password_window.password,
			password_window.ok,
			password_window.cancel,
		] {
			control.set_font(password_window.fonts.text);
		}
		password_window
	}

	/// Takes the password typed; an empty one is no answer.
	fn confirm(&self) {
		if let Some(password) = Password::new(self.password.text()) {
			self.answer.replace(Some(Ok(password)));
		}
	}

	fn give_up(&self) {
		self.answer.replace(Some(Err(Error::Cancelled)));
	}

	/// From the top: the reason, the password, the buttons.
	fn lay_out(&self) {
		let frame = Frame::of(self.window, self.scale);
		let [label, gap, row] =
			[LABEL_HEIGHT, LABEL_GAP, ROW_HEIGHT].map(|size| frame.pixels(size));
		self.reason
			.place(frame.label(frame.left, frame.top, frame.width()));
		let password_top = frame.top + label + gap;
		self.password
			.place(frame.cell(frame.left, password_top, frame.width()));
		frame.buttons_at_right(frame.bottom - row, &[self.ok, self.cancel]);
	}
}

impl Handler for PasswordWindow {
	fn handle(&self, message: u32, wparam: WPARAM, _lparam: LPARAM) -> bool {
		match message {
			WM_COMMAND => match top_window::command(wparam) {
				(id, BN_CLICKED) if i32::from(id) == IDOK.0 => self.confirm(),
				(id, BN_CLICKED) if i32::from(id) == IDCANCEL.0 => self.give_up(),
				_ => {}
			},
			WM_CLOSE => self.give_up(),
			WM_SIZE => self.lay_out(),
			WM_SETFOCUS => self.password.focus(),
			_ => return false,
		}
		true
	}
}

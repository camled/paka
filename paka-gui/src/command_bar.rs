//! A band of commands across the top of a window: a toolbar of flat buttons, each
//! with an icon before its text, in groups set apart by separators. The icons are
//! characters of the icon font of the system, so they are sharp at any resolution
//! and take the colours of the theme; the window draws the band and the buttons.

use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::Graphics::Gdi::{
	CreateFontIndirectW, DEFAULT_CHARSET, DeleteObject, GetDC, GetTextFaceW, HFONT, LF_FACESIZE,
	LOGFONTW, ReleaseDC, SelectObject,
};
use windows::Win32::UI::Controls::{
	BTNS_BUTTON, BTNS_SEP, CDDS_ITEMPREPAINT, CDDS_PREERASE, CDDS_PREPAINT, CDRF_DODEFAULT,
	CDRF_NOTIFYITEMDRAW, I_IMAGENONE, NMCUSTOMDRAW, TB_ADDBUTTONSW, TB_ENABLEBUTTON,
	TB_ISBUTTONENABLED, TB_SETBUTTONINFOW, TB_SETBUTTONSIZE, TB_SETMETRICS, TBBUTTON,
	TBBUTTONINFOW, TBIF_SIZE, TBMETRICS, TBMF_BARPAD, TBSTATE_ENABLED,
};
use windows::core::HSTRING;

use crate::controls::{Control, Rectangle, Scale};
use crate::strings::Text;
use crate::theme::{Icon, Theme};

/// The icon fonts, best first: Windows 11 has both, Windows 10 the second only,
/// with the same characters for the same icons.
const ICON_FACES: [&str; 2] = ["Segoe Fluent Icons", "Segoe MDL2 Assets"];
// Sizes at the design resolution.
pub const COMMAND_BAR_HEIGHT: i32 = 40;
const BUTTON_HEIGHT: i32 = 32;
/// Before the first button.
const INDENT: i32 = 6;
/// The width of a separator between groups of buttons.
const SEPARATOR_WIDTH: i32 = 12;
pub const ICON_SIZE: i32 = 16;
/// Room on either side of the icon and the text of a button.
pub const COMMAND_PADDING: i32 = 8;
/// Between the icon of a button and its text.
pub const ICON_GAP: i32 = 6;

/// A command of the bar: the identifier its button sends, its text and its icon,
/// a character of the icon font.
pub struct Command {
	pub id: u16,
	pub text: Text,
	pub glyph: char,
}

/// A button of the bar.
struct Button {
	id: u16,
	text: String,
	glyph: char,
}

/// The toolbar of a command bar, with its buttons and the font of their icons.
pub struct CommandBar {
	toolbar: Control,
	buttons: Vec<Button>,
	icon_font: IconFont,
	scale: Scale,
}

impl CommandBar {
	/// A bar of the groups of commands, in the order given, with a separator
	/// between one group and the next.
	pub fn new(parent: HWND, groups: &[&[Command]]) -> Self {
		let scale = Scale::of(parent);
		let toolbar = Control::toolbar(parent);
		let padding = TBMETRICS {
			cbSize: size_of::<TBMETRICS>() as u32,
			dwMask: TBMF_BARPAD,
			cxBarPad: scale.pixels(INDENT),
			cyBarPad: scale.pixels((COMMAND_BAR_HEIGHT - BUTTON_HEIGHT) / 2),
			..Default::default()
		};
		toolbar.send(TB_SETMETRICS, 0, &raw const padding as isize);
		let buttons: Vec<Button> = groups
			.iter()
			.flat_map(|group| group.iter())
			.map(|command| Button {
				id: command.id,
				text: command.text.load(),
				glyph: command.glyph,
			})
			.collect();
		// The toolbar copies the texts, which name the buttons to screen readers.
		let texts: Vec<HSTRING> = buttons
			.iter()
			.map(|button| HSTRING::from(&button.text))
			.collect();
		let mut texts = texts.iter();
		let separator = TBBUTTON {
			iBitmap: scale.pixels(SEPARATOR_WIDTH),
			fsStyle: BTNS_SEP as u8,
			..Default::default()
		};
		let mut entries = Vec::with_capacity(buttons.len() + groups.len());
		for (position, group) in groups.iter().enumerate() {
			if position > 0 {
				entries.push(separator);
			}
			entries.extend(group.iter().map(|command| TBBUTTON {
				iBitmap: I_IMAGENONE,
				idCommand: i32::from(command.id),
				fsState: TBSTATE_ENABLED as u8,
				fsStyle: BTNS_BUTTON as u8,
				iString: texts.next().expect("a text for every button").as_ptr() as isize,
				..Default::default()
			}));
		}
		toolbar.send(TB_ADDBUTTONSW, entries.len(), entries.as_ptr() as isize);
		CommandBar {
			toolbar,
			buttons,
			icon_font: IconFont::new(scale),
			scale,
		}
	}

	/// The font of the texts of the buttons; each button becomes as wide as its
	/// icon and its text in the font.
	pub fn set_font(&self, font: HFONT) {
		self.toolbar.set_font(font);
		let room = self
			.scale
			.pixels(2 * COMMAND_PADDING + ICON_SIZE + ICON_GAP);
		for button in &self.buttons {
			let size = TBBUTTONINFOW {
				cbSize: size_of::<TBBUTTONINFOW>() as u32,
				dwMask: TBIF_SIZE,
				cx: (room + self.toolbar.width_of(&button.text)) as u16,
				..Default::default()
			};
			let size = &raw const size;
			self.toolbar
				.send(TB_SETBUTTONINFOW, usize::from(button.id), size as isize);
		}
		let height = self.scale.pixels(BUTTON_HEIGHT) as isize;
		self.toolbar.send(TB_SETBUTTONSIZE, 0, height << 16);
	}

	pub fn set_enabled(&self, id: u16, is_enabled: bool) {
		self.toolbar
			.send(TB_ENABLEBUTTON, usize::from(id), isize::from(is_enabled));
	}

	pub fn is_enabled(&self, id: u16) -> bool {
		self.toolbar.send(TB_ISBUTTONENABLED, usize::from(id), 0) != 0
	}

	/// Places the band; it is `COMMAND_BAR_HEIGHT` high.
	pub fn place(&self, area: Rectangle) {
		self.toolbar.place(area);
	}

	/// Answers a custom draw notification of the toolbar, whose band and buttons it
	/// draws in the colours of `theme`; `None` for another control.
	pub fn draw_custom(&self, draw: &NMCUSTOMDRAW, theme: &Theme) -> Option<LRESULT> {
		if Control::from(draw.hdr.hwndFrom) != self.toolbar {
			return None;
		}
		let answer = match draw.dwDrawStage {
			CDDS_PREERASE => theme.draw_command_band(draw),
			CDDS_PREPAINT => LRESULT(CDRF_NOTIFYITEMDRAW as isize),
			CDDS_ITEMPREPAINT => {
				let button = self
					.buttons
					.iter()
					.find(|button| usize::from(button.id) == draw.dwItemSpec)?;
				let icon = Icon {
					glyph: button.glyph,
					font: self.icon_font.0.into(),
				};
				theme.draw_command(draw, &icon, &button.text)
			}
			_ => LRESULT(CDRF_DODEFAULT as isize),
		};
		Some(answer)
	}
}

/// A font of icons, deleted when dropped.
struct IconFont(HFONT);

impl IconFont {
	/// The first of the icon fonts that the system has.
	fn new(scale: Scale) -> Self {
		let (last, better) = ICON_FACES.split_last().expect("there are icon fonts");
		let face = better
			.iter()
			.find(|face| is_installed(face, scale))
			.unwrap_or(last);
		IconFont::of_face(face, scale)
	}

	/// The font of `face`, or of one the system substitutes for it, its icons
	/// `ICON_SIZE` high.
	fn of_face(face: &str, scale: Scale) -> Self {
		let mut description = LOGFONTW {
			lfHeight: -scale.pixels(ICON_SIZE),
			lfCharSet: DEFAULT_CHARSET,
			..Default::default()
		};
		for (slot, unit) in description.lfFaceName.iter_mut().zip(face.encode_utf16()) {
			*slot = unit;
		}
		// SAFETY: the description is a live variable.
		IconFont(unsafe { CreateFontIndirectW(&description) })
	}
}

impl Drop for IconFont {
	fn drop(&mut self) {
		// SAFETY: the font was created by `of_face`, and nothing draws with it any more.
		let _deleted = unsafe { DeleteObject(self.0.into()) };
	}
}

/// Whether the system has a font of `face`, rather than one it substitutes.
fn is_installed(face: &str, scale: Scale) -> bool {
	let font = IconFont::of_face(face, scale);
	let mut chosen = [0; LF_FACESIZE as usize];
	// SAFETY: the device context of the screen is released before the function
	// returns; the font outlives the calls; the buffer is as long as the function
	// is told.
	unsafe {
		let hdc = GetDC(None);
		let previous_font = SelectObject(hdc, font.0.into());
		GetTextFaceW(hdc, Some(&mut chosen));
		SelectObject(hdc, previous_font);
		ReleaseDC(None, hdc);
	}
	let len = chosen
		.iter()
		.position(|&unit| unit == 0)
		.unwrap_or(chosen.len());
	String::from_utf16_lossy(&chosen[..len]) == face
}

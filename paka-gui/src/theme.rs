//! The colours of the windows: light or dark, as the system sets for apps, and
//! switched while the windows are open. Besides choosing the system's dark
//! variants of the controls, the windows draw their buttons themselves, which the
//! system offers in light colours only, and the pictures of the progress of a
//! task: its speed chart, its block map and the marks of its figures, coloured by
//! the settings that compressed the data.

use std::ffi::c_void;

use paka::colors::{self, MapColors, Rgb};
use paka::report::Mark;
use paka::ribbon::{CodecRibbon, MapCell};
use paka::{Codec, CodecSetting};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
	BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateHatchBrush, CreatePen,
	CreateRoundRectRgn, CreateSolidBrush, DC_BRUSH, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS,
	DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER, DeleteDC, DeleteObject,
	DrawTextW, Ellipse, FillRect, GetStockObject, GetTextExtentPoint32W, HBRUSH, HDC, HGDIOBJ,
	HS_BDIAGONAL, NULL_BRUSH, PEN_STYLE, PS_DASH, PS_DOT, PS_SOLID, Polyline, RoundRect, SRCCOPY,
	SelectClipRgn, SelectObject, SetBkColor, SetBkMode, SetDCBrushColor, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::{
	CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED,
	CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW, CDRF_SKIPDEFAULT, DRAWITEMSTRUCT, LVM_SETBKCOLOR,
	LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR, NM_CUSTOMDRAW, NMCUSTOMDRAW, NMHDR, SetWindowTheme,
	TTM_SETTIPBKCOLOR, TTM_SETTIPTEXTCOLOR,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
	BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_TYPEMASK, EnumChildWindows, EnumThreadWindows,
	GetClassNameW, GetClientRect, GetDlgCtrlID, GetWindowThreadProcessId, WM_CTLCOLORBTN,
	WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_NCDESTROY, WM_NOTIFY,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::archive_chart::{
	ArchiveChart, BAR_HEIGHT, CHART_ROW_HEIGHT, FileType, TypeShare, typical_setting,
};
use crate::command_bar::{COMMAND_PADDING, ICON_GAP, ICON_SIZE};
use crate::controls::{
	CHECK_BOX_GAP, CHECK_BOX_SIZE, Control, MUTED_LABEL_ID, Scale, TIP_MARK_GAP, TIP_MARK_SIZE,
};
use crate::figures::user_format;
use crate::layout::{GAP, LABEL_HEIGHT};
use crate::speed_chart::SpeedChart;
use crate::strings::Text;
use crate::table::Row;

/// What WM_SETTINGCHANGE carries when the user switches between light and dark.
const COLOR_SET_CHANGE: &str = "ImmersiveColorSet";
const LONGEST_CLASS_NAME: usize = 256;
/// Identifies the subclass that colours the column titles of list views.
const HEADER_TEXT_SUBCLASS: usize = 1;
// Sizes at the design resolution.
const CORNER_DIAMETER: i32 = 6;
/// Between the mark of a value of a table and its text.
const MARK_GAP: i32 = 4;
/// Between the edges of a cell of a table and its value.
const VALUE_MARGIN: i32 = 6;
/// Height of the speed chart of a task window.
pub const SPEED_CHART_HEIGHT: i32 = 56;
/// Between the edge of the speed chart and what it draws.
const CHART_PADDING: i32 = 2;
/// How far the colour of a codec fades into the bar over the bytes it saved.
const SAVED_FADING: f64 = 0.7;
/// How far the colour of muted text fades into the bar over the copies of files.
const DUPLICATES_FADING: f64 = 0.55;
/// The square in the colour of a codec before its name, at the design resolution.
const CODEC_MARK_SIZE: i32 = 9;
/// The speed chart is never divided into fewer columns, so that its first samples
/// do not stretch across it.
const LEAST_CHART_COLUMNS: usize = 60;
/// Room above the highest speed in the chart, relative to it.
const CHART_HEADROOM: f64 = 1.1;
/// How much of the colour of a setting tints the speed of reading, which the
/// speed of writing in the full colour covers.
const READ_SPEED_TINT: f64 = 0.35;
/// The block map of a task window has this many rows of square cells.
const BLOCK_MAP_ROWS: i32 = 4;
/// The side of a cell of the block map, and of the mark of a figure.
const CELL_SIZE: i32 = 6;
const CELL_GAP: i32 = 1;
/// Height of the block map of a task window.
pub const BLOCK_MAP_HEIGHT: i32 = BLOCK_MAP_ROWS * (CELL_SIZE + CELL_GAP) - CELL_GAP;
const CHECK_MARK_THICKNESS: i32 = 2;
/// The letter in the mark of a control that has a tip.
const TIP_LETTER: &str = "i";

/// How the panel of the main window is shown.
pub struct ChartView {
	/// The font of the headings.
	pub heading_font: HGDIOBJ,
	/// The pixels of the top of the panel that are out of sight.
	pub scrolled: i32,
}

/// The colours of one variant of the theme.
#[derive(Clone, Copy)]
pub struct Palette {
	is_dark: bool,
	window: COLORREF,
	/// Buttons.
	surface: COLORREF,
	surface_hot: COLORREF,
	surface_pressed: COLORREF,
	/// Boxes the user types in or picks from.
	field: COLORREF,
	border: COLORREF,
	text: COLORREF,
	muted_text: COLORREF,
	accent: COLORREF,
	accent_hot: COLORREF,
	accent_text: COLORREF,
	/// The bars of the types of files, apart from the colours of the codecs.
	file_types: COLORREF,
	map: MapColors,
}

const LIGHT: Palette = Palette {
	is_dark: false,
	window: rgb(0xF3, 0xF3, 0xF3),
	surface: rgb(0xFB, 0xFB, 0xFB),
	surface_hot: rgb(0xF6, 0xF6, 0xF6),
	surface_pressed: rgb(0xEE, 0xEE, 0xEE),
	field: rgb(0xFF, 0xFF, 0xFF),
	border: rgb(0xD6, 0xD6, 0xD6),
	text: rgb(0x1B, 0x1B, 0x1B),
	muted_text: rgb(0x61, 0x61, 0x61),
	accent: rgb(0x00, 0x5F, 0xB8),
	accent_hot: rgb(0x19, 0x6E, 0xBF),
	accent_text: rgb(0xFF, 0xFF, 0xFF),
	file_types: rgb(0x1D, 0x9E, 0x75),
	map: MapColors::LIGHT,
};

const DARK: Palette = Palette {
	is_dark: true,
	window: rgb(0x20, 0x20, 0x20),
	surface: rgb(0x2D, 0x2D, 0x2D),
	surface_hot: rgb(0x32, 0x32, 0x32),
	surface_pressed: rgb(0x27, 0x27, 0x27),
	field: rgb(0x1C, 0x1C, 0x1C),
	border: rgb(0x3B, 0x3B, 0x3B),
	text: rgb(0xFF, 0xFF, 0xFF),
	muted_text: rgb(0xAB, 0xAB, 0xAB),
	accent: rgb(0x4C, 0xC2, 0xFF),
	accent_hot: rgb(0x48, 0xB1, 0xE8),
	accent_text: rgb(0x00, 0x00, 0x00),
	file_types: rgb(0x3D, 0xC2, 0x96),
	map: MapColors::DARK,
};

fn colorref(Rgb { red, green, blue }: Rgb) -> COLORREF {
	rgb(red, green, blue)
}

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
	COLORREF(red as u32 | (green as u32) << 8 | (blue as u32) << 16)
}

/// `color` with `share`, from 0 to 1, of `other` mixed in.
fn mix(color: COLORREF, other: COLORREF, share: f64) -> COLORREF {
	let channel = |shift: u32| {
		let (one, two) = (
			f64::from(color.0 >> shift & 0xFF),
			f64::from(other.0 >> shift & 0xFF),
		);
		((one + (two - one) * share).round() as u32) << shift
	};
	COLORREF(channel(0) | channel(8) | channel(16))
}

/// A heading or a caption of the picture of an archive with the value shown
/// after it on the same row.
struct Titled<'a> {
	title: &'a str,
	title_font: HGDIOBJ,
	title_color: COLORREF,
	value: &'a str,
}

/// `area` from `top` pixels below its top on.
fn below(area: RECT, top: i32) -> RECT {
	RECT {
		top: area.top + top,
		..area
	}
}

/// The part of `length` that `part` is of `whole`; none of a whole of nothing.
fn share_of(length: i32, part: u64, whole: u64) -> i32 {
	match whole {
		0 => 0,
		_ => (f64::from(length) * part as f64 / whole as f64).round() as i32,
	}
}

impl Palette {
	/// The colour of the data compressed with `setting`; the accent colour where
	/// nothing compressed it.
	fn setting_color(&self, setting: Option<CodecSetting>) -> COLORREF {
		setting.map_or(self.accent, |setting| colorref(self.map.of(setting)))
	}

	/// The colour of the files stored as copies of other files, which take no room.
	fn duplicates_color(&self) -> COLORREF {
		mix(self.muted_text, self.field, DUPLICATES_FADING)
	}

	/// The colour of everything `codec` packed in an archive.
	fn codec_color(&self, codec: Codec) -> COLORREF {
		self.setting_color(Some(typical_setting(codec)))
	}

	/// The colour of the done part of a cell of the block map: that of its
	/// setting, the paler the less its bytes compressed.
	fn cell_color(&self, cell: MapCell) -> COLORREF {
		cell.setting.map_or(self.accent, |setting| {
			colorref(self.map.of_compressed(setting, cell.ratio))
		})
	}

	/// The variant the system sets for apps; light when it says nothing.
	pub fn of_system() -> Self {
		match colors::apps_use_dark_theme() {
			true => DARK,
			false => LIGHT,
		}
	}
}

/// Whether a WM_SETTINGCHANGE message tells that the user switched between
/// light and dark.
pub fn is_color_set_change(lparam: LPARAM) -> bool {
	if lparam.0 == 0 {
		return false;
	}
	// SAFETY: a non-null parameter of WM_SETTINGCHANGE is a NUL-terminated string.
	let area = unsafe { PCWSTR(lparam.0 as *const u16).to_string() };
	area.is_ok_and(|area| area == COLOR_SET_CHANGE)
}

/// A value of a table to draw, and where and how.
pub struct ValueCell<'a> {
	pub hdc: HDC,
	pub area: RECT,
	pub text: &'a str,
	pub mark: Option<Mark>,
	pub font: HGDIOBJ,
	pub color: COLORREF,
}

/// The icon of a button of a command bar: a character of an icon font.
pub struct Icon {
	pub glyph: char,
	pub font: HGDIOBJ,
}

/// A palette with the brushes a window paints with.
pub struct Theme {
	palette: Palette,
	scale: Scale,
	window_brush: Brush,
	field_brush: Brush,
}

/// The custom draw notification among those of a control; none for the others.
///
/// # Safety
///
/// `lparam` is the parameter of a `WM_NOTIFY` message being handled.
pub unsafe fn custom_draw<'a>(lparam: LPARAM) -> Option<&'a NMCUSTOMDRAW> {
	// SAFETY: every notification begins with the header, and one with this code
	// begins with an NMCUSTOMDRAW.
	unsafe {
		let header = &*(lparam.0 as *const NMHDR);
		(header.code == NM_CUSTOMDRAW).then(|| &*(lparam.0 as *const NMCUSTOMDRAW))
	}
}

impl Theme {
	pub fn new(palette: Palette, scale: Scale) -> Self {
		Theme {
			palette,
			scale,
			window_brush: Brush::new(palette.window),
			field_brush: Brush::new(palette.field),
		}
	}

	/// Colours the title bar of a window and lets its controls draw themselves
	/// in the variant of the palette, and so the tips of its thread, which are
	/// windows of their own.
	pub fn apply(&self, window: HWND) {
		let is_dark = BOOL::from(self.palette.is_dark);
		// SAFETY: the attribute is a BOOL of the size the function is told. Systems
		// before Windows 10 20H1 keep a light title bar, which does no harm.
		let _dark_title = unsafe {
			DwmSetWindowAttribute(
				window,
				DWMWA_USE_IMMERSIVE_DARK_MODE,
				(&raw const is_dark).cast::<c_void>(),
				size_of::<BOOL>() as u32,
			)
		};
		let this = LPARAM(&raw const *self as isize);
		// SAFETY: the callback gets the theme back while it is borrowed here.
		unsafe {
			let _enumerated = EnumChildWindows(Some(window), Some(apply_to_control), this);
			let thread = GetWindowThreadProcessId(window, None);
			let _enumerated = EnumThreadWindows(thread, Some(apply_to_control), this);
		}
	}

	/// Answers the messages by which a window and its controls ask how to paint;
	/// `None` for the other messages.
	pub fn answer(
		&self,
		window: HWND,
		message: u32,
		wparam: WPARAM,
		lparam: LPARAM,
	) -> Option<LRESULT> {
		let hdc = HDC(wparam.0 as *mut c_void);
		match message {
			WM_ERASEBKGND => Some(self.erase(window, hdc)),
			WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
				Some(self.color_label(hdc, HWND(lparam.0 as *mut c_void)))
			}
			WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => Some(self.color_field(hdc)),
			WM_NOTIFY => {
				// SAFETY: the parameter is that of WM_NOTIFY.
				let draw = unsafe { custom_draw(lparam) }?;
				is_button(draw.hdr.hwndFrom).then(|| self.draw_any_button(draw))
			}
			_ => None,
		}
	}

	/// Draws a value of a table: its mark, if it has one, then its text, ending
	/// with an ellipsis when it is longer than the cell. The mark is a square of
	/// the colour of its setting, or hatched for the duplicates, as on the block map.
	pub fn draw_value(&self, cell: &ValueCell) {
		let painter = self.painter(cell.hdc);
		let margin = self.scale.pixels(VALUE_MARGIN);
		let mut text_left = cell.area.left + margin;
		if let Some(mark) = cell.mark {
			let square = square_at(text_left, &cell.area, self.scale.pixels(CELL_SIZE));
			match mark {
				Mark::Setting(setting) => {
					painter.fill_color(&square, self.palette.setting_color(Some(setting)));
				}
				Mark::Duplicates => {
					self.paint_duplicates(&painter, &square, &self.duplicates_hatch());
				}
			}
			text_left = square.right + self.scale.pixels(MARK_GAP);
		}
		let text = RECT {
			left: text_left,
			right: cell.area.right - margin,
			..cell.area
		};
		painter.text_at_left(&text, cell.text, cell.font, cell.color);
	}

	/// Draws the speed chart of a task window: a column for each sample, from the
	/// left, tinted for the speed of reading and in the full colour of its setting
	/// for the speed of writing; a dashed line for the average speed, a dotted one
	/// for the speed of the disks, and the speed of the top at the top left.
	pub fn draw_speed_chart(&self, item: &DRAWITEMSTRUCT, chart: &SpeedChart) {
		let font = Control::from(item.hwndItem).font();
		self.draw_buffered(item, |painter, area| {
			self.paint_speed_chart(painter, area, chart, font);
		});
	}

	/// Draws the panel of the main window, `view.scrolled` pixels of its top out
	/// of sight: under the name of its file, what the files of the archive were
	/// packed to; a bar as long as the files are big, with a part for each codec,
	/// filled as far as the codec packed its data, and a part for the copies of
	/// files; a row for each of these parts; below them a row for each type of
	/// files, with a bar as long as the type is big beside the biggest; below a
	/// line, the figures about the archive; and, while files are selected, the
	/// same about them under a heading of their own.
	pub fn draw_archive_chart(
		&self,
		item: &DRAWITEMSTRUCT,
		chart: &ArchiveChart,
		view: &ChartView,
	) {
		let font = Control::from(item.hwndItem).font();
		let scale = self.scale;
		self.draw_buffered(item, |painter, visible| {
			painter.fill(&visible, &self.window_brush);
			let area = RECT {
				top: visible.top - view.scrolled,
				..visible
			};
			let heading = self.label_row(area, 0);
			painter.text_at_left(&heading, &chart.name, view.heading_font, self.palette.text);
			self.paint_packed_bar(painter, area, chart, font);
			self.paint_codecs(painter, area, chart, font);
			let caption = self.label_row(area, chart.types_caption_top(scale));
			let caption_text = Text::LargestTypes.load();
			painter.text_at_left(&caption, &caption_text, font, self.palette.muted_text);
			let types = below(area, chart.type_row_top(scale, 0));
			self.paint_file_types(painter, types, &chart.types, font);
			let line_top = area.top + chart.figures_line_top(scale);
			let line = RECT {
				top: line_top,
				bottom: line_top + 1,
				..area
			};
			painter.fill_color(&line, self.palette.border);
			let figures = below(area, chart.figure_row_top(scale, 0));
			self.paint_figures(painter, figures, &chart.figures, font);
			if let Some(selected) = &chart.selected {
				let heading = Titled {
					title: &Text::SelectedFiles.load(),
					title_font: view.heading_font,
					title_color: self.palette.text,
					value: &selected.count,
				};
				let row = self.label_row(area, chart.selected_heading_top(scale));
				self.paint_titled(painter, row, &heading, view.heading_font);
				let figures = below(area, chart.selected_figure_row_top(scale, 0));
				self.paint_figures(painter, figures, &selected.figures, font);
				let types = below(area, chart.selected_type_row_top(scale, 0));
				self.paint_file_types(painter, types, &selected.types, font);
			}
		});
	}

	/// A row for each figure, from the top of `area` down: its label, ending where
	/// the widest label ends, and right after it its value, as labels stand before
	/// fields in the other windows.
	fn paint_figures(&self, painter: &Painter, area: RECT, figures: &[Row], font: HGDIOBJ) {
		let labels_width = painter.widest(figures.iter().map(|(label, _)| label), font);
		let row_height = self.scale.pixels(CHART_ROW_HEIGHT);
		for (position, (label, value)) in figures.iter().enumerate() {
			let row = self.label_row(area, position as i32 * row_height);
			let label_area = RECT {
				right: row.left + labels_width,
				..row
			};
			let value_area = RECT {
				left: label_area.right + self.scale.pixels(GAP),
				..row
			};
			painter.text_at_right(&label_area, label, font, self.palette.muted_text);
			painter.text_at_left(&value_area, value, font, self.palette.text);
		}
	}

	/// The title at the left of `row` and its value right after it, in `font`.
	fn paint_titled(&self, painter: &Painter, row: RECT, titled: &Titled, font: HGDIOBJ) {
		let title_width = painter.text_width(titled.title, titled.title_font);
		let value_area = RECT {
			left: row.left + title_width + self.scale.pixels(GAP),
			..row
		};
		painter.text_at_left(&row, titled.title, titled.title_font, titled.title_color);
		painter.text_at_left(&value_area, titled.value, font, self.palette.text);
	}

	/// A bar of the picture of an archive: an empty box with round corners, and in
	/// it what `fill` draws.
	fn paint_bar(&self, painter: &Painter, bar: &RECT, fill: impl FnOnce()) {
		painter.round_box(bar, self.palette.field, self.palette.border);
		painter.clipped_to_round_box(bar, fill);
	}

	/// A row one label high at `top`, across the area.
	fn label_row(&self, area: RECT, top: i32) -> RECT {
		RECT {
			top: area.top + top,
			bottom: area.top + top + self.scale.pixels(LABEL_HEIGHT),
			..area
		}
	}

	fn paint_packed_bar(&self, painter: &Painter, area: RECT, chart: &ArchiveChart, font: HGDIOBJ) {
		let palette = &self.palette;
		let scale = self.scale;
		let caption = Titled {
			title: &Text::CodecsLabel.load(),
			title_font: font,
			title_color: palette.muted_text,
			value: &chart.size_change(),
		};
		let row = self.label_row(area, ArchiveChart::caption_top(scale));
		self.paint_titled(painter, row, &caption, font);
		let top = area.top + ArchiveChart::bar_top(scale);
		let bar = RECT {
			top,
			bottom: top + scale.pixels(BAR_HEIGHT),
			..area
		};
		// Where the bar has come to once `bytes` of the files are drawn.
		let end_of = |bytes: u64| bar.left + share_of(bar.right - bar.left, bytes, chart.size);
		self.paint_bar(painter, &bar, || {
			let mut drawn = 0;
			for part in &chart.packed {
				let whole = RECT {
					left: end_of(drawn),
					right: end_of(drawn + part.bytes),
					..bar
				};
				// Data that does not compress is packed to more than its size.
				let packed_bytes = part.packed_bytes.min(part.bytes);
				let packed = RECT {
					right: whole.left
						+ share_of(whole.right - whole.left, packed_bytes, part.bytes),
					..whole
				};
				let color = palette.codec_color(part.codec);
				painter.fill_color(&whole, mix(color, palette.field, SAVED_FADING));
				painter.fill_color(&packed, color);
				drawn += part.bytes;
			}
			let duplicates = RECT {
				left: end_of(drawn),
				right: end_of(drawn + chart.duplicate_size),
				..bar
			};
			painter.fill_color(&duplicates, palette.duplicates_color());
		});
	}

	/// A row for each codec: a square in its colour, its name and what it packed;
	/// and a row for the copies of files, if there are any.
	fn paint_codecs(&self, painter: &Painter, area: RECT, chart: &ArchiveChart, font: HGDIOBJ) {
		let palette = &self.palette;
		let scale = self.scale;
		let mark_size = scale.pixels(CODEC_MARK_SIZE);
		let codecs = chart
			.packed
			.iter()
			.map(|part| (palette.codec_color(part.codec), part.label()));
		let duplicates = chart
			.duplicates_label()
			.map(|label| (palette.duplicates_color(), label));
		for (position, (color, text)) in codecs.chain(duplicates).enumerate() {
			let row = self.label_row(area, ArchiveChart::packed_row_top(scale, position));
			let mark_top = row.top + (row.bottom - row.top - mark_size) / 2;
			let mark = RECT {
				top: mark_top,
				right: row.left + mark_size,
				bottom: mark_top + mark_size,
				..row
			};
			let label = RECT {
				left: mark.right + scale.pixels(GAP),
				..row
			};
			painter.fill_color(&mark, color);
			painter.text_at_left(&label, &text, font, palette.muted_text);
		}
	}

	/// A row for each type of files, from the top of `area` down: its name, a bar
	/// as long as the type is big beside the biggest, and its size.
	fn paint_file_types(&self, painter: &Painter, area: RECT, types: &[TypeShare], font: HGDIOBJ) {
		let palette = &self.palette;
		let scale = self.scale;
		let largest = types.iter().map(|share| share.size).max().unwrap_or(0);
		let names: Vec<String> = types.iter().map(TypeShare::label).collect();
		let bars_left = area.left + painter.widest(&names, font) + scale.pixels(GAP);
		let sizes: Vec<String> = types
			.iter()
			.map(|share| user_format().bytes(share.size))
			.collect();
		let sizes_left = area.right - painter.widest(&sizes, font);
		let bars_right = sizes_left - scale.pixels(GAP);
		let row_height = scale.pixels(CHART_ROW_HEIGHT);
		for (position, share) in types.iter().enumerate() {
			let row = self.label_row(area, position as i32 * row_height);
			let name = RECT {
				right: bars_left - scale.pixels(GAP),
				..row
			};
			let bar_top = row.top + (row.bottom - row.top - scale.pixels(BAR_HEIGHT)) / 2;
			let bar = RECT {
				left: bars_left,
				top: bar_top,
				right: bars_right,
				bottom: bar_top + scale.pixels(BAR_HEIGHT),
			};
			let filled = RECT {
				right: bars_left + share_of(bars_right - bars_left, share.size, largest),
				..bar
			};
			let size_area = RECT {
				left: sizes_left,
				..row
			};
			let (name_color, bar_color) = match share.file_type {
				FileType::Other => (palette.muted_text, palette.muted_text),
				FileType::Extension(_) | FileType::NoExtension => {
					(palette.text, palette.file_types)
				}
			};
			painter.text_at_right(&name, &names[position], font, name_color);
			self.paint_bar(painter, &bar, || painter.fill_color(&filled, bar_color));
			painter.text_at_left(&size_area, &sizes[position], font, palette.text);
		}
	}

	/// Draws the block map of a task window: the work of the stage in square
	/// cells, column by column from the left, each in the colour of the setting
	/// that compressed most of it, the fainter the worse its data compressed, and
	/// filled from the bottom as far as it is done; then the cells of the duplicates,
	/// hatched, which the stage does not read.
	pub fn draw_block_map(&self, item: &DRAWITEMSTRUCT, ribbon: &CodecRibbon) {
		self.draw_buffered(item, |painter, area| {
			self.paint_block_map(painter, area, ribbon);
		});
	}

	/// Runs `draw` on a bitmap of the size of the item, then copies the bitmap onto
	/// the item at once: drawn straight onto it, the item flickers while it shows
	/// its background between the drawings.
	fn draw_buffered(&self, item: &DRAWITEMSTRUCT, draw: impl FnOnce(&Painter, RECT)) {
		let target = item.rcItem;
		let (width, height) = (target.right - target.left, target.bottom - target.top);
		let area = RECT {
			left: 0,
			top: 0,
			right: width,
			bottom: height,
		};
		// SAFETY: the device context belongs to the control being drawn; the bitmap
		// is deselected before it and the memory device context are deleted.
		unsafe {
			let memory = CreateCompatibleDC(Some(item.hDC));
			let bitmap = CreateCompatibleBitmap(item.hDC, width, height);
			let previous_bitmap = SelectObject(memory, bitmap.into());
			draw(&self.painter(memory), area);
			let _copied = BitBlt(
				item.hDC,
				target.left,
				target.top,
				width,
				height,
				Some(memory),
				0,
				0,
				SRCCOPY,
			);
			SelectObject(memory, previous_bitmap);
			let _deleted = DeleteObject(bitmap.into());
			let _deleted = DeleteDC(memory);
		}
	}

	fn paint_speed_chart(&self, painter: &Painter, area: RECT, chart: &SpeedChart, font: HGDIOBJ) {
		let palette = &self.palette;
		painter.fill(&area, &self.window_brush);
		painter.round_box(&area, palette.field, palette.border);
		let padding = self.scale.pixels(CHART_PADDING);
		let plot = RECT {
			left: area.left + padding,
			top: area.top + padding,
			right: area.right - padding,
			bottom: area.bottom - padding,
		};
		let top_speed = chart.top_speed();
		if top_speed <= 0.0 {
			return;
		}
		let height = f64::from(plot.bottom - plot.top);
		let y = |speed: f64| {
			plot.bottom - (height * speed / (top_speed * CHART_HEADROOM)).round() as i32
		};
		let samples = chart.samples();
		let column_width =
			f64::from(plot.right - plot.left) / samples.len().max(LEAST_CHART_COLUMNS) as f64;
		let x = |index: usize| plot.left + (column_width * index as f64).round() as i32;
		painter.clipped_to_round_box(&area, || {
			for (index, sample) in samples.iter().enumerate() {
				let color = palette.setting_color(sample.setting);
				let column = RECT {
					left: x(index),
					top: y(sample.speed),
					right: x(index + 1),
					bottom: plot.bottom,
				};
				painter.fill_color(&column, mix(palette.field, color, READ_SPEED_TINT));
				if let Some(speed) = sample.compressed_speed() {
					let written = RECT {
						top: y(speed),
						..column
					};
					painter.fill_color(&written, color);
				}
			}
			painter.horizontal_line(&plot, y(chart.average_speed()), PS_DASH, palette.accent);
			if let Some(speed) = chart.disk_speed().filter(|&speed| speed <= top_speed) {
				painter.horizontal_line(&plot, y(speed), PS_DOT, palette.muted_text);
			}
		});
		let label = user_format().speed(top_speed);
		painter.text_at_top_left(&plot, &label, font, palette.muted_text);
	}

	fn paint_block_map(&self, painter: &Painter, area: RECT, ribbon: &CodecRibbon) {
		painter.fill(&area, &self.window_brush);
		let cell_size = self.scale.pixels(CELL_SIZE);
		let pitch = cell_size + self.scale.pixels(CELL_GAP);
		let columns = (area.right - area.left + pitch - cell_size) / pitch;
		let count = (columns * BLOCK_MAP_ROWS).max(0) as usize;
		let work_cells = ribbon.work_cells(count);
		let cell_at = |index: usize| {
			let (column, row) = (index as i32 / BLOCK_MAP_ROWS, index as i32 % BLOCK_MAP_ROWS);
			let (left, top) = (area.left + column * pitch, area.top + row * pitch);
			RECT {
				left,
				top,
				right: left + cell_size,
				bottom: top + cell_size,
			}
		};
		for (index, cell) in ribbon.cells(work_cells).enumerate() {
			self.draw_map_cell(painter, &cell_at(index), cell);
		}
		let hatch = self.duplicates_hatch();
		for index in work_cells..count {
			self.paint_duplicates(painter, &cell_at(index), &hatch);
		}
	}

	/// What the cells of the duplicates are hatched with.
	fn duplicates_hatch(&self) -> Brush {
		Brush::hatched(colorref(self.palette.map.duplicates()))
	}

	/// Paints a square of the duplicates, hatched with `hatch`.
	fn paint_duplicates(&self, painter: &Painter, square: &RECT, hatch: &Brush) {
		painter.fill_color(square, colorref(self.palette.map.undone()));
		painter.fill_transparent(square, hatch);
	}

	fn draw_map_cell(&self, painter: &Painter, area: &RECT, cell: MapCell) {
		let palette = &self.palette;
		painter.fill_color(area, colorref(palette.map.undone()));
		let height = f64::from(area.bottom - area.top);
		let done = RECT {
			top: area.bottom - (height * cell.filled).round() as i32,
			..*area
		};
		if done.top < done.bottom {
			painter.fill_color(&done, palette.cell_color(cell));
		}
	}

	fn erase(&self, window: HWND, hdc: HDC) -> LRESULT {
		let mut client = RECT::default();
		// SAFETY: the window is live, the rectangle a live variable and the device
		// context the one the message carries.
		unsafe {
			let _measured = GetClientRect(window, &mut client);
			FillRect(hdc, &client, self.window_brush.0);
		}
		LRESULT(1)
	}

	fn color_label(&self, hdc: HDC, label: HWND) -> LRESULT {
		// SAFETY: the function only reads the identifier of the control.
		let is_muted = unsafe { GetDlgCtrlID(label) } == i32::from(MUTED_LABEL_ID);
		let text = match is_muted {
			true => self.palette.muted_text,
			false => self.palette.text,
		};
		color_text(hdc, text, self.palette.window);
		LRESULT(self.window_brush.0.0 as isize)
	}

	fn color_field(&self, hdc: HDC) -> LRESULT {
		color_text(hdc, self.palette.text, self.palette.field);
		LRESULT(self.field_brush.0.0 as isize)
	}

	/// Draws a push button or a check box, which the system offers in light
	/// colours only.
	fn draw_any_button(&self, draw: &NMCUSTOMDRAW) -> LRESULT {
		if draw.dwDrawStage != CDDS_PREPAINT {
			return LRESULT(CDRF_DODEFAULT as isize);
		}
		let button = Control::from(draw.hdr.hwndFrom);
		match button.style() & BS_TYPEMASK == BS_AUTOCHECKBOX {
			true => self.draw_check_box(draw, button),
			false => self.draw_button(draw, button),
		}
	}

	/// Draws a button as a rounded box: in the accent colour when Enter presses it.
	fn draw_button(&self, draw: &NMCUSTOMDRAW, button: Control) -> LRESULT {
		let state = draw.uItemState;
		let palette = &self.palette;
		let is_default = button.style() & BS_TYPEMASK == BS_DEFPUSHBUTTON;
		let is_enabled = !state.contains(CDIS_DISABLED);
		let (fill, text) = match (is_default && is_enabled, state.contains(CDIS_HOT)) {
			(true, false) => (palette.accent, palette.accent_text),
			(true, true) => (palette.accent_hot, palette.accent_text),
			(false, _) if state.contains(CDIS_SELECTED) => (palette.surface_pressed, palette.text),
			(false, true) => (palette.surface_hot, palette.text),
			(false, false) => (palette.surface, palette.text),
		};
		let text = if is_enabled { text } else { palette.muted_text };
		let outline = match state.contains(CDIS_FOCUS) {
			true => palette.text,
			false if is_default && is_enabled => fill,
			false => palette.border,
		};
		let painter = self.painter(draw.hdc);
		painter.fill(&draw.rc, &self.window_brush);
		painter.round_box(&draw.rc, fill, outline);
		painter.text(&draw.rc, &button.text(), button.font(), text);
		LRESULT(CDRF_SKIPDEFAULT as isize)
	}

	/// Draws the band of a command bar: the colour of the buttons, with a line
	/// along the bottom that sets it apart from the window.
	pub fn draw_command_band(&self, draw: &NMCUSTOMDRAW) -> LRESULT {
		let band = Control::from(draw.hdr.hwndFrom).client_area();
		let line = RECT {
			top: band.bottom - 1,
			..band
		};
		let painter = self.painter(draw.hdc);
		painter.fill_color(&band, self.palette.surface);
		painter.fill_color(&line, self.palette.border);
		LRESULT(CDRF_SKIPDEFAULT as isize)
	}

	/// Draws a button of a command bar flat on its band, its icon before `text`: on
	/// a rounded box while the mouse is over it or presses it.
	pub fn draw_command(&self, draw: &NMCUSTOMDRAW, icon: &Icon, text: &str) -> LRESULT {
		let font = Control::from(draw.hdr.hwndFrom).font();
		let state = draw.uItemState;
		let palette = &self.palette;
		let fill = match (state.contains(CDIS_SELECTED), state.contains(CDIS_HOT)) {
			(true, _) => Some(palette.surface_pressed),
			(false, true) => Some(palette.surface_hot),
			(false, false) => None,
		};
		let color = match state.contains(CDIS_DISABLED) {
			true => palette.muted_text,
			false => palette.text,
		};
		let pixels = |size| self.scale.pixels(size);
		let icon_area = RECT {
			left: draw.rc.left + pixels(COMMAND_PADDING),
			right: draw.rc.left + pixels(COMMAND_PADDING + ICON_SIZE),
			..draw.rc
		};
		let label = RECT {
			left: icon_area.right + pixels(ICON_GAP),
			right: draw.rc.right - pixels(COMMAND_PADDING),
			..draw.rc
		};
		let painter = self.painter(draw.hdc);
		painter.fill_color(&draw.rc, palette.surface);
		if let Some(fill) = fill {
			painter.round_box(&draw.rc, fill, palette.border);
		}
		let mut glyph = [0; 4];
		painter.text(
			&icon_area,
			icon.glyph.encode_utf8(&mut glyph),
			icon.font,
			color,
		);
		painter.text_at_left(&label, text, font, color);
		LRESULT(CDRF_SKIPDEFAULT as isize)
	}

	/// Draws a check box as a small rounded box, filled in the accent colour with
	/// a tick when checked, its label beside it and the mark of its tip after that.
	fn draw_check_box(&self, draw: &NMCUSTOMDRAW, check_box: Control) -> LRESULT {
		let state = draw.uItemState;
		let palette = &self.palette;
		let is_enabled = !state.contains(CDIS_DISABLED);
		let is_hot = state.contains(CDIS_HOT);
		let (fill, outline) = match (check_box.is_checked(), is_enabled) {
			(true, true) if is_hot => (palette.accent_hot, palette.accent_hot),
			(true, true) => (palette.accent, palette.accent),
			(true, false) => (palette.muted_text, palette.muted_text),
			(false, true) if is_hot => (palette.surface_hot, palette.text),
			(false, true) => (palette.field, palette.muted_text),
			(false, false) => (palette.field, palette.border),
		};
		let outline = match state.contains(CDIS_FOCUS) {
			true => palette.text,
			false => outline,
		};
		let text = if is_enabled {
			palette.text
		} else {
			palette.muted_text
		};
		let pixels = |size| self.scale.pixels(size);
		let tick_box = square_at(draw.rc.left, &draw.rc, pixels(CHECK_BOX_SIZE));
		let label_left = tick_box.right + pixels(CHECK_BOX_GAP);
		let mark_left = label_left + check_box.text_width() + pixels(TIP_MARK_GAP);
		let tip_mark = square_at(mark_left, &draw.rc, pixels(TIP_MARK_SIZE));
		let label = RECT {
			left: label_left,
			right: tip_mark.left,
			..draw.rc
		};
		let painter = self.painter(draw.hdc);
		painter.fill(&draw.rc, &self.window_brush);
		painter.round_box(&tick_box, fill, outline);
		if check_box.is_checked() {
			painter.check_mark(&tick_box, palette.accent_text);
		}
		painter.text_at_left(&label, &check_box.text(), check_box.font(), text);
		painter.tip_mark(&tip_mark, palette.muted_text, check_box.font());
		LRESULT(CDRF_SKIPDEFAULT as isize)
	}

	fn painter(&self, hdc: HDC) -> Painter {
		Painter {
			hdc,
			scale: self.scale,
		}
	}
}

/// Lets a control draw itself in the variant of the palette; called for every
/// control of a window and every window of its thread.
unsafe extern "system" fn apply_to_control(control: HWND, theme: LPARAM) -> BOOL {
	// SAFETY: `Theme::apply` passes a reference that outlives the enumeration.
	let theme = unsafe { &*(theme.0 as *const Theme) };
	let palette = &theme.palette;
	let dark = palette.is_dark;
	let class = class_name(control);
	let variant = |light: PCWSTR, dark_variant: PCWSTR| if dark { dark_variant } else { light };
	// SAFETY: the control is a live window of this thread; the theme names are
	// static and NUL-terminated.
	unsafe {
		let _themed = match class.as_str() {
			"SysListView32" => {
				let list = Control::from(control);
				list.send(LVM_SETBKCOLOR, 0, palette.field.0 as isize);
				list.send(LVM_SETTEXTBKCOLOR, 0, palette.field.0 as isize);
				list.send(LVM_SETTEXTCOLOR, 0, palette.text.0 as isize);
				// Setting the subclass again only replaces the colour it carries.
				let _subclassed = SetWindowSubclass(
					control,
					Some(color_header_text),
					HEADER_TEXT_SUBCLASS,
					palette.text.0 as usize,
				);
				SetWindowTheme(
					control,
					variant(w!("Explorer"), w!("DarkMode_Explorer")),
					None,
				)
			}
			"ScrollBar" => SetWindowTheme(
				control,
				variant(w!("Explorer"), w!("DarkMode_Explorer")),
				None,
			),
			"SysHeader32" => SetWindowTheme(
				control,
				variant(w!("ItemsView"), w!("DarkMode_ItemsView")),
				None,
			),
			// The system has no dark tips: a dark tip drops the visual style, which
			// ignores the colours, and takes those of the palette.
			"tooltips_class32" if dark => {
				let unthemed = SetWindowTheme(control, w!(""), w!(""));
				let tip = Control::from(control);
				tip.send(TTM_SETTIPBKCOLOR, palette.field.0 as usize, 0);
				tip.send(TTM_SETTIPTEXTCOLOR, palette.text.0 as usize, 0);
				unthemed
			}
			"Edit" | "ComboBox" if dark => SetWindowTheme(control, w!("DarkMode_CFD"), None),
			"tooltips_class32" | "Edit" | "ComboBox" => SetWindowTheme(control, None, None),
			_ => Ok(()),
		};
	}
	true.into()
}

/// Gives the column titles of a list view the text colour, which the dark
/// variant of the header leaves black; `text` is the colour. The subclass is
/// removed when the list view is destroyed, as the system requires.
unsafe extern "system" fn color_header_text(
	list: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
	_subclass: usize,
	text: usize,
) -> LRESULT {
	if message == WM_NCDESTROY {
		// SAFETY: the list view is live until this message is handled.
		let _removed =
			unsafe { RemoveWindowSubclass(list, Some(color_header_text), HEADER_TEXT_SUBCLASS) };
	}
	if message == WM_NOTIFY
		// SAFETY: the parameter is that of WM_NOTIFY.
		&& let Some(draw) = unsafe { custom_draw(lparam) }
		&& class_name(draw.hdr.hwndFrom) == "SysHeader32"
	{
		if draw.dwDrawStage == CDDS_PREPAINT {
			return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
		}
		if draw.dwDrawStage == CDDS_ITEMPREPAINT {
			// SAFETY: the device context is the one the header draws the title with.
			unsafe { SetTextColor(draw.hdc, COLORREF(text as u32)) };
			return LRESULT(CDRF_DODEFAULT as isize);
		}
	}
	// SAFETY: the message goes on to the list view as it came.
	unsafe { DefSubclassProc(list, message, wparam, lparam) }
}

fn color_text(hdc: HDC, text: COLORREF, background: COLORREF) {
	// SAFETY: the device context is the one the message carries.
	unsafe {
		SetTextColor(hdc, text);
		SetBkColor(hdc, background);
	}
}

fn class_name(window: HWND) -> String {
	let mut name = [0; LONGEST_CLASS_NAME];
	// SAFETY: the buffer is as long as the function is told.
	let len = unsafe { GetClassNameW(window, &mut name) };
	String::from_utf16_lossy(&name[..len as usize])
}

fn is_button(window: HWND) -> bool {
	class_name(window) == "Button"
}

/// A square of side `size` from `left`, centred on the height of `area`.
fn square_at(left: i32, area: &RECT, size: i32) -> RECT {
	let top = (area.top + area.bottom - size) / 2;
	RECT {
		left,
		top,
		right: left + size,
		bottom: top + size,
	}
}

/// Draws on a device context of a control.
struct Painter {
	hdc: HDC,
	scale: Scale,
}

impl Painter {
	fn fill(&self, area: &RECT, brush: &Brush) {
		// SAFETY: the device context belongs to the control being drawn.
		unsafe { FillRect(self.hdc, area, brush.0) };
	}

	/// Fills the area with the colour through the brush of the device context,
	/// which needs no brush of its own.
	fn fill_color(&self, area: &RECT, color: COLORREF) {
		// SAFETY: the device context belongs to the control being drawn; the stock
		// brush is never deleted.
		unsafe {
			SetDCBrushColor(self.hdc, color);
			FillRect(self.hdc, area, HBRUSH(GetStockObject(DC_BRUSH).0));
		}
	}

	/// Fills the area with a hatched brush, leaving what is under its gaps.
	fn fill_transparent(&self, area: &RECT, brush: &Brush) {
		// SAFETY: the device context belongs to the control being drawn.
		unsafe { SetBkMode(self.hdc, TRANSPARENT) };
		self.fill(area, brush);
	}

	/// A line across the area at the height `y`, in the style of a pen one pixel
	/// thick.
	fn horizontal_line(&self, area: &RECT, y: i32, style: PEN_STYLE, color: COLORREF) {
		let line = [POINT { x: area.left, y }, POINT { x: area.right, y }];
		// SAFETY: the device context belongs to the control being drawn.
		self.with_styled_pen(style, 1, color, || unsafe {
			SetBkMode(self.hdc, TRANSPARENT);
			let _drawn = Polyline(self.hdc, &line);
		});
	}

	fn round_box(&self, area: &RECT, fill: COLORREF, outline: COLORREF) {
		let brush = Brush::new(fill);
		let diameter = self.scale.pixels(CORNER_DIAMETER);
		self.with_pen(1, outline, || {
			// SAFETY: the device context belongs to the control being drawn; the
			// brush is deselected before it is deleted.
			unsafe {
				let previous_brush = SelectObject(self.hdc, brush.0.into());
				let _drawn = RoundRect(
					self.hdc,
					area.left,
					area.top,
					area.right,
					area.bottom,
					diameter,
					diameter,
				);
				SelectObject(self.hdc, previous_brush);
			}
		});
	}

	/// Runs `draw` with the drawing kept inside a rounded box of the given area.
	fn clipped_to_round_box(&self, area: &RECT, draw: impl FnOnce()) {
		let diameter = self.scale.pixels(CORNER_DIAMETER);
		// SAFETY: the device context belongs to the control being drawn; it keeps
		// a copy of the region, which is deleted here.
		unsafe {
			let region = CreateRoundRectRgn(
				area.left,
				area.top,
				area.right,
				area.bottom,
				diameter,
				diameter,
			);
			SelectClipRgn(self.hdc, Some(region));
			draw();
			SelectClipRgn(self.hdc, None);
			let _deleted = DeleteObject(region.into());
		}
	}

	/// A tick across a box of the given area.
	fn check_mark(&self, area: &RECT, color: COLORREF) {
		const GRID: i32 = 16;
		let side = area.right - area.left;
		let at = |x: i32, y: i32| POINT {
			x: area.left + side * x / GRID,
			y: area.top + side * y / GRID,
		};
		let tick = [at(4, 8), at(7, 11), at(12, 5)];
		let thickness = self.scale.pixels(CHECK_MARK_THICKNESS);
		// SAFETY: the device context belongs to the control being drawn.
		self.with_pen(thickness, color, || unsafe {
			let _drawn = Polyline(self.hdc, &tick);
		});
	}

	/// A ring with an "i" in it, which marks a control that has a tip.
	fn tip_mark(&self, area: &RECT, color: COLORREF, font: HGDIOBJ) {
		// SAFETY: the device context belongs to the control being drawn; the stock
		// brush is deselected before the drawing ends, and is never deleted.
		self.with_pen(1, color, || unsafe {
			let previous_brush = SelectObject(self.hdc, GetStockObject(NULL_BRUSH));
			let _drawn = Ellipse(self.hdc, area.left, area.top, area.right, area.bottom);
			SelectObject(self.hdc, previous_brush);
		});
		self.text(area, TIP_LETTER, font, color);
	}

	/// Runs `draw` with a pen of the given thickness, in pixels, and colour.
	fn with_pen(&self, thickness: i32, color: COLORREF, draw: impl FnOnce()) {
		self.with_styled_pen(PS_SOLID, thickness, color, draw);
	}

	fn with_styled_pen(
		&self,
		style: PEN_STYLE,
		thickness: i32,
		color: COLORREF,
		draw: impl FnOnce(),
	) {
		// SAFETY: the device context belongs to the control being drawn; the pen is
		// deselected before it is deleted.
		unsafe {
			let pen = CreatePen(style, thickness, color);
			let previous_pen = SelectObject(self.hdc, pen.into());
			draw();
			SelectObject(self.hdc, previous_pen);
			let _deleted = DeleteObject(pen.into());
		}
	}

	/// Text centred in the area.
	fn text(&self, area: &RECT, text: &str, font: HGDIOBJ, color: COLORREF) {
		self.draw_text(area, text, (font, color), DT_CENTER | DT_VCENTER);
	}

	/// Text at the left of the area, centred vertically.
	fn text_at_left(&self, area: &RECT, text: &str, font: HGDIOBJ, color: COLORREF) {
		self.draw_text(area, text, (font, color), DT_LEFT | DT_VCENTER);
	}

	/// Text at the right of the area, centred vertically.
	fn text_at_right(&self, area: &RECT, text: &str, font: HGDIOBJ, color: COLORREF) {
		self.draw_text(area, text, (font, color), DT_RIGHT | DT_VCENTER);
	}

	/// The width the widest of `texts` takes in `font`, in pixels; none of none.
	fn widest<Texts>(&self, texts: Texts, font: HGDIOBJ) -> i32
	where
		Texts: IntoIterator,
		Texts::Item: AsRef<str>,
	{
		let widths = texts
			.into_iter()
			.map(|text| self.text_width(text.as_ref(), font));
		widths.max().unwrap_or(0)
	}

	/// The width `text` takes in `font`, in pixels.
	fn text_width(&self, text: &str, font: HGDIOBJ) -> i32 {
		let text: Vec<u16> = text.encode_utf16().collect();
		let mut size = SIZE::default();
		// SAFETY: the device context belongs to the control being drawn; the font
		// is the control's own and outlives the call.
		unsafe {
			let previous_font = SelectObject(self.hdc, font);
			let _measured = GetTextExtentPoint32W(self.hdc, &text, &mut size);
			SelectObject(self.hdc, previous_font);
		}
		size.cx
	}

	/// Text at the top left of the area.
	fn text_at_top_left(&self, area: &RECT, text: &str, font: HGDIOBJ, color: COLORREF) {
		self.draw_text(area, text, (font, color), DT_LEFT | DT_TOP);
	}

	fn draw_text(
		&self,
		area: &RECT,
		text: &str,
		(font, color): (HGDIOBJ, COLORREF),
		alignment: DRAW_TEXT_FORMAT,
	) {
		// An empty slice reaches DrawTextW as a dangling pointer, which it reads
		// with an end ellipsis and fails on.
		if text.is_empty() {
			return;
		}
		let mut text: Vec<u16> = text.encode_utf16().collect();
		let mut area = *area;
		// SAFETY: the device context belongs to the control being drawn; the font
		// is the control's own and outlives the call.
		unsafe {
			let previous_font = SelectObject(self.hdc, font);
			SetBkMode(self.hdc, TRANSPARENT);
			SetTextColor(self.hdc, color);
			DrawTextW(
				self.hdc,
				&mut text,
				&mut area,
				// Names may hold an `&`, which would underline the letter after it.
				alignment | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
			);
			SelectObject(self.hdc, previous_font);
		}
	}
}

/// A brush deleted when dropped.
struct Brush(HBRUSH);

impl Brush {
	fn new(color: COLORREF) -> Self {
		// SAFETY: the function only takes a colour.
		Brush(unsafe { CreateSolidBrush(color) })
	}

	/// A brush of lines that go up from left to right, with gaps between them.
	fn hatched(color: COLORREF) -> Self {
		// SAFETY: the function only takes a style and a colour.
		Brush(unsafe { CreateHatchBrush(HS_BDIAGONAL, color) })
	}
}

impl Drop for Brush {
	fn drop(&mut self) {
		// SAFETY: the brush is owned here and selected into no device context.
		let _deleted = unsafe { DeleteObject(self.0.into()) };
	}
}

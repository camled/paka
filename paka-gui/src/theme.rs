//! The colours of the windows: light or dark, as the system sets for apps, and
//! switched while the windows are open. Besides choosing the system's dark
//! variants of the controls, the windows draw their buttons themselves, which the
//! system offers in light colours only, and the pictures of the progress of a
//! task: its legend, its speed chart and its block map, coloured by the settings
//! that compressed the data.

use std::ffi::c_void;

use paka::{CodecSetting, Lzma2Level};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
	BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateHatchBrush, CreatePen,
	CreateRoundRectRgn, CreateSolidBrush, DC_BRUSH, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS,
	DT_LEFT, DT_SINGLELINE, DT_TOP, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, Ellipse,
	FillRect, GetStockObject, HBRUSH, HDC, HGDIOBJ, HS_BDIAGONAL, NULL_BRUSH, PEN_STYLE, PS_DASH,
	PS_DOT, PS_SOLID, Polyline, RoundRect, SRCCOPY, SelectClipRgn, SelectObject, SetBkColor,
	SetBkMode, SetDCBrushColor, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::{
	CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED,
	CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW, CDRF_SKIPDEFAULT, DRAWITEMSTRUCT, LVM_SETBKCOLOR,
	LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR, NM_CUSTOMDRAW, NMCUSTOMDRAW, SetWindowTheme,
	TTM_SETTIPBKCOLOR, TTM_SETTIPTEXTCOLOR,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
	BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_TYPEMASK, EnumChildWindows, EnumThreadWindows,
	GetClassNameW, GetClientRect, GetDlgCtrlID, GetWindowThreadProcessId, WM_CTLCOLORBTN,
	WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_NCDESTROY, WM_NOTIFY,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::codec_ribbon::{CodecRibbon, MapCell};
use crate::controls::{
	CHECK_BOX_GAP, CHECK_BOX_SIZE, Control, MUTED_LABEL_ID, Scale, TIP_MARK_GAP, TIP_MARK_SIZE,
};
use crate::figures::NumberFormat;
use crate::speed_chart::SpeedChart;

/// Where the system keeps whether apps should be light.
const PERSONALIZE_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const APPS_USE_LIGHT_THEME: PCWSTR = w!("AppsUseLightTheme");
/// What WM_SETTINGCHANGE carries when the user switches between light and dark.
const COLOR_SET_CHANGE: &str = "ImmersiveColorSet";
const LONGEST_CLASS_NAME: usize = 256;
/// Identifies the subclass that colours the column titles of list views.
const HEADER_TEXT_SUBCLASS: usize = 1;
// Sizes at the design resolution.
const CORNER_DIAMETER: i32 = 8;
/// Between the square of a setting and its name.
const SWATCH_GAP: i32 = 4;
/// Height of a row of the legend of a task window, in its small font.
const LEGEND_ROW_HEIGHT: i32 = 14;
/// Between the settings of a row of the legend of a task window.
const LEGEND_ITEM_GAP: i32 = 12;
/// Height of the speed chart of a task window.
pub const SPEED_CHART_HEIGHT: i32 = 56;
/// Between the edge of the speed chart and what it draws.
const CHART_PADDING: i32 = 2;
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
/// The side of a cell of the block map, and of the square that shows the colour
/// of a setting in the legend.
const CELL_SIZE: i32 = 6;
const CELL_GAP: i32 = 1;
/// Height of the block map of a task window.
pub const BLOCK_MAP_HEIGHT: i32 = BLOCK_MAP_ROWS * (CELL_SIZE + CELL_GAP) - CELL_GAP;
/// How much a cell of data that did not compress at all fades towards the
/// background; the better its data compressed, the less it fades.
const UNCOMPRESSED_FADE: f64 = 0.6;
/// The highest levels of Zstandard counted as fast, normal and strong; above them,
/// the strongest.
const FAST_ZSTD_LEVEL: i32 = 3;
const NORMAL_ZSTD_LEVEL: i32 = 6;
const STRONG_ZSTD_LEVEL: i32 = 12;
const CHECK_MARK_THICKNESS: i32 = 2;
/// The letter in the mark of a control that has a tip.
const TIP_LETTER: &str = "i";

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
	settings: SettingColors,
}

/// The colours of the settings of the codecs: cool for Zstandard, warm for LZMA2,
/// the darker the stronger.
#[derive(Clone, Copy)]
struct SettingColors {
	fast_zstd: COLORREF,
	zstd: COLORREF,
	strong_zstd: COLORREF,
	strongest_zstd: COLORREF,
	fast_lzma2: COLORREF,
	normal_lzma2: COLORREF,
	strong_lzma2: COLORREF,
	maximum_lzma2: COLORREF,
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
	settings: SettingColors {
		fast_zstd: rgb(0x2A, 0xA1, 0x98),
		zstd: rgb(0x1F, 0x7F, 0xC4),
		strong_zstd: rgb(0x3B, 0x4F, 0xC4),
		strongest_zstd: rgb(0x6A, 0x3F, 0xC1),
		fast_lzma2: rgb(0xE0, 0xA0, 0x20),
		normal_lzma2: rgb(0xD9, 0x70, 0x1F),
		strong_lzma2: rgb(0xC0, 0x40, 0x2A),
		maximum_lzma2: rgb(0xA8, 0x32, 0x6E),
	},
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
	settings: SettingColors {
		fast_zstd: rgb(0x3C, 0xC9, 0xBD),
		zstd: rgb(0x4C, 0xA8, 0xEC),
		strong_zstd: rgb(0x74, 0x84, 0xF0),
		strongest_zstd: rgb(0x9D, 0x7B, 0xF0),
		fast_lzma2: rgb(0xF2, 0xBE, 0x4A),
		normal_lzma2: rgb(0xF0, 0x90, 0x4A),
		strong_lzma2: rgb(0xEE, 0x6A, 0x52),
		maximum_lzma2: rgb(0xE0, 0x60, 0x9E),
	},
};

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

/// A setting of the legend of a task window, with its name and share, and where
/// it goes: one after another, on the next row when the row has no room left.
struct LegendItem {
	setting: CodecSetting,
	label: String,
	/// From the left of the legend, in pixels.
	left: i32,
	row: usize,
}

/// How many rows the legend of `ribbon` takes when `legend` shows it in `width`
/// pixels.
pub fn legend_rows(legend: Control, ribbon: &CodecRibbon, width: i32, scale: Scale) -> usize {
	legend_items(legend, ribbon, width, scale)
		.last()
		.map_or(0, |item| item.row + 1)
}

/// The settings of the legend of `ribbon`, which `legend` shows in `width`
/// pixels, each where it goes.
fn legend_items(
	legend: Control,
	ribbon: &CodecRibbon,
	width: i32,
	scale: Scale,
) -> impl Iterator<Item = LegendItem> + '_ {
	let swatch = scale.pixels(CELL_SIZE + SWATCH_GAP);
	let gap = scale.pixels(LEGEND_ITEM_GAP);
	let (mut left, mut row) = (0, 0);
	ribbon.legend().map(move |(setting, label)| {
		let item_width = swatch + legend.width_of(&label);
		if left > 0 && left + item_width > width {
			(left, row) = (0, row + 1);
		}
		let item = LegendItem {
			setting,
			label,
			left,
			row,
		};
		left += item_width + gap;
		item
	})
}

/// Height of a legend of `rows` rows, at the design resolution.
pub fn legend_height(rows: usize) -> i32 {
	rows as i32 * LEGEND_ROW_HEIGHT
}

impl Palette {
	/// The colour of the data compressed with `setting`; the accent colour where
	/// nothing compressed it.
	fn setting_color(&self, setting: Option<CodecSetting>) -> COLORREF {
		let colors = &self.settings;
		match setting {
			None => self.accent,
			Some(CodecSetting::Zstd { level, .. }) if level <= FAST_ZSTD_LEVEL => colors.fast_zstd,
			Some(CodecSetting::Zstd { level, .. }) if level <= NORMAL_ZSTD_LEVEL => colors.zstd,
			Some(CodecSetting::Zstd { level, .. }) if level <= STRONG_ZSTD_LEVEL => {
				colors.strong_zstd
			}
			Some(CodecSetting::Zstd { .. }) => colors.strongest_zstd,
			Some(CodecSetting::Lzma2(level)) => match level {
				Lzma2Level::Fast => colors.fast_lzma2,
				Lzma2Level::Normal => colors.normal_lzma2,
				Lzma2Level::Strong => colors.strong_lzma2,
				Lzma2Level::Maximum => colors.maximum_lzma2,
			},
		}
	}

	/// The variant the system sets for apps; light when it says nothing.
	pub fn of_system() -> Self {
		let mut is_light = 1u32;
		let mut size = size_of::<u32>() as u32;
		// SAFETY: the value is a DWORD, and the buffer is a live DWORD of the size
		// the function is told.
		let read = unsafe {
			RegGetValueW(
				HKEY_CURRENT_USER,
				PERSONALIZE_KEY,
				APPS_USE_LIGHT_THEME,
				RRF_RT_REG_DWORD,
				None,
				Some((&raw mut is_light).cast::<c_void>()),
				Some(&raw mut size),
			)
		};
		match read.is_ok() && is_light == 0 {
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

/// A palette with the brushes a window paints with.
pub struct Theme {
	palette: Palette,
	scale: Scale,
	window_brush: Brush,
	field_brush: Brush,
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
				// SAFETY: the parameter of WM_NOTIFY points to a notification header,
				// and a custom draw notification begins an NMCUSTOMDRAW.
				let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
				(draw.hdr.code == NM_CUSTOMDRAW && is_button(draw.hdr.hwndFrom))
					.then(|| self.draw_any_button(draw))
			}
			_ => None,
		}
	}

	/// Draws the legend of the settings of a task window where [`legend_items`]
	/// puts them: for each, a square of its colour, then its name and share.
	pub fn draw_legend(&self, item: &DRAWITEMSTRUCT, ribbon: &CodecRibbon) {
		let legend = Control::from(item.hwndItem);
		self.draw_buffered(item, |painter, area| {
			self.paint_legend(painter, area, ribbon, legend);
		});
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

	/// Draws the block map of a task window: the work of the stage in square
	/// cells, column by column from the left, each in the colour of the setting
	/// that compressed most of it, the fainter the worse its data compressed, and
	/// filled from the bottom as far as it is done; then the cells of the duplicates,
	/// hatched, which the stage does not read.
	pub fn draw_block_map(
		&self,
		item: &DRAWITEMSTRUCT,
		ribbon: &CodecRibbon,
		duplicate_bytes: u64,
	) {
		self.draw_buffered(item, |painter, area| {
			self.paint_block_map(painter, area, ribbon, duplicate_bytes);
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
		let label = NumberFormat::user().speed(top_speed);
		painter.text_at_top_left(&plot, &label, font, palette.muted_text);
	}

	fn paint_block_map(
		&self,
		painter: &Painter,
		area: RECT,
		ribbon: &CodecRibbon,
		duplicate_bytes: u64,
	) {
		let palette = &self.palette;
		painter.fill(&area, &self.window_brush);
		let cell_size = self.scale.pixels(CELL_SIZE);
		let pitch = cell_size + self.scale.pixels(CELL_GAP);
		let columns = (area.right - area.left + pitch - cell_size) / pitch;
		let count = (columns * BLOCK_MAP_ROWS).max(0) as usize;
		let work = ribbon.total_work();
		let whole = work + duplicate_bytes;
		let work_cells = match whole {
			0 => count,
			_ => (count as f64 * work as f64 / whole as f64).round() as usize,
		};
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
		let duplicates = Brush::hatched(palette.muted_text);
		for index in work_cells..count {
			let cell = cell_at(index);
			painter.fill_color(&cell, palette.border);
			painter.fill_transparent(&cell, &duplicates);
		}
	}

	fn draw_map_cell(&self, painter: &Painter, area: &RECT, cell: MapCell) {
		let palette = &self.palette;
		painter.fill_color(area, palette.border);
		let height = f64::from(area.bottom - area.top);
		let done = RECT {
			top: area.bottom - (height * cell.filled).round() as i32,
			..*area
		};
		if done.top < done.bottom {
			let fade = cell
				.ratio
				.map_or(0.0, |ratio| ratio.min(1.0) * UNCOMPRESSED_FADE);
			let color = mix(palette.setting_color(cell.setting), palette.field, fade);
			painter.fill_color(&done, color);
		}
	}

	fn paint_legend(&self, painter: &Painter, area: RECT, ribbon: &CodecRibbon, legend: Control) {
		painter.fill(&area, &self.window_brush);
		let pixels = |size| self.scale.pixels(size);
		let font = legend.font();
		let width = area.right - area.left;
		for LegendItem {
			setting,
			label,
			left,
			row,
		} in legend_items(legend, ribbon, width, self.scale)
		{
			let top = area.top + row as i32 * pixels(LEGEND_ROW_HEIGHT);
			let cell = RECT {
				left: area.left + left,
				top,
				right: area.right,
				bottom: top + pixels(LEGEND_ROW_HEIGHT),
			};
			let color = self.palette.setting_color(Some(setting));
			let swatch = square_at(cell.left, &cell, pixels(CELL_SIZE));
			painter.fill_color(&swatch, color);
			let text = RECT {
				left: swatch.right + pixels(SWATCH_GAP),
				..cell
			};
			painter.text_at_left(&text, &label, font, self.palette.muted_text);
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
	if message == WM_NOTIFY {
		// SAFETY: the parameter of WM_NOTIFY points to a notification header, and a
		// custom draw notification begins an NMCUSTOMDRAW.
		let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
		if draw.hdr.code == NM_CUSTOMDRAW && class_name(draw.hdr.hwndFrom) == "SysHeader32" {
			if draw.dwDrawStage == CDDS_PREPAINT {
				return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
			}
			if draw.dwDrawStage == CDDS_ITEMPREPAINT {
				// SAFETY: the device context is the one the header draws the title with.
				unsafe { SetTextColor(draw.hdc, COLORREF(text as u32)) };
				return LRESULT(CDRF_DODEFAULT as isize);
			}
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
				alignment | DT_SINGLELINE | DT_END_ELLIPSIS,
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

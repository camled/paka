//! Numbers, sizes and times written the way the user's locale writes them.

use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL, LOCALE_STHOUSAND};
use windows::core::PCWSTR;

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
const UNIT_STEP: f64 = 1024.0;
/// Sizes in units above bytes show tenths.
const TENTHS: f64 = 10.0;
const DIGITS_PER_GROUP: usize = 3;
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 3600;
/// The longest separator a locale may define, with its terminator.
const LONGEST_SEPARATOR: usize = 4;
/// Stands for a figure that cannot be told yet.
pub const UNKNOWN: &str = "—";

/// The separators of the numbers in a locale.
pub struct NumberFormat {
	decimal: String,
	thousands: String,
}

impl NumberFormat {
	/// The format of the user's locale, read once: the windows do not follow a
	/// change of the locale while they are open.
	pub fn user() -> &'static Self {
		static USER: OnceLock<NumberFormat> = OnceLock::new();
		USER.get_or_init(|| NumberFormat {
			decimal: user_locale_info(LOCALE_SDECIMAL).unwrap_or_else(|| ".".to_owned()),
			thousands: user_locale_info(LOCALE_STHOUSAND).unwrap_or_else(|| ",".to_owned()),
		})
	}

	/// A whole number with the digits grouped, such as `1 234 567`.
	pub fn count(&self, number: u64) -> String {
		let digits = number.to_string();
		let mut grouped = String::with_capacity(digits.len() * 2);
		for (position, digit) in digits.chars().enumerate() {
			if position != 0 && (digits.len() - position).is_multiple_of(DIGITS_PER_GROUP) {
				grouped.push_str(&self.thousands);
			}
			grouped.push(digit);
		}
		grouped
	}

	/// A size with a binary unit, such as `12,4 GB`.
	pub fn bytes(&self, size: u64) -> String {
		let mut value = size as f64;
		let mut unit = 0;
		while rounded_to_tenths(value) >= UNIT_STEP && unit < UNITS.len() - 1 {
			value /= UNIT_STEP;
			unit += 1;
		}
		match unit {
			0 => format!("{} B", self.count(size)),
			_ => format!("{} {}", self.tenths(value), UNITS[unit]),
		}
	}

	/// A speed with the unit [`NumberFormat::bytes`] picks, such as `5,2 GB/s`.
	pub fn speed(&self, bytes_per_second: f64) -> String {
		format!("{}/s", self.bytes(bytes_per_second.round() as u64))
	}

	/// A part of a whole in whole percents, such as `98%`.
	pub fn percent(&self, part: u64, whole: u64) -> String {
		match whole {
			0 => UNKNOWN.to_owned(),
			_ => self.share(part as f64 / whole as f64),
		}
	}

	/// A share, from 0 to 1, in whole percents, such as `98%`.
	pub fn share(&self, share: f64) -> String {
		format!("{:.0}%", share * 100.0)
	}

	/// A number with tenths, such as `12,4`.
	pub fn tenths(&self, value: f64) -> String {
		format!("{value:.1}").replace('.', &self.decimal)
	}
}

/// The value as [`NumberFormat::bytes`] shows it.
fn rounded_to_tenths(value: f64) -> f64 {
	(value * TENTHS).round() / TENTHS
}

/// A duration as a clock shows it, such as `4:05` or `1:04:05`.
pub fn clock(duration: Duration) -> String {
	let total = duration.as_secs();
	let (hours, minutes, seconds) = (
		total / SECONDS_PER_HOUR,
		total % SECONDS_PER_HOUR / SECONDS_PER_MINUTE,
		total % SECONDS_PER_MINUTE,
	);
	match hours {
		0 => format!("{minutes}:{seconds:02}"),
		_ => format!("{hours}:{minutes:02}:{seconds:02}"),
	}
}

fn user_locale_info(kind: u32) -> Option<String> {
	let mut text = [0; LONGEST_SEPARATOR];
	// SAFETY: a null locale name means the user's locale; the buffer is as long as
	// the function is told.
	let len = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut text)) };
	let len = usize::try_from(len).ok()?.checked_sub(1)?;
	Some(String::from_utf16_lossy(&text[..len]))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn polish() -> NumberFormat {
		NumberFormat {
			decimal: ",".to_owned(),
			thousands: "\u{A0}".to_owned(),
		}
	}

	#[test]
	fn a_count_groups_its_digits_with_the_thousands_separator() {
		assert_eq!(polish().count(1_234_567), "1\u{A0}234\u{A0}567");
	}

	#[test]
	fn a_size_takes_the_largest_unit_below_it_and_the_decimal_separator() {
		assert_eq!(polish().bytes(1536 * 1024), "1,5 MB");
	}

	#[test]
	fn a_size_that_rounds_up_to_the_next_unit_takes_that_unit() {
		assert_eq!(polish().bytes(1024 * 1024 - 1), "1,0 MB");
	}

	#[test]
	fn a_size_below_a_kilobyte_is_in_bytes() {
		assert_eq!(polish().bytes(512), "512 B");
	}

	#[test]
	fn a_speed_takes_the_unit_that_suits_it() {
		let bytes_per_second = 5_358.0 * 1024.0 * 1024.0;
		assert_eq!(polish().speed(bytes_per_second), "5,2 GB/s");
	}

	#[test]
	fn a_part_of_nothing_is_unknown() {
		assert_eq!(polish().percent(1, 0), UNKNOWN);
	}

	#[test]
	fn a_clock_shows_hours_only_when_there_are_any() {
		assert_eq!(clock(Duration::from_secs(245)), "4:05");
		assert_eq!(clock(Duration::from_secs(3845)), "1:04:05");
	}
}

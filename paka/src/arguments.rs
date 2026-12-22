//! Turns the command line into a command.

use std::ffi::OsString;
use std::path::PathBuf;
use std::str::FromStr;
use std::vec;

use lexopt::prelude::*;
use lexopt::{Error, Parser};
use paka::{
	AutoCompression, CodecSetting, Compression, ExistingFiles, ExtractOptions, FixedCompression,
	Lzma2Level, PackOptions, Preference, Priority, default_threads,
};

use crate::commands::{Command, Extract, Find, Help, List, Pack, Prioritized, Version};

type Parsed = Result<Box<dyn Command>, Error>;

/// The Zstandard level of fixed compression unless another is requested.
const DEFAULT_ZSTD_LEVEL: i32 = 5;
/// The block size of fixed compression unless another is requested.
pub(crate) const DEFAULT_FIXED_BLOCK_SIZE: u32 = 4 << 20;

/// The suffixes a size may end with, and the bytes each stands for.
const SIZE_UNITS: [(char, u64); 3] = [('K', 1 << 10), ('M', 1 << 20), ('G', 1 << 30)];

/// Reads the arguments of the process.
pub fn parse() -> Parsed {
	let mut parser = Parser::from_env();
	if asks_for_help(&mut parser)? {
		return Ok(Box::new(Help));
	}
	let Some(first) = parser.next()? else {
		return Ok(Box::new(Help));
	};
	match first {
		Long("version") => Ok(Box::new(Version)),
		Value(name) => match name.string()?.as_str() {
			"pack" => pack(parser),
			"list" => list(parser),
			"find" => find(parser),
			"extract" => extract(parser),
			unknown => Err(format!("Unknown command: {unknown}").into()),
		},
		option => Err(option.unexpected()),
	}
}

/// Whether help is asked for anywhere among the options, whatever the command.
fn asks_for_help(parser: &mut Parser) -> Result<bool, Error> {
	let arguments = parser.raw_args()?;
	let mut options = arguments
		.as_slice()
		.iter()
		.take_while(|argument| *argument != "--");
	Ok(options.any(|argument| argument == "-h" || argument == "--help"))
}

fn pack(mut parser: Parser) -> Parsed {
	let mut options = PackOptions::default();
	let mut priority = Priority::default();
	let mut is_encrypted = false;
	let mut values = Vec::new();
	let mut compression = CompressionArguments::default();
	while let Some(argument) = parser.next()? {
		match argument {
			Short('l') | Long("level") => compression.level = Some(parser.value()?.parse()?),
			Long("min-speed") => compression.min_speed = Some(size(&mut parser)?),
			Short('c') | Long("codec") => compression.codec = Some(parser.value()?.string()?),
			Long("encrypt") => is_encrypted = true,
			Short('b') | Long("block") => compression.block_size = Some(size(&mut parser)?),
			Short('t') | Long("threads") => options.threads = parser.value()?.parse()?,
			Short('p') | Long("priority") => priority = parser.value()?.parse()?,
			Value(value) => values.push(value),
			option => return Err(option.unexpected()),
		}
	}
	options.compression = compression.compression()?;
	let mut values = values.into_iter();
	let archive = required(&mut values, "archive")?.into();
	let sources: Vec<PathBuf> = values.map(PathBuf::from).collect();
	if sources.is_empty() {
		return Err(missing("source"));
	}
	let command = Box::new(Pack {
		archive,
		sources,
		options,
		is_encrypted,
	});
	Ok(Box::new(Prioritized { priority, command }))
}

fn list(parser: Parser) -> Parsed {
	let mut values = values_only(parser)?;
	let list = List {
		archive: required(&mut values, "archive")?.into(),
		directory: values.next().map(ValueExt::string).transpose()?,
	};
	reject_rest(values)?;
	Ok(Box::new(list))
}

fn find(parser: Parser) -> Parsed {
	let mut values = values_only(parser)?;
	let find = Find {
		archive: required(&mut values, "archive")?.into(),
		fragment: required(&mut values, "fragment")?.string()?,
	};
	reject_rest(values)?;
	Ok(Box::new(find))
}

fn extract(mut parser: Parser) -> Parsed {
	let mut threads = default_threads();
	let mut priority = Priority::default();
	let mut existing = ExistingFiles::default();
	let mut values = Vec::new();
	while let Some(argument) = parser.next()? {
		match argument {
			Short('t') | Long("threads") => threads = parser.value()?.parse()?,
			Short('p') | Long("priority") => priority = parser.value()?.parse()?,
			Long("existing") => existing = parser.value()?.parse()?,
			Value(value) => values.push(value),
			option => return Err(option.unexpected()),
		}
	}
	let mut values = values.into_iter();
	let archive = required(&mut values, "archive")?.into();
	let destination = required(&mut values, "destination")?.into();
	let extract = Extract {
		archive,
		options: ExtractOptions {
			destination,
			threads,
			existing,
		},
		paths: values.map(ValueExt::string).collect::<Result<_, _>>()?,
	};
	let command = Box::new(extract);
	Ok(Box::new(Prioritized { priority, command }))
}

/// A level given with --level: adaptive, `a1` to `a5`, or fixed, `1` to `5`.
#[derive(Clone, Copy)]
enum Level {
	Adaptive(Preference),
	Fixed(FixedCompression),
}

impl FromStr for Level {
	type Err = String;

	fn from_str(text: &str) -> Result<Self, String> {
		if let Ok(preference) = text.parse() {
			return Ok(Level::Adaptive(preference));
		}
		text.parse::<usize>()
			.ok()
			.and_then(|level| FixedCompression::LEVELS.get(level.checked_sub(1)?))
			.map(|&fixed| Level::Fixed(fixed))
			.ok_or_else(|| format!("Unknown level: {text}; expected a1 to a5 or 1 to 5"))
	}
}

/// The options of compression, as given on the command line.
#[derive(Default)]
struct CompressionArguments {
	level: Option<Level>,
	min_speed: Option<u64>,
	codec: Option<String>,
	block_size: Option<u64>,
}

impl CompressionArguments {
	/// The compression they ask for: the level given, or a codec of one's own, or
	/// else the adaptive level a3.
	fn compression(self) -> Result<Compression, Error> {
		let level = match (self.level, &self.codec) {
			(Some(_), Some(_)) => return Err("--level does not go with --codec".into()),
			(Some(level), None) => level,
			(None, None) if self.block_size.is_none() => Level::Adaptive(Preference::NORMAL),
			(None, codec) => Level::Fixed(FixedCompression {
				codec: codec_setting(codec.as_deref().unwrap_or("zstd"))?,
				block_size: DEFAULT_FIXED_BLOCK_SIZE,
			}),
		};
		match level {
			Level::Adaptive(_) if self.block_size.is_some() => {
				Err("--block does not go with an adaptive level".into())
			}
			Level::Fixed(_) if self.min_speed.is_some() => {
				Err("--min-speed goes only with an adaptive level".into())
			}
			Level::Adaptive(preference) => Ok(Compression::Auto(AutoCompression {
				preference,
				min_speed: self.min_speed,
			})),
			Level::Fixed(fixed) => Ok(Compression::Fixed(FixedCompression {
				// A size beyond the type is beyond the sizes a block may have:
				// packing says so.
				block_size: self.block_size.map_or(fixed.block_size, |size| {
					u32::try_from(size).unwrap_or(u32::MAX)
				}),
				..fixed
			})),
		}
	}
}

/// The setting of a codec given as its name and, after a colon, its level, or with
/// the default level.
fn codec_setting(text: &str) -> Result<CodecSetting, Error> {
	let (codec, level) = text
		.split_once(':')
		.map_or((text, None), |(codec, level)| (codec, Some(level)));
	match codec {
		"zstd" => Ok(CodecSetting::Zstd {
			level: parsed(level)?.unwrap_or(DEFAULT_ZSTD_LEVEL),
		}),
		"lzma" => Ok(CodecSetting::Lzma2(
			parsed(level)?.unwrap_or(Lzma2Level::Normal),
		)),
		unknown => Err(format!("Unknown codec: {unknown}; expected zstd or lzma").into()),
	}
}

fn parsed<T: FromStr<Err: ToString>>(text: Option<&str>) -> Result<Option<T>, Error> {
	let parse = |text: &str| {
		text.parse()
			.map_err(|error: T::Err| Error::from(error.to_string()))
	};
	text.map(parse).transpose()
}

/// The value of the option just read, as a size: bytes, or a number of the unit its
/// last letter names.
fn size(parser: &mut Parser) -> Result<u64, Error> {
	let text = parser.value()?.string()?.to_ascii_uppercase();
	let (digits, unit) = SIZE_UNITS
		.iter()
		.find_map(|&(suffix, unit)| Some((text.strip_suffix(suffix)?, unit)))
		.unwrap_or((&text, 1));
	let size = digits
		.parse::<u64>()
		.ok()
		.and_then(|number| number.checked_mul(unit));
	size.ok_or_else(|| format!("Invalid size: {text}").into())
}

/// The arguments of a command that takes no options.
fn values_only(mut parser: Parser) -> Result<vec::IntoIter<OsString>, Error> {
	let mut values = Vec::new();
	while let Some(argument) = parser.next()? {
		match argument {
			Value(value) => values.push(value),
			option => return Err(option.unexpected()),
		}
	}
	Ok(values.into_iter())
}

fn required(values: &mut vec::IntoIter<OsString>, name: &str) -> Result<OsString, Error> {
	values.next().ok_or_else(|| missing(name))
}

fn missing(name: &str) -> Error {
	format!("Missing <{name}>").into()
}

fn reject_rest(mut values: vec::IntoIter<OsString>) -> Result<(), Error> {
	match values.next() {
		Some(extra) => Err(format!("Unexpected argument: {}", extra.display()).into()),
		None => Ok(()),
	}
}

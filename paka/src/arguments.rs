//! Turns the command line into a command.

use std::ffi::OsString;
use std::path::PathBuf;
use std::vec;

use lexopt::prelude::*;
use lexopt::{Error, Parser};
use paka::{ExtractOptions, PackOptions, PackTask, Priority, default_threads};

use crate::commands::{Command, Extract, Find, Help, List, Pack, Prioritized};

type Parsed = Result<Box<dyn Command>, Error>;

/// The suffixes a size may end with, and the bytes each stands for.
const SIZE_UNITS: [(char, u32); 3] = [('K', 1 << 10), ('M', 1 << 20), ('G', 1 << 30)];

/// Reads the arguments of the process.
pub fn parse() -> Parsed {
	let mut parser = Parser::from_env();
	let Some(first) = parser.next()? else {
		return Ok(Box::new(Help));
	};
	match first {
		Short('h') | Long("help") => Ok(Box::new(Help)),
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

fn pack(mut parser: Parser) -> Parsed {
	let mut options = PackOptions::default();
	let mut priority = Priority::default();
	let mut values = Vec::new();
	while let Some(argument) = parser.next()? {
		match argument {
			Short('l') | Long("level") => options.level = parser.value()?.parse()?,
			Short('t') | Long("threads") => options.threads = parser.value()?.parse()?,
			Short('p') | Long("priority") => priority = parser.value()?.parse()?,
			Short('s') | Long("small-block") => options.blocks.small = size(&mut parser)?,
			Short('b') | Long("large-block") => options.blocks.large = size(&mut parser)?,
			Long("long") => options.long_distance = true,
			Value(value) => values.push(value),
			option => return Err(option.unexpected()),
		}
	}
	let mut values = values.into_iter();
	let archive = required(&mut values, "archive")?.into();
	let sources: Vec<PathBuf> = values.map(PathBuf::from).collect();
	if sources.is_empty() {
		return Err(missing("source"));
	}
	let command = Box::new(Pack(PackTask::new(archive, sources, options)));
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
	let mut values = Vec::new();
	while let Some(argument) = parser.next()? {
		match argument {
			Short('t') | Long("threads") => threads = parser.value()?.parse()?,
			Short('p') | Long("priority") => priority = parser.value()?.parse()?,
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
		},
		paths: values.map(ValueExt::string).collect::<Result<_, _>>()?,
	};
	let command = Box::new(extract);
	Ok(Box::new(Prioritized { priority, command }))
}

/// The value of the option just read, as a size: bytes, or a number of the unit its
/// last letter names.
fn size(parser: &mut Parser) -> Result<u32, Error> {
	let text = parser.value()?.string()?.to_ascii_uppercase();
	let (digits, unit) = SIZE_UNITS
		.iter()
		.find_map(|&(suffix, unit)| Some((text.strip_suffix(suffix)?, unit)))
		.unwrap_or((&text, 1));
	let size = digits
		.parse::<u32>()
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

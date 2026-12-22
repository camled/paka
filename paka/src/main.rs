//! The `paka` command line: a thin front end over the library.

mod arguments;
mod commands;
mod panel;
mod password;

use std::process::ExitCode;

use commands::Completion;

const EXIT_SKIPPED_FILES: u8 = 1;
const EXIT_FAILED: u8 = 2;

fn main() -> ExitCode {
	let command = match arguments::parse() {
		Ok(command) => command,
		Err(error) => {
			eprintln!("{error}\n\n{}", commands::usage());
			return ExitCode::from(EXIT_FAILED);
		}
	};
	match command.run() {
		Ok(Completion::Whole) => ExitCode::SUCCESS,
		Ok(Completion::WithSkippedFiles) => ExitCode::from(EXIT_SKIPPED_FILES),
		Err(error) => {
			eprintln!("{error}");
			ExitCode::from(EXIT_FAILED)
		}
	}
}

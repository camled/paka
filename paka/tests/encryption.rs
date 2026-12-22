//! Archives encrypted with a password.

mod common;

use std::fs::{self, File};
use std::os::windows::fs::FileExt;

use common::{DEFAULT_CODEC, Fixture, KIBIBYTE, MEBIBYTE, data, fixed, noise, tree};
use paka::{
	Archive, CodecSetting, Error, InvalidInput, Lzma2Level, PackOptions, PackSummary, Password,
	Progress,
};

/// The lengths of the parts of an archive that lie at places the tests change.
const HEADER_LEN: u64 = 16;
const LOCKED_KEY_LEN: u64 = 76;
const FOOTER_LEN: u64 = 24;

fn password(text: &str) -> Password {
	Password::new(text.into()).expect("the text is not empty")
}

fn encrypted(options: PackOptions) -> PackOptions {
	PackOptions {
		password: Some(password("secret")),
		..options
	}
}

/// Opens the archive of the fixture with its password and extracts all of it.
fn extract(fixture: &Fixture) -> Result<(), Error> {
	let archive = Archive::open_with(&fixture.archive(), Some(&password("secret")))?;
	let extracted = archive.extract(
		&archive.select_all(),
		&fixture.extract_options(),
		&Progress::new(),
	);
	extracted.map(|failures| assert!(failures.is_empty()))
}

fn add(fixture: &Fixture, options: &PackOptions) -> Result<PackSummary, Error> {
	fixture.add_sources_with(&["extra"], options, &Progress::new())
}

fn change_byte(fixture: &Fixture, position: u64) {
	let options = File::options()
		.read(true)
		.write(true)
		.open(fixture.archive());
	let archive = options.unwrap();
	let mut byte = [0];
	archive.seek_read(&mut byte, position).unwrap();
	archive.seek_write(&[byte[0] ^ 1], position).unwrap();
}

fn position_of_index(fixture: &Fixture) -> u64 {
	let archive = fs::read(fixture.archive()).unwrap();
	let footer = &archive[archive.len() - FOOTER_LEN as usize..];
	u64::from_le_bytes(footer[..8].try_into().unwrap())
}

#[test]
fn an_encrypted_archive_gives_back_its_files() {
	for codec in [DEFAULT_CODEC, CodecSetting::Lzma2(Lzma2Level::Fast)] {
		let fixture = Fixture::new();
		fixture.write("source\\small.txt", b"small");
		fixture.write("source\\empty.txt", b"");
		fixture.write("source\\dir\\large.bin", &data(3 * MEBIBYTE, 1));
		fixture.write("source\\dir\\copy.bin", &data(3 * MEBIBYTE, 1));
		fixture.write("source\\noise.bin", &noise(MEBIBYTE, 2));

		fixture.pack_with(&encrypted(fixed(codec, 1 << 20)));
		extract(&fixture).unwrap();

		assert_eq!(fixture.extracted_tree(), fixture.source_tree());
	}
}

#[test]
fn an_encrypted_archive_without_files_can_be_opened() {
	let fixture = Fixture::new();
	fixture.create_directory("source\\empty");

	fixture.pack_with(&encrypted(PackOptions::default()));
	extract(&fixture).unwrap();

	assert!(fixture.path("extracted\\source\\empty").is_dir());
}

#[test]
fn an_encrypted_archive_opens_only_with_its_password() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"contents");
	fixture.pack_with(&encrypted(PackOptions::default()));
	let path = fixture.archive();

	let without = Archive::open(&path);
	let with_another = Archive::open_with(&path, Some(&password("Secret")));

	assert!(matches!(without, Err(Error::PasswordNeeded)));
	assert!(matches!(with_another, Err(Error::WrongPassword)));
}

#[test]
fn an_encrypted_archive_shows_neither_names_nor_contents() {
	let contents = noise(4 * KIBIBYTE, 1);
	let shows = |options: &PackOptions| {
		let fixture = Fixture::new();
		fixture.write("source\\telling-name.bin", &contents);
		fixture.pack_with(options);
		let archive = fs::read(fixture.archive()).unwrap();
		let holds = |part: &[u8]| archive.windows(part.len()).any(|window| window == part);
		(holds(b"telling-name"), holds(&contents[..64]))
	};

	// Without encryption both are there to be seen.
	assert_eq!(shows(&fixed(DEFAULT_CODEC, 1 << 20)), (true, true));
	assert_eq!(
		shows(&encrypted(fixed(DEFAULT_CODEC, 1 << 20))),
		(false, false)
	);
}

#[test]
fn a_change_anywhere_in_an_encrypted_archive_is_found() {
	let fixture = Fixture::new();
	fixture.write("source\\file.bin", &noise(64 * KIBIBYTE, 1));
	let len = fixture
		.pack_with(&encrypted(PackOptions::default()))
		.archive_bytes;
	let index = position_of_index(&fixture);
	let first_block = HEADER_LEN + LOCKED_KEY_LEN;
	// The version, the parts of the locked key, a block, the index and the footer.
	let salt = HEADER_LEN;
	let places = [
		4,
		salt,
		salt + 16,
		salt + 28,
		salt + 44,
		first_block,
		index - 1,
		index,
		index + 12,
		index + 28,
		len - FOOTER_LEN - 1,
		len - FOOTER_LEN,
		len - 1,
	];

	for place in places {
		change_byte(&fixture, place);
		assert!(extract(&fixture).is_err(), "a change at {place} was missed");
		change_byte(&fixture, place);
	}

	extract(&fixture).unwrap();
}

#[test]
fn blocks_put_in_the_place_of_one_another_are_found() {
	let fixture = Fixture::new();
	let len = 64 * KIBIBYTE;
	fixture.write("source\\a.bin", &noise(len, 1));
	fixture.write("source\\b.bin", &noise(len, 2));
	fixture.pack_with(&encrypted(fixed(DEFAULT_CODEC, len as u32)));
	let mut archive = fs::read(fixture.archive()).unwrap();
	let first = (HEADER_LEN + LOCKED_KEY_LEN) as usize;
	let blocks = &mut archive[first..position_of_index(&fixture) as usize];
	// Noise is stored as it is, so both blocks are of one length.
	assert!(blocks.len() > 2 * len && blocks.len().is_multiple_of(2));
	let (a, b) = blocks.split_at_mut(blocks.len() / 2);
	a.swap_with_slice(b);
	fs::write(fixture.archive(), archive).unwrap();

	assert!(matches!(extract(&fixture), Err(Error::Corrupt(_))));
}

#[test]
fn files_added_to_an_encrypted_archive_are_encrypted_too() {
	let fixture = Fixture::new();
	fixture.write("source\\kept.bin", &data(MEBIBYTE, 1));
	fixture.pack_with(&encrypted(PackOptions::default()));
	let added = noise(4 * KIBIBYTE, 2);
	fixture.write("extra\\added.bin", &added);

	add(&fixture, &encrypted(PackOptions::default())).unwrap();
	extract(&fixture).unwrap();

	assert_eq!(fixture.extracted_tree(), fixture.source_tree());
	assert_eq!(
		tree(&fixture.path("extracted\\extra")),
		tree(&fixture.path("extra"))
	);
	let archive = fs::read(fixture.archive()).unwrap();
	assert!(!archive.windows(64).any(|window| window == &added[..64]));
}

#[test]
fn adding_to_an_encrypted_archive_takes_its_password() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"contents");
	fixture.pack_with(&encrypted(PackOptions::default()));
	fixture.write("extra\\added.txt", b"added");
	let before = fs::read(fixture.archive()).unwrap();

	let without = add(&fixture, &PackOptions::default());
	let with_another = add(
		&fixture,
		&PackOptions {
			password: Some(password("another")),
			..PackOptions::default()
		},
	);

	assert!(matches!(without, Err(Error::PasswordNeeded)));
	assert!(matches!(with_another, Err(Error::WrongPassword)));
	assert_eq!(fs::read(fixture.archive()).unwrap(), before);
}

#[test]
fn adding_with_a_password_to_an_archive_without_one_is_refused() {
	let fixture = Fixture::new();
	fixture.write("source\\file.txt", b"contents");
	fixture.pack();
	fixture.write("extra\\added.txt", b"added");
	let before = fs::read(fixture.archive()).unwrap();

	let result = add(&fixture, &encrypted(PackOptions::default()));

	assert!(matches!(
		result,
		Err(Error::Invalid(InvalidInput::NotEncrypted))
	));
	assert_eq!(fs::read(fixture.archive()).unwrap(), before);
}

//! Encrypting archives with a password.
//!
//! Everything is encrypted with AES-256 in the Galois/Counter Mode of Windows,
//! which also tells whether the data were changed since. An archive has a random
//! key of its own; its header keeps that key, encrypted with one made from the
//! password by Argon2id, which takes long enough to make guessing passwords
//! expensive.

use std::ffi::c_void;
use std::fmt;
use std::io::{self, ErrorKind};
use std::ptr;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use windows_sys::Win32::Foundation::{NTSTATUS, RtlNtStatusToDosError, STATUS_AUTH_TAG_MISMATCH};
use windows_sys::Win32::Security::Cryptography::{
	BCRYPT_AES_GCM_ALG_HANDLE, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO,
	BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION, BCRYPT_KEY_HANDLE,
	BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptDecrypt, BCryptDestroyKey, BCryptEncrypt,
	BCryptGenRandom, BCryptGenerateSymmetricKey,
};

use crate::error::{Error, IoAction};

const KEY_LEN: usize = 32;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
/// Length of an encoded [`Seal`].
pub(crate) const SEAL_LEN: usize = NONCE_LEN + TAG_LEN;
/// Length of an encoded [`LockedKey`].
pub(crate) const LOCKED_KEY_LEN: usize = SALT_LEN + SEAL_LEN + KEY_LEN;

// What one try of a password costs. Changing any of these changes the keys, so it
// takes a new version of the format.
const PASSWORD_MEMORY_KIB: u32 = 256 << 10;
const PASSWORD_PASSES: u32 = 3;
const PASSWORD_LANES: u32 = 1;

/// The password of an encrypted archive.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
	/// The password of the given text; `None` for an empty one, which protects
	/// nothing.
	pub fn new(text: String) -> Option<Self> {
		(!text.is_empty()).then_some(Password(text))
	}
}

/// Keeps the text out of messages and logs.
impl fmt::Debug for Password {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		formatter.write_str("Password(..)")
	}
}

/// What a piece of encrypted data is. It goes into the seal, so that one kind of
/// data cannot be passed off as another.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Purpose {
	Key = 1,
	Index = 2,
	Block = 3,
}

/// What decrypting a piece of data takes besides the key: the number used once
/// that it was encrypted with, and the tag that tells whether it was changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seal {
	nonce: [u8; NONCE_LEN],
	tag: [u8; TAG_LEN],
}

impl Seal {
	pub fn encode(self) -> [u8; SEAL_LEN] {
		let mut bytes = [0; SEAL_LEN];
		bytes[..NONCE_LEN].copy_from_slice(&self.nonce);
		bytes[NONCE_LEN..].copy_from_slice(&self.tag);
		bytes
	}

	pub fn decode(bytes: [u8; SEAL_LEN]) -> Self {
		let (nonce, tag) = bytes.split_at(NONCE_LEN);
		Seal {
			nonce: nonce.try_into().expect("a seal begins with the nonce"),
			tag: tag.try_into().expect("a seal ends with the tag"),
		}
	}
}

/// A key that encrypts and decrypts.
#[derive(Clone)]
pub(crate) struct Key([u8; KEY_LEN]);

impl Key {
	/// A new random key, for a new archive.
	pub fn random() -> Result<Self, Error> {
		random_bytes()
			.map(Key)
			.map_err(|error| Error::io(IoAction::Encrypt, error))
	}

	fn from_password(password: &Password, salt: &[u8; SALT_LEN]) -> io::Result<Self> {
		let params = Params::new(
			PASSWORD_MEMORY_KIB,
			PASSWORD_PASSES,
			PASSWORD_LANES,
			Some(KEY_LEN),
		)
		.map_err(io::Error::other)?;
		let mut memory = Vec::new();
		memory
			.try_reserve_exact(params.block_count())
			.map_err(|_| ErrorKind::OutOfMemory)?;
		memory.resize(params.block_count(), Block::new());
		let mut key = [0; KEY_LEN];
		Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
			.hash_password_into_with_memory(password.0.as_bytes(), salt, &mut key, memory)
			.map_err(io::Error::other)?;
		Ok(Key(key))
	}

	/// Encrypts `data` in place.
	pub fn encrypt(&self, purpose: Purpose, data: &mut [u8]) -> Result<Seal, Error> {
		let cannot_encrypt = |error| Error::io(IoAction::Encrypt, error);
		// Random numbers do not repeat within one key: it would take billions of
		// blocks for the odds to matter.
		let nonce = random_bytes().map_err(cannot_encrypt)?;
		let tag = self
			.encrypt_with(nonce, &[purpose as u8], data)
			.map_err(cannot_encrypt)?;
		Ok(Seal { nonce, tag })
	}

	/// Decrypts `data` in place; tells whether it is what was encrypted with this
	/// key for this purpose, and is of no use if not.
	pub fn decrypt(&self, purpose: Purpose, seal: Seal, data: &mut [u8]) -> Result<bool, Error> {
		self.decrypt_with(seal, &[purpose as u8], data)
			.map_err(|error| Error::io(IoAction::Decrypt, error))
	}

	fn encrypt_with(
		&self,
		mut nonce: [u8; NONCE_LEN],
		associated: &[u8],
		data: &mut [u8],
	) -> io::Result<[u8; TAG_LEN]> {
		let key = KeyHandle::new(self)?;
		let mut tag = [0; TAG_LEN];
		let mode = authenticated_mode(&mut nonce, associated, &mut tag);
		let len = system_len(data)?;
		let mut written = 0;
		// SAFETY: the key is live, `mode` points to live arrays of the lengths it
		// gives, and the data may be encrypted onto itself.
		check(unsafe {
			BCryptEncrypt(
				key.0,
				data.as_ptr(),
				len,
				(&raw const mode).cast::<c_void>(),
				ptr::null_mut(),
				0,
				data.as_mut_ptr(),
				len,
				&mut written,
				0,
			)
		})?;
		Ok(tag)
	}

	fn decrypt_with(&self, seal: Seal, associated: &[u8], data: &mut [u8]) -> io::Result<bool> {
		let key = KeyHandle::new(self)?;
		let Seal { mut nonce, mut tag } = seal;
		let mode = authenticated_mode(&mut nonce, associated, &mut tag);
		let len = system_len(data)?;
		let mut written = 0;
		// SAFETY: as in `encrypt_with`.
		let status = unsafe {
			BCryptDecrypt(
				key.0,
				data.as_ptr(),
				len,
				(&raw const mode).cast::<c_void>(),
				ptr::null_mut(),
				0,
				data.as_mut_ptr(),
				len,
				&mut written,
				0,
			)
		};
		match status {
			STATUS_AUTH_TAG_MISMATCH => Ok(false),
			status => check(status).map(|()| true),
		}
	}
}

/// The key of an archive as its header keeps it: encrypted with the password.
pub(crate) struct LockedKey {
	salt: [u8; SALT_LEN],
	seal: Seal,
	key: [u8; KEY_LEN],
}

impl LockedKey {
	/// The key locked with the password; takes long, as every try of a password does.
	pub fn lock(key: &Key, password: &Password) -> Result<Self, Error> {
		let cannot_encrypt = |error| Error::io(IoAction::Encrypt, error);
		let salt = random_bytes().map_err(cannot_encrypt)?;
		let locking = Key::from_password(password, &salt).map_err(cannot_encrypt)?;
		let mut locked = key.0;
		let seal = locking.encrypt(Purpose::Key, &mut locked)?;
		Ok(LockedKey {
			salt,
			seal,
			key: locked,
		})
	}

	/// The key, if the password is the one it was locked with.
	pub fn unlock(&self, password: &Password) -> Result<Key, Error> {
		let locking = Key::from_password(password, &self.salt)
			.map_err(|error| Error::io(IoAction::Decrypt, error))?;
		let mut key = self.key;
		match locking.decrypt(Purpose::Key, self.seal, &mut key)? {
			true => Ok(Key(key)),
			false => Err(Error::WrongPassword),
		}
	}

	pub fn encode(&self) -> [u8; LOCKED_KEY_LEN] {
		let mut bytes = [0; LOCKED_KEY_LEN];
		let (salt, rest) = bytes.split_at_mut(SALT_LEN);
		let (seal, key) = rest.split_at_mut(SEAL_LEN);
		salt.copy_from_slice(&self.salt);
		seal.copy_from_slice(&self.seal.encode());
		key.copy_from_slice(&self.key);
		bytes
	}

	pub fn decode(bytes: &[u8; LOCKED_KEY_LEN]) -> Self {
		let (salt, rest) = bytes.split_at(SALT_LEN);
		let (seal, key) = rest.split_at(SEAL_LEN);
		LockedKey {
			salt: salt.try_into().expect("a locked key begins with the salt"),
			seal: Seal::decode(seal.try_into().expect("the seal follows the salt")),
			key: key.try_into().expect("a locked key ends with the key"),
		}
	}
}

/// A key as the system holds it, until it is dropped.
struct KeyHandle(BCRYPT_KEY_HANDLE);

impl KeyHandle {
	fn new(key: &Key) -> io::Result<Self> {
		let mut handle = ptr::null_mut();
		// SAFETY: the system copies the key, a live array of the length given, and
		// allocates what it holds the key in by itself.
		check(unsafe {
			BCryptGenerateSymmetricKey(
				BCRYPT_AES_GCM_ALG_HANDLE,
				&mut handle,
				ptr::null_mut(),
				0,
				key.0.as_ptr(),
				KEY_LEN as u32,
				0,
			)
		})?;
		Ok(KeyHandle(handle))
	}
}

impl Drop for KeyHandle {
	fn drop(&mut self) {
		// SAFETY: the handle came from the system, and nothing uses it any more.
		let _destroyed = unsafe { BCryptDestroyKey(self.0) };
	}
}

/// Tells the system the parts of the encryption besides the key and the data; it
/// points to them, and only the tag is ever written.
fn authenticated_mode(
	nonce: &mut [u8; NONCE_LEN],
	associated: &[u8],
	tag: &mut [u8; TAG_LEN],
) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
	BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
		cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
		dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
		pbNonce: nonce.as_mut_ptr(),
		cbNonce: NONCE_LEN as u32,
		pbAuthData: associated.as_ptr().cast_mut(),
		cbAuthData: associated.len() as u32,
		pbTag: tag.as_mut_ptr(),
		cbTag: TAG_LEN as u32,
		..Default::default()
	}
}

fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
	let mut bytes = [0; N];
	// SAFETY: the array is live and of the length given; no algorithm is named, as
	// the flag asks for that of the system.
	check(unsafe {
		BCryptGenRandom(
			ptr::null_mut(),
			bytes.as_mut_ptr(),
			N as u32,
			BCRYPT_USE_SYSTEM_PREFERRED_RNG,
		)
	})?;
	Ok(bytes)
}

fn system_len(data: &[u8]) -> io::Result<u32> {
	u32::try_from(data.len()).map_err(io::Error::other)
}

/// The outcome of a system call that returns a negative status when it fails.
fn check(status: NTSTATUS) -> io::Result<()> {
	match status {
		0.. => Ok(()),
		// SAFETY: the function only translates the number.
		_ => Err(io::Error::from_raw_os_error(
			unsafe { RtlNtStatusToDosError(status) } as i32,
		)),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The bytes that hexadecimal digits stand for.
	fn hex<const N: usize>(digits: &str) -> [u8; N] {
		assert_eq!(digits.len(), 2 * N);
		std::array::from_fn(|at| u8::from_str_radix(&digits[2 * at..2 * at + 2], 16).unwrap())
	}

	fn password(text: &str) -> Password {
		Password::new(text.into()).unwrap()
	}

	#[test]
	fn the_cipher_gives_what_its_specification_gives() {
		// Test case 16 of "The Galois/Counter Mode of Operation" by McGrew and Viega.
		let key = Key(hex(
			"feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308",
		));
		let plain: [u8; 60] = hex(
			"d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
			1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
		);
		let associated: [u8; 20] = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
		let mut data = plain;

		let nonce = hex("cafebabefacedbaddecaf888");
		let tag = key.encrypt_with(nonce, &associated, &mut data).unwrap();

		assert_eq!(
			data,
			hex(
				"522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa\
				8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662"
			)
		);
		assert_eq!(tag, hex("76fc6ece0f4e1768cddf8853bb2d551b"));
	}

	#[test]
	fn a_password_gives_the_key_another_implementation_gives() {
		// From OpenSSL: kdf -keylen 32 -kdfopt "pass:correct horse"
		// -kdfopt hexsalt:000102030405060708090a0b0c0d0e0f -kdfopt iter:3
		// -kdfopt memcost:262144 -kdfopt lanes:1 ARGON2ID
		let salt = hex("000102030405060708090a0b0c0d0e0f");

		let key = Key::from_password(&password("correct horse"), &salt).unwrap();

		assert_eq!(
			key.0,
			hex("eebe26b451a68d4c43a23f45a8df1386550eeacb028ed6209232f2875f938676")
		);
	}

	#[test]
	fn decrypting_gives_back_what_was_encrypted() {
		let key = Key::random().unwrap();
		let mut data = *b"some data";

		let seal = key.encrypt(Purpose::Block, &mut data).unwrap();
		assert_ne!(&data, b"some data");

		assert!(key.decrypt(Purpose::Block, seal, &mut data).unwrap());
		assert_eq!(&data, b"some data");
	}

	#[test]
	fn changed_data_is_told_apart() {
		let key = Key::random().unwrap();
		let mut data = *b"some data";
		let seal = key.encrypt(Purpose::Block, &mut data).unwrap();
		data[3] ^= 1;

		assert!(!key.decrypt(Purpose::Block, seal, &mut data).unwrap());
	}

	#[test]
	fn data_of_one_purpose_does_not_pass_for_another() {
		let key = Key::random().unwrap();
		let mut data = *b"some data";
		let seal = key.encrypt(Purpose::Block, &mut data).unwrap();

		assert!(!key.decrypt(Purpose::Index, seal, &mut data).unwrap());
	}

	#[test]
	fn the_same_data_is_encrypted_differently_each_time() {
		let key = Key::random().unwrap();
		let [mut first, mut second] = [*b"some data"; 2];

		key.encrypt(Purpose::Block, &mut first).unwrap();
		key.encrypt(Purpose::Block, &mut second).unwrap();

		assert_ne!(first, second);
	}

	#[test]
	fn only_the_password_of_a_key_unlocks_it() {
		let key = Key::random().unwrap();
		let locked = LockedKey::lock(&key, &password("right")).unwrap();
		let read = LockedKey::decode(&locked.encode());

		assert_eq!(read.unlock(&password("right")).unwrap().0, key.0);
		assert!(matches!(
			read.unlock(&password("Right")),
			Err(Error::WrongPassword)
		));
	}

	#[test]
	fn a_password_does_not_show_in_messages() {
		assert!(!format!("{:?}", password("secret")).contains("secret"));
	}
}

// Copyright (c) 2026 Josh Lambert and the twinecut contributors
// Written for twinecut and not part of rar-reader. The key derivation of RAR 3 and 4 follows
// rarfile (Copyright (c) 2005-2026 Marko Kreen, ISC license, see NOTICE).

//! Passwords: how they become keys, and the ciphers of RAR 3 to 5.

use std::cell::{Cell, RefCell};

use aes::cipher::{Array, BlockModeDecrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub(crate) const BLOCK: usize = 16;
/// The salt of RAR 3 and 4.
pub(crate) const SALT_4: usize = 8;
const MOST_LETTERS: usize = 127;
/// `2^24` rounds, which RAR itself never exceeds, take seconds already.
const MOST_ROUNDS: u8 = 24;
/// How many rounds an archive may ask for altogether. Every file can have a salt of its own, and a
/// small archive could otherwise keep a computer busy for hours.
const ALL_ROUNDS: u64 = if cfg!(fuzzing) { 1 << 21 } else { 1 << 28 };
const ROUNDS_4: u64 = 1 << 18;
/// An archive can have another salt for every file, but keys are only worth keeping for a few.
const KEPT_KEYS: usize = 8;

/// The key and the first block for one stretch of encrypted bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cipher {
    Aes128([u8; 16], [u8; BLOCK]),
    Aes256([u8; 32], [u8; BLOCK]),
}

impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cipher")
    }
}

/// Decrypts whole blocks, one after the other.
pub(crate) enum Stream {
    Aes128(cbc::Decryptor<aes::Aes128>),
    Aes256(cbc::Decryptor<aes::Aes256>),
}

impl Cipher {
    pub(crate) fn stream(&self) -> Stream {
        match self {
            Self::Aes128(key, iv) => Stream::Aes128(KeyIvInit::new(key.into(), iv.into())),
            Self::Aes256(key, iv) => Stream::Aes256(KeyIvInit::new(key.into(), iv.into())),
        }
    }
}

impl Stream {
    /// Bytes behind the last whole block stay as they are.
    pub(crate) fn decrypt(&mut self, bytes: &mut [u8]) {
        let (blocks, _) = Array::slice_as_chunks_mut(bytes);
        match self {
            Self::Aes128(stream) => stream.decrypt_blocks(blocks),
            Self::Aes256(stream) => stream.decrypt_blocks(blocks),
        }
    }
}

/// What a password gives for one salt of RAR 5.
#[derive(Clone, Copy)]
pub(crate) struct Keys5 {
    pub(crate) key: [u8; 32],
    /// The key of the checksums that depend on the password.
    pub(crate) checksum: [u8; 32],
    check: [u8; 8],
}

/// The password of the user and the keys that were already made of it.
pub(crate) struct Secrets {
    password: Option<String>,
    keys_4: RefCell<Vec<([u8; SALT_4], Cipher)>>,
    keys_5: RefCell<Vec<(u8, [u8; 16], Keys5)>>,
    rounds: Cell<u64>,
}

impl Secrets {
    pub(crate) fn new(password: Option<String>) -> Self {
        Self {
            password,
            keys_4: RefCell::default(),
            keys_5: RefCell::default(),
            rounds: Cell::default(),
        }
    }

    pub(crate) fn has_password(&self) -> bool {
        self.password.is_some()
    }

    fn spend(&self, rounds: u64) -> Result<()> {
        self.rounds.set(self.rounds.get().saturating_add(rounds));
        if self.rounds.get() > ALL_ROUNDS {
            return Err(Error::Corrupt("its passwords would take too long to try"));
        }
        Ok(())
    }

    /// The cipher of RAR 3 and 4 for a salt.
    pub(crate) fn cipher_4(&self, salt: [u8; SALT_4]) -> Result<Cipher> {
        let password = self.password.as_deref().ok_or(Error::PasswordNeeded)?;
        let mut kept = self.keys_4.borrow_mut();
        if let Some((_, cipher)) = kept.iter().find(|(known, _)| *known == salt) {
            return Ok(*cipher);
        }
        self.spend(ROUNDS_4)?;
        let (key, iv) = derive_4(password, salt);
        let cipher = Cipher::Aes128(key, iv);
        if kept.len() == KEPT_KEYS {
            kept.remove(0);
        }
        kept.push((salt, cipher));
        Ok(cipher)
    }

    /// The keys of RAR 5. `check` tells whether the password is right, when the archive has it.
    pub(crate) fn keys_5(
        &self,
        rounds: u8,
        salt: [u8; 16],
        check: Option<[u8; 12]>,
    ) -> Result<Keys5> {
        if rounds > MOST_ROUNDS {
            return Err(Error::Corrupt("its password would take too long to try"));
        }
        let password = self.password.as_deref().ok_or(Error::PasswordNeeded)?;
        let mut kept = self.keys_5.borrow_mut();
        let known = kept
            .iter()
            .find(|(other, known, _)| *other == rounds && *known == salt);
        let keys = if let Some((_, _, keys)) = known {
            *keys
        } else {
            self.spend(1 << rounds)?;
            let keys = derive_5(password, rounds, salt);
            if kept.len() == KEPT_KEYS {
                kept.remove(0);
            }
            kept.push((rounds, salt, keys));
            keys
        };
        if let Some(check) = check {
            let (told, sum) = check.split_at(8);
            // The check has a checksum of its own. A damaged one says nothing about the password.
            if Sha256::digest(told)[..4] == *sum && told != keys.check {
                return Err(Error::PasswordWrong);
            }
        }
        Ok(keys)
    }
}

/// RAR 3 and 4: SHA-1 over the password, the salt and a counter, 262,144 times.
fn derive_4(password: &str, salt: [u8; SALT_4]) -> ([u8; 16], [u8; BLOCK]) {
    let mut seed: Vec<u8> = password
        .encode_utf16()
        .take(MOST_LETTERS)
        .flat_map(u16::to_le_bytes)
        .chain(salt)
        .collect();
    let length = seed.len();
    seed.extend([0; 3]);
    let mut hash = Sha1::new();
    let mut iv = [0; BLOCK];
    let mut hashed = 0_usize;
    let mut counter = 0_u32;
    for byte in &mut iv {
        for round in 0..0x4000 {
            seed[length..].copy_from_slice(&counter.to_le_bytes()[..3]);
            counter += 1;
            hash.update(&seed);
            // The SHA-1 of RAR works in the memory of its input, so that the whole blocks of a long
            // password are different the next time.
            let mut place = 64 - hashed % 64;
            hashed += seed.len();
            while length > 64 && place + 64 <= length {
                scramble(&mut seed[place..place + 64]);
                place += 64;
            }
            if round == 0 {
                *byte = hash.clone().finalize()[19];
            }
        }
    }
    let digest = hash.finalize();
    let mut key = [0; 16];
    for (word, from) in key.chunks_exact_mut(4).zip(digest.chunks_exact(4)) {
        word.copy_from_slice(from);
        word.reverse();
    }
    (key, iv)
}

/// Leaves a block as the message schedule of SHA-1 leaves it.
fn scramble(block: &mut [u8]) {
    let mut words = [0_u32; 16];
    for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
        *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
    for at in 16..80 {
        let mixed =
            words[(at - 3) & 15] ^ words[(at - 8) & 15] ^ words[(at - 14) & 15] ^ words[at & 15];
        words[at & 15] = mixed.rotate_left(1);
    }
    for (word, bytes) in words.iter().zip(block.chunks_exact_mut(4)) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
}

fn mac(key: &[u8]) -> Hmac<Sha256> {
    // Keys of every length are allowed.
    match Hmac::new_from_slice(key) {
        Ok(mac) => mac,
        Err(_) => Hmac::new(&Default::default()),
    }
}

/// RAR 5: PBKDF2 with SHA-256. The key of the checksums and the check of the password are what it
/// gives after 16 and after 32 more rounds.
fn derive_5(password: &str, rounds: u8, salt: [u8; 16]) -> Keys5 {
    let letters: Vec<u16> = password.encode_utf16().take(MOST_LETTERS).collect();
    let password = String::from_utf16_lossy(&letters);
    let keyed = mac(password.as_bytes());
    let mut first = keyed.clone();
    first.update(&salt);
    first.update(&1_u32.to_be_bytes());
    let mut last = first.finalize().into_bytes();
    let mut sum = last;
    let mut results = [[0; 32]; 3];
    let more = [(1_u32 << rounds) - 1, 16, 16];
    for (result, count) in results.iter_mut().zip(more) {
        for _ in 0..count {
            let mut next = keyed.clone();
            next.update(&last);
            last = next.finalize().into_bytes();
            for (sum, byte) in sum.iter_mut().zip(last) {
                *sum ^= byte;
            }
        }
        result.copy_from_slice(&sum);
    }
    let [key, checksum, long_check] = results;
    let mut check = [0; 8];
    for (at, byte) in long_check.iter().enumerate() {
        check[at % 8] ^= byte;
    }
    Keys5 {
        key,
        checksum,
        check,
    }
}

/// A CRC-32 as RAR 5 stores it with a password, so that it tells nothing about the content.
pub(crate) fn seal_crc(key: &[u8; 32], crc: u32) -> u32 {
    let mut mac = mac(key);
    mac.update(&crc.to_le_bytes());
    let digest = mac.finalize().into_bytes();
    digest.chunks_exact(4).fold(0, |sum, word| {
        sum ^ u32::from_le_bytes([word[0], word[1], word[2], word[3]])
    })
}

/// The same for a BLAKE2sp.
pub(crate) fn seal_hash(key: &[u8; 32], hash: &[u8; 32]) -> [u8; 32] {
    let mut mac = mac(key);
    mac.update(hash);
    mac.finalize().into_bytes().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any<const N: usize>(seed: u8) -> [u8; N] {
        std::array::from_fn(|_| seed)
    }

    #[test]
    fn an_archive_cannot_ask_for_keys_forever() {
        let secrets = Secrets::new(Some("x".into()));
        let wants = |salt| secrets.keys_5(16, any(salt), None).map(drop);
        assert!(wants(0).is_ok() && wants(0).is_ok());
        secrets.rounds.set(ALL_ROUNDS);
        assert!(wants(0).is_ok());
        assert!(matches!(wants(1), Err(Error::Corrupt(_))));
        assert!(secrets.cipher_4(any(1)).is_err());
        assert!(matches!(
            secrets.keys_5(25, any(0), None),
            Err(Error::Corrupt(_))
        ));
    }

    #[test]
    fn without_a_password_nothing_opens() {
        let secrets = Secrets::new(None);
        assert!(!secrets.has_password());
        assert!(matches!(
            secrets.cipher_4(any(0)),
            Err(Error::PasswordNeeded)
        ));
    }
}

//! The two ciphers of zip: the old one of 1989, and AES.

use std::io::{self, Read};

use aes::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut number = 0_u32;
    let mut at = 0;
    while at < 256 {
        let mut value = number;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                value >> 1 ^ 0xEDB8_8320
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[at] = value;
        number += 1;
        at += 1;
    }
    table
};

fn crc(old: u32, byte: u8) -> u32 {
    let [low, ..] = (old ^ u32::from(byte)).to_le_bytes();
    old >> 8 ^ CRC[usize::from(low)]
}

/// The old cipher. It is weak, but archives with it are everywhere.
pub(super) struct Old<R> {
    input: R,
    keys: [u32; 3],
}

const OLD_HEADER: usize = 12;

impl<R: Read> Old<R> {
    /// `None` when the password is certainly wrong. One wrong password in 256 gets past this.
    pub(super) fn new(mut input: R, password: &[u8], check: u8) -> io::Result<Option<Self>> {
        let mut header = [0; OLD_HEADER];
        input.read_exact(&mut header)?;
        let mut cipher = Self {
            input,
            keys: [0x1234_5678, 0x2345_6789, 0x3456_7890],
        };
        for byte in password {
            cipher.mix(*byte);
        }
        cipher.open(&mut header);
        Ok((header[OLD_HEADER - 1] == check).then_some(cipher))
    }
}

impl<R> Old<R> {
    fn mix(&mut self, plain: u8) {
        let [first, second, third] = &mut self.keys;
        *first = crc(*first, plain);
        *second = second
            .wrapping_add(*first & 0xff)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        let [.., high] = second.to_le_bytes();
        *third = crc(*third, high);
    }

    fn open(&mut self, bytes: &mut [u8]) {
        for byte in bytes {
            let key = self.keys[2] | 2;
            let [_, mask, ..] = key.wrapping_mul(key ^ 1).to_le_bytes();
            *byte ^= mask;
            self.mix(*byte);
        }
    }
}

impl<R: Read> Read for Old<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let read = self.input.read(out)?;
        self.open(&mut out[..read]);
        Ok(read)
    }
}

const ROUNDS: u32 = 1000;
const CHECK: usize = 2;
const SEAL: usize = 10;

enum Stream {
    Aes128(ctr::Ctr128LE<aes::Aes128>),
    Aes192(ctr::Ctr128LE<aes::Aes192>),
    Aes256(ctr::Ctr128LE<aes::Aes256>),
}

/// AES in counter mode, with a seal behind the content that shows whether it was changed.
pub(super) struct Aes<R> {
    input: R,
    left: u64,
    stream: Stream,
    seal: Option<Hmac<Sha1>>,
}

impl<R: Read> Aes<R> {
    /// `length` is that of all the stored bytes. `None` when the password is wrong.
    pub(super) fn new(
        mut input: R,
        length: u64,
        strength: u8,
        password: &[u8],
    ) -> io::Result<Option<Self>> {
        let key_length = match strength {
            1 => 16,
            2 => 24,
            _ => 32,
        };
        let mut salt = vec![0; key_length / 2];
        input.read_exact(&mut salt)?;
        let mut check = [0; CHECK];
        input.read_exact(&mut check)?;
        let mut keys = vec![0; key_length * 2 + CHECK];
        pbkdf2::pbkdf2_hmac::<Sha1>(password, &salt, ROUNDS, &mut keys);
        let (key, rest) = keys.split_at(key_length);
        let (seal_key, expected) = rest.split_at(key_length);
        if check != expected {
            return Ok(None);
        }
        let used = (salt.len() + CHECK + SEAL) as u64;
        let left = length
            .checked_sub(used)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let mut start = [0; 16];
        start[0] = 1;
        let bad = |_| io::Error::from(io::ErrorKind::InvalidData);
        let stream = match strength {
            1 => Stream::Aes128(KeyIvInit::new_from_slices(key, &start).map_err(bad)?),
            2 => Stream::Aes192(KeyIvInit::new_from_slices(key, &start).map_err(bad)?),
            _ => Stream::Aes256(KeyIvInit::new_from_slices(key, &start).map_err(bad)?),
        };
        let seal = Hmac::new_from_slice(seal_key)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        Ok(Some(Self {
            input,
            left,
            stream,
            seal: Some(seal),
        }))
    }

    fn check_seal(&mut self) -> io::Result<()> {
        let Some(seal) = self.seal.take() else {
            return Ok(());
        };
        let mut told = [0; SEAL];
        self.input.read_exact(&mut told)?;
        seal.verify_truncated_left(&told)
            .map_err(|_| io::Error::other("its seal does not match"))
    }
}

impl<R: Read> Read for Aes<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            self.check_seal()?;
            return Ok(0);
        }
        let most = usize::try_from(self.left)
            .unwrap_or(usize::MAX)
            .min(out.len());
        let read = self.input.read(&mut out[..most])?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= read as u64;
        let bytes = &mut out[..read];
        if let Some(seal) = &mut self.seal {
            seal.update(bytes);
        }
        match &mut self.stream {
            Stream::Aes128(stream) => stream.apply_keystream(bytes),
            Stream::Aes192(stream) => stream.apply_keystream(bytes),
            Stream::Aes256(stream) => stream.apply_keystream(bytes),
        }
        Ok(read)
    }
}

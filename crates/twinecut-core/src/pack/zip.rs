//! Writes a zip: deflate, UTF-8 names, and AES when there is a password.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};

use aes::cipher::{KeyIvInit, StreamCipher};
use flate2::Compression;
use flate2::write::DeflateEncoder;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

use super::{Content, Entry, Kind, Meter};

const DEFLATE: u16 = 8;
const AES: u16 = 99;
const UNICODE: u16 = 1 << 11;
const ENCRYPTED: u16 = 1;
/// The version of the format that is needed: with 64 bits, and with AES.
const WITH_64: u16 = 45;
const WITH_AES: u16 = 51;
const ON_UNIX: u16 = 3 << 8;
/// From here on a file gets room for wider numbers, also when it grows a little.
const LARGE: u64 = 0xF000_0000;
const NARROW: u64 = 0xFFFF_FFFF;
const LOCAL_LENGTH: u64 = 30;
/// So much is tried before it is decided whether compressing helps.
const SAMPLE: usize = 64 << 10;

const SALT: usize = 16;
const KEY: usize = 32;
const CHECK: usize = 2;
const SEAL: usize = 10;
const ROUNDS: u32 = 1000;

/// A file as the list at the end tells it.
struct Written<'a> {
    entry: &'a Entry,
    method: u16,
    crc: u32,
    stored: u64,
    size: u64,
    start: u64,
}

pub(super) fn write<'a>(
    mut out: BufWriter<File>,
    entries: &'a [Entry],
    password: Option<&str>,
    meter: &Meter<'a>,
) -> io::Result<File> {
    let mut list = Vec::with_capacity(entries.len());
    let mut start = 0;
    for entry in entries {
        let written = one(&mut out, entry, start, password, meter)?;
        start = out.stream_position()?;
        list.push(written);
    }
    finish(&mut out, &list, start, password.is_some())?;
    out.flush()?;
    out.into_inner().map_err(io::IntoInnerError::into_error)
}

fn one<'a>(
    out: &mut BufWriter<File>,
    entry: &'a Entry,
    start: u64,
    password: Option<&str>,
    meter: &Meter<'a>,
) -> io::Result<Written<'a>> {
    let mut written = Written {
        entry,
        method: 0,
        crc: 0,
        stored: 0,
        size: 0,
        start,
    };
    if entry.kind == Kind::Folder {
        out.write_all(&local(&written, false))?;
        return Ok(written);
    }
    let password = password.filter(|_| is_locked(entry));
    let mut content = Content::new(entry, meter);
    let mut head = vec![0; SAMPLE];
    let length = crate::read::fill(&mut content, &mut head)?;
    head.truncate(length);
    if entry.kind == Kind::File && shrinks(&head)? {
        written.method = DEFLATE;
    }
    // The sizes and the checksum are known at the end, and are filled in then.
    let header = local(&written, password.is_some());
    out.write_all(&header)?;
    let content = io::Cursor::new(head).chain(content);
    let mut content = Checked {
        content,
        crc: crc32fast::Hasher::new(),
        size: 0,
    };
    let mut body = Body {
        out: &mut *out,
        stored: 0,
        lock: password.map(Lock::new).transpose()?,
    };
    body.begin()?;
    if written.method == DEFLATE {
        let mut encoder = DeflateEncoder::new(&mut body, Compression::default());
        io::copy(&mut content, &mut encoder)?;
        encoder.finish()?;
    } else {
        io::copy(&mut content, &mut body)?;
    }
    written.stored = body.end()?;
    written.size = content.size;
    // With AES the seal does the work of the checksum, which would tell something about the content.
    if password.is_none() {
        written.crc = content.crc.finalize();
    }
    if !is_large(entry) && (written.size > NARROW || written.stored > NARROW) {
        return Err(io::Error::other("a file grew while it was packed"));
    }
    let end = out.stream_position()?;
    out.seek(SeekFrom::Start(start))?;
    let header = local(&written, password.is_some());
    out.write_all(&header)?;
    out.seek(SeekFrom::Start(end))?;
    Ok(written)
}

fn is_large(entry: &Entry) -> bool {
    entry.size >= LARGE
}

/// Nothing is not worth a password, and some programs trip over it.
fn is_locked(entry: &Entry) -> bool {
    entry.kind == Kind::Link || entry.kind == Kind::File && entry.size > 0
}

/// Whether the start of a file becomes smaller. A film or a photograph does not.
fn shrinks(head: &[u8]) -> io::Result<bool> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(head)?;
    let packed = encoder.finish()?.len();
    Ok(packed < head.len() - head.len() / 32)
}

struct Checked<R> {
    content: R,
    crc: crc32fast::Hasher,
    size: u64,
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let read = self.content.read(out)?;
        self.crc.update(&out[..read]);
        self.size += read as u64;
        Ok(read)
    }
}

/// AES in counter mode, with a seal over the result.
struct Lock {
    salt: [u8; SALT],
    check: [u8; CHECK],
    stream: ctr::Ctr128LE<aes::Aes256>,
    seal: Hmac<Sha1>,
}

impl Lock {
    fn new(password: &str) -> io::Result<Self> {
        let mut salt = [0; SALT];
        getrandom::fill(&mut salt).map_err(|error| io::Error::other(error.to_string()))?;
        let mut keys = [0; KEY * 2 + CHECK];
        pbkdf2::pbkdf2_hmac::<Sha1>(password.as_bytes(), &salt, ROUNDS, &mut keys);
        let (key, rest) = keys.split_at(KEY);
        let (seal, check) = rest.split_at(KEY);
        let mut start = [0; 16];
        start[0] = 1;
        let bad = |_| io::Error::from(io::ErrorKind::InvalidInput);
        Ok(Self {
            salt,
            check: [check[0], check[1]],
            stream: KeyIvInit::new_from_slices(key, &start).map_err(bad)?,
            seal: Hmac::new_from_slice(seal).map_err(bad)?,
        })
    }
}

/// What is stored of a file.
struct Body<'a> {
    out: &'a mut BufWriter<File>,
    stored: u64,
    lock: Option<Lock>,
}

impl Body<'_> {
    fn raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stored += bytes.len() as u64;
        self.out.write_all(bytes)
    }

    fn begin(&mut self) -> io::Result<()> {
        if let Some(lock) = &self.lock {
            let head = [lock.salt.as_slice(), &lock.check].concat();
            self.raw(&head)?;
        }
        Ok(())
    }

    fn end(mut self) -> io::Result<u64> {
        if let Some(lock) = self.lock.take() {
            let seal = lock.seal.finalize().into_bytes();
            self.raw(&seal[..SEAL])?;
        }
        Ok(self.stored)
    }
}

impl Write for Body<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(lock) = &mut self.lock {
            let mut hidden = bytes.to_vec();
            lock.stream.apply_keystream(&mut hidden);
            lock.seal.update(&hidden);
            self.raw(&hidden)?;
        } else {
            self.raw(bytes)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn extra(kind: u16, content: &[u8]) -> Vec<u8> {
    let length = u16::try_from(content.len()).unwrap_or(0);
    [&kind.to_le_bytes(), &length.to_le_bytes(), content].concat()
}

/// The moment of a change, and how it is encrypted.
fn extras(written: &Written<'_>, locked: bool) -> Vec<u8> {
    let mut extras = Vec::new();
    if let Ok(seconds) = i32::try_from(written.entry.modified.0) {
        extras = extra(0x5455, &[&[1_u8][..], &seconds.to_le_bytes()].concat());
    }
    if locked {
        // The second version of the format, without a checksum, and the longest key.
        let [low, high] = written.method.to_le_bytes();
        extras.extend(extra(0x9901, &[2, 0, b'A', b'E', 3, low, high]));
    }
    extras
}

fn name_of(entry: &Entry) -> Vec<u8> {
    let end: &[u8] = if entry.kind == Kind::Folder {
        b"/"
    } else {
        b""
    };
    [entry.name.as_slice(), end].concat()
}

fn narrow(number: u64) -> [u8; 4] {
    u32::try_from(number).unwrap_or(u32::MAX).to_le_bytes()
}

/// What the header of a file and its line in the list share, up to the lengths.
fn common(written: &Written<'_>, locked: bool, sizes: [u64; 2]) -> Vec<u8> {
    let entry = written.entry;
    let version = if locked { WITH_AES } else { WITH_64 };
    let mut flags = if str::from_utf8(&entry.name).is_ok() {
        UNICODE
    } else {
        0
    };
    let method = if locked { AES } else { written.method };
    if locked {
        flags |= ENCRYPTED;
    }
    let (date, time) = dos_moment(entry.modified.0);
    let mut bytes = Vec::with_capacity(22);
    for number in [version, flags, method, time, date] {
        bytes.extend_from_slice(&number.to_le_bytes());
    }
    bytes.extend_from_slice(&written.crc.to_le_bytes());
    for size in sizes {
        bytes.extend_from_slice(&narrow(size));
    }
    bytes
}

/// The date and the time as DOS wrote them, by the clock on the wall.
fn dos_moment(seconds: i64) -> (u16, u16) {
    let first = (0x21, 0);
    let Ok(moment) = jiff::Timestamp::from_second(seconds) else {
        return first;
    };
    let moment = moment.to_zoned_datetime(jiff::tz::TimeZone::system());
    let [year, month, day, hour, minute, second] = [
        i32::from(moment.year()) - 1980,
        moment.month().into(),
        moment.day().into(),
        moment.hour().into(),
        moment.minute().into(),
        moment.second().into(),
    ];
    if !(0..128).contains(&year) {
        return first;
    }
    let pack = |high: i32, middle: i32, low: i32, shift: u32| {
        u16::try_from(high << shift | middle << 5 | low).unwrap_or(0)
    };
    (
        pack(year, month, day, 9),
        pack(hour, minute, second / 2, 11),
    )
}

fn length(bytes: &[u8]) -> [u8; 2] {
    u16::try_from(bytes.len()).unwrap_or(u16::MAX).to_le_bytes()
}

fn local(written: &Written<'_>, locked: bool) -> Vec<u8> {
    let name = name_of(written.entry);
    let mut extras = extras(written, locked);
    let mut sizes = [written.stored, written.size];
    if is_large(written.entry) {
        let wide = [written.size.to_le_bytes(), written.stored.to_le_bytes()].concat();
        extras.extend(extra(1, &wide));
        sizes = [u64::MAX; 2];
    }
    let mut bytes = b"PK\x03\x04".to_vec();
    bytes.extend(common(written, locked, sizes));
    bytes.extend_from_slice(&length(&name));
    bytes.extend_from_slice(&length(&extras));
    debug_assert_eq!(bytes.len() as u64, LOCAL_LENGTH);
    bytes.extend(name);
    bytes.extend(extras);
    bytes
}

fn line(written: &Written<'_>, locked: bool) -> Vec<u8> {
    let entry = written.entry;
    let name = name_of(entry);
    let mut extras = extras(written, locked);
    let mut wide = Vec::new();
    for number in [written.size, written.stored, written.start] {
        if number >= NARROW {
            wide.extend_from_slice(&number.to_le_bytes());
        }
    }
    if !wide.is_empty() {
        extras.extend(extra(1, &wide));
    }
    let kind: u32 = match entry.kind {
        Kind::File => 0o100_000,
        Kind::Folder => 0o040_000,
        Kind::Link => 0o120_000,
    };
    let is_folder = u32::from(entry.kind == Kind::Folder) << 4;
    let attributes = (kind | u32::from(entry.mode)) << 16 | is_folder;
    let mut bytes = b"PK\x01\x02".to_vec();
    bytes.extend_from_slice(&(ON_UNIX | WITH_AES).to_le_bytes());
    bytes.extend(common(written, locked, [written.stored, written.size]));
    bytes.extend_from_slice(&length(&name));
    bytes.extend_from_slice(&length(&extras));
    // No comment, the first part, and nothing about the content.
    bytes.extend_from_slice(&[0; 6]);
    bytes.extend_from_slice(&attributes.to_le_bytes());
    bytes.extend_from_slice(&narrow(written.start));
    bytes.extend(name);
    bytes.extend(extras);
    bytes
}

fn finish(
    out: &mut BufWriter<File>,
    list: &[Written<'_>],
    start: u64,
    has_password: bool,
) -> io::Result<()> {
    let mut size = 0;
    for written in list {
        let line = line(written, has_password && is_locked(written.entry));
        size += line.len() as u64;
        out.write_all(&line)?;
    }
    let count = list.len() as u64;
    if count >= 0xFFFF || start >= NARROW || size >= NARROW {
        let end = start + size;
        out.write_all(b"PK\x06\x06")?;
        out.write_all(&44_u64.to_le_bytes())?;
        out.write_all(&(ON_UNIX | WITH_64).to_le_bytes())?;
        out.write_all(&WITH_64.to_le_bytes())?;
        out.write_all(&[0; 8])?;
        for number in [count, count, size, start] {
            out.write_all(&number.to_le_bytes())?;
        }
        out.write_all(b"PK\x06\x07\0\0\0\0")?;
        out.write_all(&end.to_le_bytes())?;
        out.write_all(&1_u32.to_le_bytes())?;
    }
    let short = u16::try_from(count).unwrap_or(u16::MAX).to_le_bytes();
    out.write_all(b"PK\x05\x06\0\0\0\0")?;
    out.write_all(&short)?;
    out.write_all(&short)?;
    out.write_all(&narrow(size))?;
    out.write_all(&narrow(start))?;
    out.write_all(&[0; 2])
}

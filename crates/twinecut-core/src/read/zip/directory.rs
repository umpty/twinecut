//! The list of files at the end of a zip.

use std::io::{self, Read, Seek, SeekFrom};

use crate::model::{Fault, Kind, Moment, RawName};
use crate::read::bytes::Fields;
use crate::read::{Input, Result, time};
use crate::wire::special;

const END: &[u8] = b"PK\x05\x06";
const END_LENGTH: usize = 22;
const END_64: &[u8] = b"PK\x06\x06";
const LOCATOR_64: &[u8] = b"PK\x06\x07";
const LOCATOR_LENGTH: usize = 20;
const FILE: &[u8] = b"PK\x01\x02";
const FILE_LENGTH: usize = 46;
const LOCAL: &[u8] = b"PK\x03\x04";
pub(super) const LOCAL_LENGTH: usize = 30;
const MAX_COMMENT: usize = 0xffff;
const MAX_FILES: u64 = 5_000_000;

const ENCRYPTED: u16 = 1;
const STRONG: u16 = 1 << 6;
const UNICODE: u16 = 1 << 11;
const LATE_CHECK: u16 = 1 << 3;

/// How a file is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cipher {
    None,
    /// The byte that a right password gives.
    Old(u8),
    /// The strength from 1 to 3.
    Aes(u8),
    Unknown,
}

#[derive(Debug, Clone)]
pub(super) struct File {
    pub(super) index: u64,
    pub(super) name: RawName,
    pub(super) kind: Kind,
    pub(super) mode: Option<u16>,
    pub(super) windows: u8,
    pub(super) modified: Option<Moment>,
    pub(super) method: u16,
    pub(super) cipher: Cipher,
    /// `None` when the seal of AES takes its place.
    pub(super) crc: Option<u32>,
    pub(super) stored: u64,
    pub(super) size: u64,
    /// Where its local header is.
    pub(super) start: u64,
}

pub(super) struct Directory {
    pub(super) files: Vec<File>,
    /// Bytes behind the archive that do not belong to it.
    pub(super) surplus: u64,
}

struct End {
    at: u64,
    surplus: u64,
    disk: u32,
    start_disk: u32,
    count: u64,
    size: u64,
    start: u64,
}

/// Whether there is a list of files at the end.
pub(super) fn has_end(input: &mut Input) -> io::Result<bool> {
    Ok(find_end(input)?.is_some())
}

/// Finds the end record. It is the last thing in the file, except for a comment of known length.
fn find_end(input: &mut Input) -> io::Result<Option<End>> {
    let size = input.size();
    let tail = (END_LENGTH + MAX_COMMENT) as u64;
    let start = size.saturating_sub(tail);
    let bytes = input.at(start, END_LENGTH + MAX_COMMENT)?;
    let mut fallback = None;
    for at in (0..bytes.len().saturating_sub(END_LENGTH - 1)).rev() {
        if !bytes[at..].starts_with(END) {
            continue;
        }
        let mut fields = Fields::new(&bytes[at + 4..]);
        let end = End {
            at: start + at as u64,
            disk: fields.u16().into(),
            start_disk: fields.u16().into(),
            count: {
                fields.u16();
                fields.u16().into()
            },
            size: fields.u32().into(),
            start: fields.u32().into(),
            surplus: 0,
        };
        let comment = usize::from(fields.u16());
        let after = bytes.len() - (at + END_LENGTH);
        if comment == after {
            return Ok(Some(end));
        }
        if comment < after && fallback.is_none() {
            fallback = Some(End {
                surplus: (after - comment) as u64,
                ..end
            });
        }
    }
    Ok(fallback)
}

/// Large archives have a second, wider end record in front of the first.
fn widen(input: &mut Input, end: &mut End) -> Result<()> {
    let Some(at) = end.at.checked_sub(LOCATOR_LENGTH as u64) else {
        return Ok(());
    };
    let locator = input.at(at, LOCATOR_LENGTH)?;
    if !locator.starts_with(LOCATOR_64) {
        return Ok(());
    }
    let mut fields = Fields::new(&locator[4..]);
    let (disk, offset) = (fields.u32(), fields.u64());
    let told = place(input, disk, offset)?;
    // With a program in front of the archive the record is further back than it says.
    let record = [told, at.saturating_sub(56)]
        .into_iter()
        .map(|at| Ok((at, input.at(at, 56)?)))
        .find(|record| {
            record.as_ref().map_or(true, |(_, bytes): &(u64, Vec<u8>)| {
                bytes.starts_with(END_64)
            })
        });
    let (at, record) = record
        .transpose()
        .map_err(|error: io::Error| error)?
        .ok_or_else(|| Fault::damaged("the end of its list of files is missing"))?;
    let mut fields = Fields::new(&record[4..]);
    fields.take(12);
    end.disk = fields.u32();
    end.start_disk = fields.u32();
    fields.take(8);
    end.count = fields.u64();
    end.size = fields.u64();
    end.start = fields.u64();
    end.at = at;
    if fields.short {
        return Err(Fault::damaged("the end of its list of files is cut off").into());
    }
    Ok(())
}

/// The place in the whole archive of a place in one of its parts.
fn place(input: &Input, disk: u32, offset: u64) -> Result<u64> {
    let disk = if input.part_count() == 1 { 0 } else { disk };
    let start = input
        .start_of_part(disk)
        .ok_or(Fault::PartMissing(disk + 1))?;
    start
        .checked_add(offset)
        .ok_or_else(|| Fault::damaged("a place in it is outside of it").into())
}

pub(super) fn read(input: &mut Input) -> Result<Directory> {
    let mut end = find_end(input)?.ok_or_else(|| {
        Fault::damaged("its list of files is missing, so the end of the archive is not there")
    })?;
    widen(input, &mut end)?;
    if end.disk > 0 && input.part_count() == 1 {
        // The last part alone says how many there are.
        return Err(Fault::PartMissing(1).into());
    }
    if end.count > MAX_FILES {
        return Err(Fault::unsupported("it holds more than 5 million files").into());
    }
    if end.count == 0 && end.at > 0 && input.at(0, 4)? == LOCAL {
        return Err(
            Fault::damaged("its list of files is empty, but there is more in front of it").into(),
        );
    }
    let told = place(input, end.start_disk, end.start)?;
    // The list ends where the end record starts. What is in front of the archive shifts everything.
    let real = end
        .at
        .checked_sub(end.size)
        .ok_or_else(|| Fault::damaged("its list of files is larger than the archive"))?;
    let (start, shift) = if end.size == 0 || input.at(told, 4)? == FILE {
        (told, 0)
    } else if input.part_count() == 1 && input.at(real, 4)? == FILE {
        (real, real.wrapping_sub(told))
    } else {
        return Err(Fault::damaged("its list of files is not where it should be").into());
    };
    input.seek(SeekFrom::Start(start))?;
    let mut list = io::BufReader::new(input.by_ref().take(end.size));
    let mut files = Vec::new();
    for index in 0..end.count {
        files.push(file(&mut list, index)?);
    }
    let left = io::copy(&mut list, &mut io::sink())?;
    if left > 0 {
        return Err(Fault::damaged("its list holds more files than it says").into());
    }
    let files = files
        .into_iter()
        .map(|(disk, mut file)| {
            file.start = place(input, disk, file.start)?.wrapping_add(shift);
            Ok(file)
        })
        .collect::<Result<_>>()?;
    Ok(Directory {
        files,
        surplus: end.surplus,
    })
}

fn file(list: &mut impl Read, index: u64) -> Result<(u32, File)> {
    let mut record = [0; FILE_LENGTH];
    list.read_exact(&mut record)?;
    if !record.starts_with(FILE) {
        return Err(Fault::damaged("its list of files is wrong").into());
    }
    let mut fields = Fields::new(&record[4..]);
    let made_by = fields.u16();
    fields.u16();
    let flags = fields.u16();
    let method = fields.u16();
    let (clock, date) = (fields.u16(), fields.u16());
    let crc = fields.u32();
    let (stored, size) = (fields.u32(), fields.u32());
    let [name, extra, comment] = [fields.u16(), fields.u16(), fields.u16()].map(usize::from);
    let disk = fields.u16();
    fields.u16();
    let attributes = fields.u32();
    let start = fields.u32();
    let mut read = |length| -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];
        list.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read(name)?;
    let extra = Extra::of(&read(extra)?, &bytes, [size, stored, start], disk);
    read(comment)?;

    let system = made_by >> 8;
    let from_windows = matches!(system, 0 | 6 | 10 | 11 | 14);
    let mut name = match extra.name {
        Some(name) => RawName::meant_as_unicode(name),
        None if flags & UNICODE != 0 => RawName::meant_as_unicode(bytes),
        None => RawName::unknown(bytes),
    };
    name.backslash = from_windows && !name.bytes.contains(&b'/');
    let unix = matches!(system, 3 | 19)
        .then(|| attributes >> 16)
        .filter(|mode| *mode != 0);
    let folder = name.bytes.ends_with(b"/")
        || name.backslash && name.bytes.ends_with(b"\\")
        || from_windows && attributes & 0x10 != 0 && size == 0;
    let kind = match unix.map_or(0, |mode| mode >> 12) {
        0o12 => Kind::Link(RawName::default()),
        0o4 => Kind::Folder,
        // What came out of a pipe when it was packed is a file with content now.
        0o1 if size == 0 => Kind::Special(special::PIPE),
        0o2 | 0o6 => Kind::Special(special::DEVICE),
        0o14 => Kind::Special(special::SOCKET),
        _ if folder => Kind::Folder,
        _ => Kind::File,
    };
    let (cipher, method, checked) = if flags & ENCRYPTED == 0 {
        (Cipher::None, method, true)
    } else if flags & STRONG != 0 {
        (Cipher::Unknown, method, true)
    } else if method == 99 {
        match extra.aes {
            Some((version, strength @ 1..=3, method)) => {
                (Cipher::Aes(strength), method, version == 1)
            }
            _ => (Cipher::Unknown, method, true),
        }
    } else {
        let [.., high] = crc.to_le_bytes();
        let [_, of_clock] = clock.to_le_bytes();
        let check = if flags & LATE_CHECK != 0 {
            of_clock
        } else {
            high
        };
        (Cipher::Old(check), method, true)
    };
    let file = File {
        index,
        name,
        kind,
        mode: unix.and_then(|mode| u16::try_from(mode & 0o777).ok()),
        windows: if from_windows {
            attributes.to_le_bytes()[0] & 3
        } else {
            0
        },
        modified: extra.modified.or_else(|| time::dos(date, clock)),
        method,
        cipher,
        crc: checked.then_some(crc),
        stored: extra.stored,
        size: extra.size,
        start: extra.start,
    };
    Ok((extra.disk, file))
}

struct Extra {
    size: u64,
    stored: u64,
    start: u64,
    disk: u32,
    name: Option<Vec<u8>>,
    modified: Option<Moment>,
    aes: Option<(u16, u8, u16)>,
}

impl Extra {
    fn of(bytes: &[u8], name: &[u8], [size, stored, start]: [u32; 3], disk: u16) -> Self {
        let mut extra = Self {
            size: size.into(),
            stored: stored.into(),
            start: start.into(),
            disk: disk.into(),
            name: None,
            modified: None,
            aes: None,
        };
        let mut windows = None;
        let mut records = Fields::new(bytes);
        while records.rest().len() >= 4 {
            let (kind, length) = (records.u16(), records.u16());
            let mut fields = Fields::new(records.take(length.into()));
            match kind {
                0x0001 => {
                    for (narrow, wide) in [
                        (size, &mut extra.size),
                        (stored, &mut extra.stored),
                        (start, &mut extra.start),
                    ] {
                        if narrow == u32::MAX {
                            *wide = fields.u64();
                        }
                    }
                    if disk == u16::MAX {
                        extra.disk = fields.u32();
                    }
                }
                0x000a => {
                    fields.u32();
                    if (fields.u16(), fields.u16()) == (1, 24) {
                        windows = time::windows(fields.u64());
                    }
                }
                0x5455 if fields.u8() & 1 != 0 && fields.rest().len() >= 4 => {
                    extra.modified = Some(time::unix(fields.u32().cast_signed().into()));
                }
                0x7075 if fields.u8() == 1 && fields.u32() == crc32fast::hash(name) => {
                    extra.name = Some(fields.rest().to_vec());
                }
                0x9901 => {
                    let version = fields.u16();
                    fields.u16();
                    extra.aes = Some((version, fields.u8(), fields.u16()));
                }
                _ => {}
            }
        }
        // The time of Windows is the more precise one.
        extra.modified = windows.or(extra.modified);
        extra
    }
}

/// Where the content of a file starts, which only its local header tells.
pub(super) fn content(input: &mut Input, file: &File) -> io::Result<u64> {
    let header = input.at(file.start, LOCAL_LENGTH)?;
    if header.len() < LOCAL_LENGTH {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if !header.starts_with(LOCAL) {
        return Err(io::Error::other("it is not where the list says"));
    }
    let mut fields = Fields::new(&header[26..]);
    let (name, extra) = (fields.u16(), fields.u16());
    Ok(file.start + (LOCAL_LENGTH as u64) + u64::from(name) + u64::from(extra))
}

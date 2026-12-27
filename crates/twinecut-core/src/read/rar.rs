//! RAR archives, of one volume or many.

use std::io::{self, Seek, Write};

use rar_reader::{Archive, Entry, EntryKind, Error, HostOs, Limits, NameEncoding};

use super::bytes::Fields;
use super::{Input, Result, Session, fault_of, time};
use crate::model::{Fault, Item, Kind, Moment, RawName};
use crate::wire::special;

const MAX_ENTRIES: u32 = 5_000_000;
/// Enough of a header to know how long the block is.
const HEADER: usize = 64;
const MAX_VOLUMES: u32 = 100_000;

fn fault(error: Error) -> Fault {
    use rar_reader::Unsupported as Not;
    match error {
        Error::Io(error) => fault_of(error),
        Error::NotRar | Error::NoSuchEntry(_) | Error::NotAFile => {
            Fault::damaged("its headers are wrong")
        }
        Error::Corrupt(what) => Fault::damaged(what),
        Error::Truncated => Fault::damaged("it ends early"),
        Error::ChecksumMismatch => Fault::damaged("its checksum does not match"),
        Error::Unsupported(Not::EncryptedData | Not::EncryptedHeaders) => {
            Fault::unsupported("it is a RAR with a password, which twinecut does not read")
        }
        Error::Unsupported(Not::Rar4Solid) => Fault::unsupported(
            "it continues the compression of the file before it, which twinecut does not read in \
             archives of RAR 4",
        ),
        Error::Unsupported(Not::OldCompression(_)) => {
            Fault::unsupported("it is compressed by RAR 2 or older, which twinecut does not read")
        }
        Error::Unsupported(Not::Rar5Version(_)) => Fault::unsupported(
            "it is compressed with the method of RAR 7, which twinecut does not read",
        ),
        Error::Unsupported(what) => Fault::unsupported(format!(
            "it uses something that twinecut does not read: {what}"
        )),
        Error::Limit(rar_reader::LimitKind::Memory) => Fault::Memory,
        Error::MissingVolume(index) => Fault::PartMissing(index + 1),
        Error::NotFirstVolume => Fault::PartMissing(1),
        Error::WrongVolume { expected, .. } => Fault::PartMissing(expected + 1),
        other => Fault::damaged(other.to_string()),
    }
}

/// Walks over the blocks to the one that marks the end. The library does not miss it, so that an
/// archive that was cut between two files would look whole.
fn has_end(input: &mut Input) -> io::Result<bool> {
    let is_5 = input.at(0, 8)? == b"Rar!\x1a\x07\x01\x00";
    let mut at = if is_5 { 8 } else { 7 };
    while at < input.size() {
        let next = if is_5 {
            block_5(&input.at(at, HEADER)?)
        } else {
            block_4(&input.at(at, HEADER)?)
        };
        match next {
            None => return Ok(false),
            Some(Block::End(length)) => return Ok(at.saturating_add(length) <= input.size()),
            // What follows is encrypted, and the library refuses it with a better reason.
            Some(Block::Locked) => return Ok(true),
            Some(Block::Other(length)) => at = at.saturating_add(length),
        }
    }
    Ok(false)
}

enum Block {
    Other(u64),
    End(u64),
    Locked,
}

/// A block of RAR 5: a checksum, the length of the header, its kind and flags, and the length of what
/// follows the header.
fn block_5(bytes: &[u8]) -> Option<Block> {
    let mut place = 4;
    let mut number = || {
        let mut value = 0_u64;
        for shift in (0..63).step_by(7) {
            let byte = *bytes.get(place)?;
            place += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some((value, place as u64));
            }
        }
        None
    };
    let (header, start) = number()?;
    let (kind, _) = number()?;
    let (flags, _) = number()?;
    if flags & 1 != 0 {
        number()?;
    }
    let content = if flags & 2 == 0 { 0 } else { number()?.0 };
    let length = start.checked_add(header)?.checked_add(content)?;
    Some(match kind {
        4 => Block::Locked,
        5 => Block::End(length),
        _ => Block::Other(length),
    })
}

/// A block of RAR 3 and 4: a checksum, the kind, flags, the length of the header, and the length of
/// what follows it when the flags say so.
fn block_4(bytes: &[u8]) -> Option<Block> {
    let mut fields = Fields::new(bytes.get(2..)?);
    let kind = fields.u8();
    let flags = fields.u16();
    let header = u64::from(fields.u16());
    let mut content = 0;
    if fields.short || header < 7 {
        return None;
    }
    if kind == 0x7b {
        return Some(Block::End(header));
    }
    if kind == 0x73 && flags & 0x80 != 0 {
        return Some(Block::Locked);
    }
    let is_file = matches!(kind, 0x74 | 0x7a);
    if is_file || flags & 0x8000 != 0 {
        content = u64::from(fields.u32());
    }
    if is_file && flags & 0x100 != 0 {
        // The upper half of the length of a large file comes after the other fields.
        fields.take(21);
        content |= u64::from(fields.u32()) << 32;
    }
    (!fields.short).then(|| header.checked_add(content).map(Block::Other))?
}

pub(crate) fn read(session: &Session, mut volumes: Vec<Input>) -> Result<()> {
    session.about("rar", false)?;
    let mut is_cut = false;
    for volume in &mut volumes {
        is_cut |= !has_end(volume)?;
        volume.rewind()?;
    }
    let mut limits = Limits::default();
    limits.max_memory = session.memory;
    limits.max_entries = MAX_ENTRIES;
    limits.max_volumes = MAX_VOLUMES;
    // How much may be written is decided by the side that writes.
    limits.max_entry_size = u64::MAX;
    limits.max_total_size = u64::MAX;
    limits.max_ratio = u64::MAX;
    let mut volumes = volumes.into_iter();
    let first = volumes.next().ok_or(Fault::PartMissing(1))?;
    let mut archive =
        Archive::with_volumes(first, |_| Ok(volumes.next()), limits).map_err(fault)?;
    for index in 0..archive.entries().len() {
        let entry = &archive.entries()[index];
        let item = item(index as u64, entry);
        if !session.wants(item.index) {
            continue;
        }
        if item.kind != Kind::File || session.listing() {
            session.item(item)?;
            continue;
        }
        session.pushed(item, |mut out: &mut dyn Write| {
            archive.extract(index, &mut out).map(drop).map_err(fault)
        })?;
    }
    if is_cut {
        return Err(Fault::damaged("its end is missing").into());
    }
    Ok(())
}

fn item(index: u64, entry: &Entry) -> Item {
    let name = if entry.name_encoding == NameEncoding::CodePage {
        RawName {
            backslash: true,
            ..RawName::unknown(entry.raw_name.clone())
        }
    } else {
        RawName::unicode(entry.name.as_str())
    };
    let target = |bytes: &[u8]| RawName {
        // Links of Windows start with this when they are absolute.
        backslash: entry.host_os == HostOs::Windows,
        ..RawName::meant_as_unicode(bytes)
    };
    let kind = match &entry.kind {
        EntryKind::File => Kind::File,
        EntryKind::Directory => Kind::Folder,
        EntryKind::Symlink { target: bytes, .. } => Kind::Link(target(bytes)),
        EntryKind::Hardlink { target: bytes } => Kind::SameFile(target(bytes)),
        EntryKind::FileCopy { target: bytes } => Kind::CopyOf(target(bytes)),
        EntryKind::Junction { .. } => Kind::Special(special::JUNCTION),
        _ => Kind::Special(special::UNKNOWN),
    };
    let unix = matches!(entry.host_os, HostOs::Unix | HostOs::MacOs | HostOs::BeOs);
    Item {
        size: (kind == Kind::File).then_some(entry.size),
        modified: entry.modified.map(|moment| Moment {
            nanoseconds: moment.nanosecond.min(999_999_999),
            wall: !moment.utc,
            ..time::unix(moment.unix_seconds())
        }),
        mode: unix
            .then(|| u16::try_from(entry.attributes & 0o777).ok())
            .flatten(),
        windows: if unix {
            0
        } else {
            entry.attributes.to_le_bytes()[0] & 3
        },
        encrypted: entry.encrypted,
        ..Item::new(index, name, kind)
    }
}

//! RAR archives, of one volume or many.

use std::io::{Seek, Write};

use twinecut_rar::{Archive, Entry, EntryKind, Error, HostOs, Limits, NameEncoding};

use super::{Input, Result, Session, fault_of, time};
use crate::model::{Fault, Item, Kind, Moment, RawName};
use crate::wire::special;

const MAX_ENTRIES: u32 = 5_000_000;
const MAX_VOLUMES: u32 = 100_000;

fn fault(error: Error) -> Fault {
    use twinecut_rar::Unsupported as Not;
    match error {
        Error::Io(error) => fault_of(error),
        // Only a program can come this far without being one.
        Error::NotRar | Error::Limit(twinecut_rar::LimitKind::SfxSearch) => {
            Fault::unsupported("this is not an archive that twinecut knows")
        }
        Error::NoSuchEntry(_) | Error::NotAFile => Fault::damaged("its headers are wrong"),
        Error::Corrupt(what) => Fault::damaged(what),
        Error::Truncated => Fault::damaged("it ends early"),
        Error::ChecksumMismatch => Fault::damaged("its checksum does not match"),
        Error::PasswordNeeded => Fault::PasswordNeeded,
        Error::PasswordWrong => Fault::PasswordWrong,
        Error::Unsupported(Not::EncryptedData | Not::EncryptedHeaders) => {
            Fault::unsupported("it is encrypted in a way that twinecut does not know")
        }
        Error::Unsupported(Not::OldCompression(_)) => {
            Fault::unsupported("it is compressed by RAR 2 or older, which twinecut does not read")
        }
        Error::Unsupported(Not::Rar5Version(_)) => Fault::unsupported(
            "it is compressed with the method of RAR 7, which twinecut does not read",
        ),
        Error::Unsupported(what) => Fault::unsupported(format!(
            "it uses something that twinecut does not read: {what}"
        )),
        Error::Limit(twinecut_rar::LimitKind::Memory) => Fault::Memory,
        Error::MissingVolume(index) => Fault::PartMissing(index + 1),
        Error::NotFirstVolume => Fault::PartMissing(1),
        Error::WrongVolume { expected, .. } => Fault::PartMissing(expected + 1),
        other => Fault::damaged(other.to_string()),
    }
}

pub(crate) fn read(session: &Session, volumes: Vec<Input>) -> Result<()> {
    session.about("rar", false)?;
    let mut limits = Limits::default();
    limits.max_memory = session.memory;
    limits.max_entries = MAX_ENTRIES;
    limits.max_volumes = MAX_VOLUMES;
    limits.partial = true;
    // How much may be written is decided by the side that writes.
    limits.max_entry_size = u64::MAX;
    limits.max_total_size = u64::MAX;
    limits.max_ratio = u64::MAX;
    let mut volumes = volumes.into_iter();
    let mut first = volumes.next().ok_or(Fault::PartMissing(1))?;
    first.rewind()?;
    let mut archive = Archive::with_volumes(
        first,
        |_| Ok(volumes.next()),
        limits,
        session.password.clone(),
    )
    .map_err(fault)?;
    if !session.listing() {
        // Before anything is told, so that nothing is written with a wrong password.
        archive.check_password().map_err(fault)?;
    }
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
    // The library does not miss it, so that an archive that was cut between two files would look whole.
    if archive.is_cut() {
        return Err(Fault::damaged("it ends early").into());
    }
    if !archive.is_complete() {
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

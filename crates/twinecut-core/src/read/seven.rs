//! 7z archives.

use std::io::{self, Read};
use std::ops::Range;

use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Error, Password};

use super::{Input, Result, Session, Stop, apple, fault_of, time};
use crate::model::{Fault, Item, Kind, RawName};
use crate::wire::special;

/// Marks that the upper half of the attributes is a Unix mode.
const UNIX: u32 = 0x8000;
const MAX_LINK: u64 = 64 << 10;

fn fault(error: Error) -> Fault {
    match error {
        Error::MaxMemLimited { .. } => Fault::Memory,
        Error::PasswordRequired => Fault::PasswordNeeded,
        Error::MaybeBadPassword(_) => Fault::PasswordWrong,
        Error::Io(error, _) => fault_of(error),
        Error::UnsupportedCompressionMethod(name) => Fault::unsupported(format!(
            "it is compressed with {name}, which twinecut does not read"
        )),
        Error::Unsupported(what) => Fault::unsupported(format!(
            "it uses something that twinecut does not read: {what}"
        )),
        Error::ExternalUnsupported => {
            Fault::unsupported("it uses something that twinecut does not read")
        }
        Error::ChecksumVerificationFailed | Error::NextHeaderCrcMismatch => {
            Fault::damaged("its checksum does not match")
        }
        _ => Fault::damaged("its headers are wrong"),
    }
}

/// The library asks for a password again when the one that was given is empty.
fn asked(session: &Session, fault: Fault) -> Fault {
    match fault {
        Fault::PasswordNeeded if session.password.is_some() => Fault::PasswordWrong,
        fault => fault,
    }
}

pub(crate) fn read(session: &Session, mut input: Input) -> Result<()> {
    session.about("7z", false)?;
    let password = session
        .password
        .as_deref()
        .map_or_else(Password::empty, Password::new);
    let kilobytes = usize::try_from(session.memory >> 10).unwrap_or(usize::MAX);
    let archive = Archive::read_with_memory_limit(&mut input, &password, kilobytes)
        .map_err(|error| asked(session, fault(error)))?;
    let mut reader = Reader {
        session,
        archive: &archive,
        password: &password,
        kilobytes,
        input,
        ranges: Vec::new(),
        next: 0,
    };
    reader.find_ranges();
    if session.listing() {
        for (index, entry) in (0..).zip(&archive.files) {
            let encrypted = archive.is_file_encrypted(to_usize(index));
            session.item(item(index, entry, encrypted))?;
        }
        return Ok(());
    }
    reader.check_password()?;
    for block in 0..archive.blocks.len() {
        reader.block(block)?;
    }
    // Folders and empty files are in no block, or between the files of one.
    reader.rest(archive.files.len(), None)
}

fn to_usize(index: u64) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

fn item(index: u64, entry: &ArchiveEntry, encrypted: bool) -> Item {
    let attributes = if entry.has_windows_attributes {
        entry.windows_attributes
    } else {
        0
    };
    let mode = (attributes & UNIX != 0).then_some(attributes >> 16);
    let kind = match mode.map_or(0, |mode| mode >> 12) {
        _ if entry.is_anti_item => Kind::Special(special::UNKNOWN),
        0o12 => Kind::Link(RawName::default()),
        0o1 => Kind::Special(special::PIPE),
        0o2 | 0o6 => Kind::Special(special::DEVICE),
        0o14 => Kind::Special(special::SOCKET),
        _ if entry.is_directory => Kind::Folder,
        _ => Kind::File,
    };
    let ticks = u64::from(entry.last_modified_date);
    Item {
        size: (kind == Kind::File).then_some(entry.size),
        modified: entry
            .has_last_modified_date
            .then(|| time::windows(ticks))
            .flatten(),
        mode: mode.and_then(|mode| u16::try_from(mode & 0o777).ok()),
        windows: if mode.is_none() {
            attributes.to_le_bytes()[0] & 3
        } else {
            0
        },
        encrypted,
        ..Item::new(index, RawName::unicode(entry.name.as_str()), kind)
    }
}

struct Reader<'a> {
    session: &'a Session,
    archive: &'a Archive,
    password: &'a Password,
    kilobytes: usize,
    input: Input,
    /// The files of every block.
    ranges: Vec<Range<usize>>,
    /// The first file that was not told yet.
    next: usize,
}

impl Reader<'_> {
    fn decoder(&mut self, block: usize) -> BlockDecoder<'_, Input> {
        BlockDecoder::new_with_memory_limit(
            1,
            self.kilobytes,
            block,
            self.archive,
            self.password,
            &mut self.input,
        )
    }

    fn find_ranges(&mut self) {
        let mut next = 0;
        for block in 0..self.archive.blocks.len() {
            let decoder = self.decoder(block);
            let first = decoder.entries().first().map(std::ptr::from_ref);
            let count = decoder.entry_count();
            let start = self.archive.files[next..]
                .iter()
                .position(|file| Some(std::ptr::from_ref(file)) == first)
                .map_or(next, |at| next + at);
            next = (start + count).min(self.archive.files.len());
            self.ranges.push(start..next);
        }
    }

    /// Unpacks the smallest encrypted file that comes first in its block, which shows whether the
    /// password is right before anything is told.
    fn check_password(&mut self) -> Result<()> {
        let archive = self.archive;
        let mut smallest: Option<(u64, usize)> = None;
        for (block, range) in self.ranges.iter().enumerate() {
            let mut files = range.clone();
            let Some(first) = files.find(|index| archive.files[*index].has_stream) else {
                continue;
            };
            let size = archive.files[first].size;
            if archive.is_file_encrypted(first) && smallest.is_none_or(|(least, _)| size < least) {
                smallest = Some((size, block));
            }
        }
        let Some((_, block)) = smallest else {
            return Ok(());
        };
        if self.session.password.is_none() {
            return Err(Fault::PasswordNeeded.into());
        }
        let mut wrong = false;
        let result = self.decoder(block).for_each_entries(&mut |entry, content| {
            if entry.has_stream {
                // A wrong key can also look like a stream that is empty.
                let read = io::copy(content, &mut io::sink());
                wrong = !read.is_ok_and(|read| read == entry.size);
                return Ok(false);
            }
            Ok(true)
        });
        match result.map_err(|error| asked(self.session, fault(error))) {
            Err(Fault::PasswordWrong) => Err(Fault::PasswordWrong.into()),
            _ if wrong => Err(Fault::PasswordWrong.into()),
            _ => Ok(()),
        }
    }

    fn block(&mut self, block: usize) -> Result<()> {
        let (archive, session) = (self.archive, self.session);
        let Range { start, end } = self.ranges[block];
        self.rest(start, None)?;
        let last = (start..end)
            .rev()
            .find(|index| session.wants(*index as u64) && archive.files[*index].has_stream);
        let Some(last) = last else {
            return self.rest(end, None);
        };
        let mut index = start;
        let mut stop = None;
        let result = self.decoder(block).for_each_entries(&mut |entry, content| {
            let told = tell(session, archive, index, entry, content);
            index += 1;
            match told {
                Ok(None) => Ok(index <= last),
                Ok(Some(_)) => Ok(false),
                Err(error) => {
                    stop = Some(error);
                    Ok(false)
                }
            }
        });
        if let Some(stop) = stop {
            return Err(stop);
        }
        self.next = index;
        let cause = result.err().map(fault);
        // What follows a fault in the same block cannot be unpacked.
        let cause = cause.unwrap_or_else(|| Fault::damaged("a file in front of it is damaged"));
        self.rest(end, Some(&cause))
    }

    /// Tells the files up to `end` that no block gave.
    fn rest(&mut self, end: usize, cause: Option<&Fault>) -> Result<()> {
        for index in self.next..end {
            let entry = &self.archive.files[index];
            let encrypted = self.archive.is_file_encrypted(index);
            let item = item(index as u64, entry, encrypted);
            match cause {
                Some(fault) if entry.has_stream => self.session.unreadable(item, fault.clone())?,
                _ => self.session.item(item)?,
            }
        }
        self.next = self.next.max(end);
        Ok(())
    }
}

fn tell(
    session: &Session,
    archive: &Archive,
    index: usize,
    entry: &ArchiveEntry,
    content: &mut dyn Read,
) -> std::result::Result<Option<Fault>, Stop> {
    if !session.wants(index as u64) {
        return Ok(None);
    }
    let mut item = item(index as u64, entry, archive.is_file_encrypted(index));
    match item.kind {
        Kind::File => apple::file(session, item, content),
        Kind::Link(_) => {
            let mut target = Vec::new();
            let read = content.take(MAX_LINK).read_to_end(&mut target);
            item.kind = Kind::Link(RawName::meant_as_unicode(target));
            match read {
                Ok(_) => session.item(item).map(|()| None),
                Err(error) => {
                    let fault = fault_of(error);
                    session.unreadable(item, fault.clone())?;
                    Ok(Some(fault))
                }
            }
        }
        _ => session.item(item).map(|()| None),
    }
}

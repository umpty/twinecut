//! Tar archives, plain or inside a compression.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, Read, Seek};
use std::rc::Rc;

use ::tar::{Archive, Entries, Entry, EntryType};

use super::pax::{self, Seen, Tap, Tapped};
use super::{Input, Result, Session, apple, filter};
use crate::model::{Fault, Item, Kind, Moment, RawName};
use crate::wire::special;

/// Most stretches of data in a file with holes.
const MAX_STRETCHES: usize = 1 << 20;

/// Whether these first bytes are a tar header. The checksum also finds the oldest archives, which have
/// no signature.
pub(crate) fn is_tar(head: &[u8]) -> bool {
    let Some(field) = head.get(148..156).filter(|_| head.len() >= 512) else {
        return false;
    };
    let text: String = field
        .iter()
        .map(|byte| char::from(*byte))
        .filter(char::is_ascii_digit)
        .collect();
    let Ok(told) = i64::from_str_radix(&text, 8) else {
        return false;
    };
    let sum = |value: fn(u8) -> i64| -> i64 {
        head[..512]
            .iter()
            .enumerate()
            .map(|(at, byte)| {
                value(if (148..156).contains(&at) {
                    b' '
                } else {
                    *byte
                })
            })
            .sum()
    };
    head[0] != 0 && (sum(i64::from) == told || sum(|byte| i64::from(byte.cast_signed())) == told)
}

pub(crate) fn read_plain(session: &Session, mut input: Input) -> Result<()> {
    session.about("tar", false)?;
    let ended = Rc::new(Cell::new(false));
    let tap = Rc::new(RefCell::new(Tap::new(0)));
    let base = input.stream_position()?;
    let mut archive = Archive::new(Tapped {
        inner: input,
        tap: Rc::clone(&tap),
        ended: Rc::clone(&ended),
        base,
    });
    let entries = archive.entries_with_seek()?;
    each(session, entries, &tap)?;
    if ended.get() {
        return Err(Fault::damaged("it ends early").into());
    }
    Ok(())
}

pub(crate) fn read_wrapped(session: &Session, input: Box<dyn Read>, format: &str) -> Result<()> {
    session.about(format, false)?;
    let ended = Rc::new(Cell::new(false));
    let tap = Rc::new(RefCell::new(Tap::new(0)));
    let mut archive = Archive::new(Tapped {
        inner: input,
        tap: Rc::clone(&tap),
        ended: Rc::clone(&ended),
        base: 0,
    });
    each(session, archive.entries()?, &tap)?;
    // The compression around it is complete, so nothing was cut off, but somebody left out the end.
    if ended.get() {
        session.note("the archive has no mark for its end")?;
    }
    filter::drain(session, archive.into_inner())
}

fn each<R: Read>(session: &Session, entries: Entries<'_, R>, tap: &RefCell<Tap>) -> Result<()> {
    let mut index = 0;
    for entry in entries {
        let mut entry = entry?;
        let seen = tap.borrow_mut().seen.take();
        if entry.header().entry_type() == EntryType::XGlobalHeader {
            continue;
        }
        one(session, index, &mut entry, seen)?;
        index += 1;
    }
    Ok(())
}

fn one<R: Read>(
    session: &Session,
    index: u64,
    entry: &mut Entry<'_, R>,
    seen: Option<Seen>,
) -> Result<()> {
    let seen = seen.filter(|seen| !seen.own_size);
    if let Some(seen) = &seen
        && (seen.header_at != entry.raw_header_position() || seen.size != entry.size())
    {
        return Err(Fault::damaged("a header is described in two ways").into());
    }
    let extra = Extra::of(entry, seen.as_ref())?;
    let long = extra.has_path;
    let raw = |bytes: &[u8]| {
        if long {
            RawName::meant_as_unicode(bytes)
        } else {
            RawName::unknown(bytes)
        }
    };
    let (path, link) = match seen {
        Some(seen) => (
            seen.long_name
                .map(cut_nul)
                .or_else(|| extra.path.clone())
                .unwrap_or_else(|| entry.header().path_bytes().into_owned()),
            seen.long_link
                .map(cut_nul)
                .or_else(|| extra.linkpath.clone())
                .or_else(|| entry.header().link_name_bytes().map(Cow::into_owned)),
        ),
        None => (
            entry.path_bytes().into_owned(),
            entry.link_name_bytes().map(Cow::into_owned),
        ),
    };
    let name = match &extra.sparse_name {
        Some(name) => RawName::meant_as_unicode(name.clone()),
        None => raw(&path),
    };
    let target = link.map(|bytes| raw(&bytes));
    let header = entry.header();
    let old_folder = name.bytes.ends_with(b"/");
    let kind = match header.entry_type() {
        EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
            if old_folder {
                Kind::Folder
            } else {
                Kind::File
            }
        }
        EntryType::Directory => Kind::Folder,
        EntryType::Symlink => Kind::Link(target.unwrap_or_default()),
        EntryType::Link => Kind::SameFile(target.unwrap_or_default()),
        EntryType::Fifo => Kind::Special(special::PIPE),
        EntryType::Block | EntryType::Char => Kind::Special(special::DEVICE),
        // Unknown types are files, says the standard.
        other if other.as_byte().is_ascii_uppercase() => Kind::Special(special::UNKNOWN),
        _ => Kind::File,
    };
    let mode = header.mode().ok();
    let item = Item {
        modified: extra
            .modified
            .or_else(|| moment(header.mtime().unwrap_or_default())),
        mode: mode.and_then(|mode| u16::try_from(mode & 0o777).ok()),
        attributes: extra.attributes,
        ..Item::new(index, name, kind)
    };
    if item.kind != Kind::File {
        return session.item(item);
    }
    let stored = entry.size();
    let mut content: Box<dyn Read + '_> = Box::new(entry);
    let mut size = stored;
    if let Some(sparse) = extra.sparse {
        size = sparse.size;
        content = Box::new(Holes::new(content, sparse)?);
    }
    let item = Item {
        size: Some(size),
        ..item
    };
    if !session.wants(index) {
        return Ok(());
    }
    match apple::file(session, item, &mut content)? {
        // After a fault in the stream there is no telling where the next header is.
        Some(fault) => Err(fault.into()),
        None => Ok(()),
    }
}

fn moment(seconds: u64) -> Option<Moment> {
    Some(Moment {
        seconds: i64::try_from(seconds).ok()?,
        nanoseconds: 0,
        wall: false,
    })
}

/// What the extended header says about an entry.
#[derive(Default)]
struct Extra {
    has_path: bool,
    path: Option<Vec<u8>>,
    linkpath: Option<Vec<u8>>,
    modified: Option<Moment>,
    attributes: Vec<(String, Vec<u8>)>,
    sparse_name: Option<Vec<u8>>,
    sparse: Option<Sparse>,
}

/// A file of which only the stretches with data are stored.
struct Sparse {
    size: u64,
    /// Offset and length. Without them they are in front of the content.
    stretches: Option<Vec<(u64, u64)>>,
}

impl Extra {
    fn of<R: Read>(entry: &mut Entry<'_, R>, seen: Option<&Seen>) -> Result<Self> {
        match seen {
            Some(seen) => match &seen.pax {
                Some(block) => Self::from_records(pax::records(block)?),
                None => Ok(Self::default()),
            },
            None => {
                let Some(records) = entry.pax_extensions()? else {
                    return Ok(Self::default());
                };
                let mut all = Vec::new();
                for record in records {
                    all.push(record?);
                }
                Self::from_records(
                    all.iter()
                        .map(|record| (record.key_bytes(), record.value_bytes()))
                        .collect(),
                )
            }
        }
    }

    fn from_records(records: pax::Records<'_>) -> Result<Self> {
        let mut extra = Self::default();
        let mut sparse: HashMap<String, String> = HashMap::new();
        for (key, value) in records {
            let Ok(key) = str::from_utf8(key) else {
                continue;
            };
            match key {
                "path" => {
                    extra.has_path = true;
                    extra.path = Some(value.to_vec());
                }
                "linkpath" => {
                    extra.has_path = true;
                    extra.linkpath = Some(value.to_vec());
                }
                "mtime" => extra.modified = precise(value),
                "GNU.sparse.name" => extra.sparse_name = Some(value.to_vec()),
                _ => {
                    if let Some(key) = key.strip_prefix("GNU.sparse.") {
                        if matches!(key, "offset" | "numbytes") {
                            return Err(Fault::unsupported(
                                "it holds files with holes in a form that twinecut does not know",
                            )
                            .into());
                        }
                        let value = String::from_utf8_lossy(value).into_owned();
                        sparse.insert(key.to_owned(), value);
                    } else if let Some(name) = key.strip_prefix("SCHILY.xattr.") {
                        extra.attributes.push((name.to_owned(), value.to_vec()));
                    }
                }
            }
        }
        extra.sparse = Sparse::of(&sparse)?;
        Ok(extra)
    }
}

fn cut_nul(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    bytes
}

fn precise(value: &[u8]) -> Option<Moment> {
    let text = str::from_utf8(value).ok()?;
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let mut seconds: i64 = whole.parse().ok()?;
    let digits: String = part.chars().chain("000000000".chars()).take(9).collect();
    let mut nanoseconds: u32 = digits.parse().ok()?;
    if whole.starts_with('-') && nanoseconds > 0 {
        seconds = seconds.checked_sub(1)?;
        nanoseconds = 1_000_000_000 - nanoseconds;
    }
    Some(Moment {
        seconds,
        nanoseconds,
        wall: false,
    })
}

impl Sparse {
    fn of(records: &HashMap<String, String>) -> std::result::Result<Option<Self>, Fault> {
        if records.is_empty() {
            return Ok(None);
        }
        let wrong = || Fault::damaged("a file with holes is described wrongly");
        let number = |key: &str| records.get(key).and_then(|value| value.parse::<u64>().ok());
        if let Some(map) = records.get("map") {
            let numbers: Vec<u64> = map
                .split(',')
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| wrong())?;
            let (pairs, rest) = numbers.as_chunks::<2>();
            if !rest.is_empty() || pairs.len() > MAX_STRETCHES {
                return Err(wrong());
            }
            return Ok(Some(Self {
                size: number("size").ok_or_else(wrong)?,
                stretches: Some(pairs.iter().map(|[at, length]| (*at, *length)).collect()),
            }));
        }
        if number("major") != Some(1) || number("minor") != Some(0) {
            return Err(Fault::unsupported(
                "it holds files with holes in a form that twinecut does not know",
            ));
        }
        Ok(Some(Self {
            size: number("realsize").ok_or_else(wrong)?,
            stretches: None,
        }))
    }
}

/// Puts the holes back into a file.
struct Holes<'a> {
    input: Box<dyn Read + 'a>,
    size: u64,
    position: u64,
    stretches: std::vec::IntoIter<(u64, u64)>,
    current: Option<(u64, u64)>,
}

impl<'a> Holes<'a> {
    fn new(mut input: Box<dyn Read + 'a>, sparse: Sparse) -> Result<Self> {
        let stretches = match sparse.stretches {
            Some(stretches) => stretches,
            None => read_map(&mut input)?,
        };
        let mut end = 0_u64;
        for (at, length) in &stretches {
            let next = at.checked_add(*length).filter(|next| *next <= sparse.size);
            end = next
                .filter(|_| *at >= end)
                .ok_or_else(|| Fault::damaged("a file with holes is described wrongly"))?;
        }
        let mut stretches = stretches.into_iter();
        Ok(Self {
            input,
            size: sparse.size,
            position: 0,
            current: stretches.next(),
            stretches,
        })
    }
}

/// Reads the list of stretches: decimal numbers on lines of their own, filled up to a whole block.
fn read_map(input: &mut dyn Read) -> Result<Vec<(u64, u64)>> {
    let wrong = || Fault::damaged("a file with holes is described wrongly");
    let mut read = 0_usize;
    let mut number = || -> Result<u64> {
        let mut value = 0_u64;
        loop {
            let mut byte = [0];
            input.read_exact(&mut byte)?;
            read += 1;
            match byte[0] {
                b'\n' => return Ok(value),
                digit @ b'0'..=b'9' => {
                    value = value
                        .checked_mul(10)
                        .and_then(|value| value.checked_add(u64::from(digit - b'0')))
                        .ok_or_else(wrong)?;
                }
                _ => return Err(wrong().into()),
            }
        }
    };
    let count = number()?;
    if count > MAX_STRETCHES as u64 {
        return Err(wrong().into());
    }
    let stretches = (0..count)
        .map(|_| Ok((number()?, number()?)))
        .collect::<Result<Vec<_>>>()?;
    let mut filling = vec![0; read.next_multiple_of(512) - read];
    input.read_exact(&mut filling)?;
    Ok(stretches)
}

impl Read for Holes<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let (start, length) = loop {
            match self.current {
                Some((at, length)) if at + length <= self.position => {
                    self.current = self.stretches.next();
                }
                Some(stretch) => break stretch,
                None => break (self.size, 0),
            }
        };
        let within = |left: u64| usize::try_from(left).unwrap_or(usize::MAX).min(out.len());
        let count = if self.position < start {
            let count = within(start - self.position);
            out[..count].fill(0);
            count
        } else {
            let count = within(start + length - self.position);
            let read = self.input.read(&mut out[..count])?;
            if read == 0 && count > 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            read
        };
        self.position += count as u64;
        Ok(count)
    }
}

/// The fault of a tar entry, for the tests of the holes.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::read::fault_of;

    fn holes(map: &[u8], data: &[u8], size: u64) -> std::result::Result<Vec<u8>, Fault> {
        let mut stored = map.to_vec();
        stored.resize(map.len().next_multiple_of(512), 0);
        stored.extend_from_slice(data);
        let sparse = Sparse {
            size,
            stretches: None,
        };
        let mut out = Vec::new();
        let reader = Holes::new(Box::new(stored.as_slice()), sparse);
        match reader {
            Ok(mut reader) => reader.read_to_end(&mut out).map_err(fault_of)?,
            Err(super::super::Stop::Fault(fault)) => return Err(fault),
            Err(super::super::Stop::Gone(_)) => return Err(Fault::Memory),
        };
        Ok(out)
    }

    #[test]
    fn puts_the_holes_back() {
        assert_eq!(
            holes(b"2\n2\n3\n7\n1\n", b"abcd", 10).unwrap(),
            b"\0\0abc\0\0d\0\0"
        );
        assert_eq!(holes(b"0\n", b"", 3).unwrap(), b"\0\0\0");
    }

    #[test]
    fn refuses_stretches_that_overlap_or_leave_the_file() {
        assert!(holes(b"2\n2\n3\n4\n1\n", b"abcd", 10).is_err());
        assert!(holes(b"1\n8\n3\n", b"abc", 10).is_err());
        assert!(holes(b"1\n18446744073709551615\n3\n", b"abc", 10).is_err());
        assert!(holes(b"1\n1\n3\n", b"ab", 10).is_err());
        assert!(holes(b"x\n", b"ab", 10).is_err());
    }

    #[test]
    fn reads_moments_with_parts_of_a_second() {
        let at = |text: &str| precise(text.as_bytes()).map(|m| (m.seconds, m.nanoseconds));
        assert_eq!(at("12.5"), Some((12, 500_000_000)));
        assert_eq!(at("-1.25"), Some((-2, 750_000_000)));
        assert_eq!(at("7"), Some((7, 0)));
        assert_eq!(at("x"), None);
    }
}

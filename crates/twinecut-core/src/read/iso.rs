//! Images of discs: ISO 9660 with the names of Rock Ridge or Joliet.

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

use super::bytes::Fields;
use super::{Input, Result, Session, time};
use crate::model::{Fault, Item, Kind, Moment, RawName};
use crate::wire::special;

const SECTOR: u64 = 2048;
const FIRST_DESCRIPTOR: u64 = 16;
const MAX_DESCRIPTORS: u64 = 64;
const MARK: &[u8] = b"CD001";
/// The mark of a disc that does not have the older format next to UDF.
const ONLY_UDF: &[u8] = b"BEA01";
const UDF: &str = "it is a disc image with UDF, which twinecut does not read";
const RECORD_LENGTH: usize = 33;
const MAX_ENTRIES: usize = 5_000_000;
const MAX_DEPTH: usize = 128;
const MAX_FOLDER: u64 = 256 << 20;
const MAX_CONTINUED: usize = 32;

const FOLDER: u8 = 2;
const MORE_FOLLOWS: u8 = 0x80;

pub(crate) fn is_iso(input: &mut Input) -> io::Result<bool> {
    let mark = input.at(FIRST_DESCRIPTOR * SECTOR + 1, MARK.len())?;
    Ok(mark == MARK || mark == ONLY_UDF)
}

struct Volume {
    block: u64,
    root: Record,
    joliet: bool,
}

#[derive(Clone)]
struct Record {
    /// Where the content is, in bytes, and how long. A large file has more than one stretch.
    stretches: Vec<(u64, u64)>,
    flags: u8,
    name: Vec<u8>,
    modified: Option<Moment>,
    extra: Vec<u8>,
}

impl Record {
    /// Reads the record at the start of `bytes`.
    fn of(bytes: &[u8], block: u64) -> Option<Self> {
        let length = usize::from(*bytes.first()?);
        let bytes = bytes.get(..length).filter(|_| length > RECORD_LENGTH)?;
        let mut fields = Fields::new(&bytes[1..]);
        let before = u64::from(fields.u8());
        let start = u64::from(fields.u32());
        fields.take(4);
        let size = u64::from(fields.u32());
        fields.take(4);
        let date: [u8; 7] = fields.take(7).try_into().ok()?;
        let flags = fields.u8();
        fields.take(6);
        let name_length = usize::from(fields.u8());
        let name = fields.take(name_length).to_vec();
        if fields.short {
            return None;
        }
        // The name is filled up to an even length.
        if name_length.is_multiple_of(2) {
            fields.take(1);
        }
        let [year, month, day, hour, minute, second, zone] = date;
        let modified = time::wall([year, month, day], 1900, [hour, minute, second]);
        Some(Self {
            stretches: vec![((start + before) * block, size)],
            flags,
            name,
            modified: modified.map(|moment| Moment {
                seconds: moment.seconds - i64::from(zone.cast_signed()) * 15 * 60,
                wall: false,
                ..moment
            }),
            extra: fields.rest().to_vec(),
        })
    }

    fn is_folder(&self) -> bool {
        self.flags & FOLDER != 0
    }

    fn size(&self) -> u64 {
        self.stretches.iter().map(|(_, size)| *size).sum()
    }
}

/// What Rock Ridge adds to a record.
#[derive(Default)]
struct Ridge {
    name: Option<Vec<u8>>,
    mode: Option<u32>,
    target: Option<Vec<u8>>,
    /// The folder was moved up in the tree, and its content is at this block.
    moved_to: Option<u64>,
    /// This is where a moved folder ended up. It is told at its real place.
    moved_from: bool,
    packed: bool,
}

pub(crate) fn read(session: &Session, mut input: Input) -> Result<()> {
    session.about("iso", false)?;
    let (volume, has_udf) = volumes(&mut input)?;
    let mut tree = Tree {
        input,
        block: volume.block,
        joliet: volume.joliet,
        skip: None,
        seen: HashSet::new(),
        found: Vec::new(),
    };
    if !tree.joliet {
        tree.skip = tree.ridge_start(&volume.root)?;
    }
    tree.walk(&volume.root)?;
    let told: u64 = tree.found.iter().map(|(_, record)| record.size()).sum();
    if has_udf && told < tree.input.size() / 2 {
        return Err(Fault::unsupported(UDF).into());
    }
    let Tree {
        mut input, found, ..
    } = tree;
    for (item, record) in found {
        if !session.wants(item.index) {
            continue;
        }
        match item.kind {
            Kind::File if !session.listing() => {
                let mut content = Stretches {
                    input: &mut input,
                    left: record.stretches.into_iter(),
                    current: (0, 0),
                };
                session.file(item, &mut content)?;
            }
            _ => session.item(item)?,
        }
    }
    Ok(())
}

/// Chooses the best description of the disc, and tells whether there is a UDF one as well.
fn volumes(input: &mut Input) -> Result<(Volume, bool)> {
    let mut plain = None;
    let mut joliet = None;
    let mut has_udf = false;
    let mut ended = false;
    for sector in FIRST_DESCRIPTOR..FIRST_DESCRIPTOR + MAX_DESCRIPTORS {
        let bytes = input.at(sector * SECTOR, 2048)?;
        let Some(mark) = bytes.get(1..6) else { break };
        match mark {
            b"NSR02" | b"NSR03" => has_udf = true,
            b"BEA01" | b"TEA01" | b"BOOT2" => {}
            MARK if !ended && bytes.len() == 2048 => {
                let mut fields = Fields::new(&bytes[128..]);
                let block = u64::from(fields.u16());
                let kind = bytes[0];
                if kind == 255 {
                    ended = true;
                }
                if !matches!(kind, 1 | 2) {
                    continue;
                }
                let is_joliet =
                    kind == 2 && matches!(bytes.get(88..91), Some(b"%/@" | b"%/C" | b"%/E"));
                if !matches!(block, 512 | 1024 | 2048) {
                    return Err(Fault::damaged("its description is wrong").into());
                }
                let root = Record::of(&bytes[156..], block)
                    .filter(Record::is_folder)
                    .ok_or_else(|| Fault::damaged("its first folder is missing"))?;
                let volume = Volume {
                    block,
                    root,
                    joliet: is_joliet,
                };
                if is_joliet {
                    joliet.get_or_insert(volume);
                } else if kind == 1 {
                    plain.get_or_insert(volume);
                }
            }
            _ if ended => break,
            _ => {}
        }
    }
    let plain = plain.ok_or_else(|| {
        if has_udf {
            Fault::unsupported(UDF)
        } else {
            Fault::damaged("its description is missing")
        }
    })?;
    // Rock Ridge keeps permissions and links, so it goes before Joliet.
    let volume = match joliet {
        Some(joliet) if !has_ridge(input, &plain)? => joliet,
        _ => plain,
    };
    Ok((volume, has_udf))
}

fn has_ridge(input: &mut Input, volume: &Volume) -> Result<bool> {
    let start = volume.root.stretches[0].0;
    let bytes = input.at(start, 2048)?;
    Ok(Record::of(&bytes, volume.block).is_some_and(|own| own.extra.starts_with(b"SP")))
}

struct Tree {
    input: Input,
    block: u64,
    joliet: bool,
    /// Bytes in front of the additions of Rock Ridge. `None` when there are none.
    skip: Option<usize>,
    seen: HashSet<u64>,
    found: Vec<(Item, Record)>,
}

impl Tree {
    /// The first record of the first folder tells whether Rock Ridge is used.
    fn ridge_start(&mut self, root: &Record) -> Result<Option<usize>> {
        let bytes = self.input.at(root.stretches[0].0, 2048)?;
        let Some(own) = Record::of(&bytes, self.block) else {
            return Ok(None);
        };
        Ok(match own.extra.as_slice() {
            [b'S', b'P', _, _, 0xbe, 0xef, skip, ..] => Some(usize::from(*skip)),
            _ => None,
        })
    }

    fn walk(&mut self, root: &Record) -> Result<()> {
        let mut open = vec![(Vec::new(), root.stretches[0], 0)];
        while let Some((path, place, depth)) = open.pop() {
            if !self.seen.insert(place.0) || depth > MAX_DEPTH {
                return Err(Fault::damaged("its folders contain each other").into());
            }
            let mut folders = Vec::new();
            for record in self.folder(place)? {
                let ridge = self.ridge(&record)?;
                if ridge.moved_from {
                    continue;
                }
                let mut name = path.clone();
                name.extend(self.name(&record, &ridge));
                let item = self.item(name, &record, &ridge);
                if item.kind == Kind::Folder {
                    let mut inside = item.name.bytes.clone();
                    inside.push(b'/');
                    let place = match ridge.moved_to {
                        Some(start) => (start, self.size_of_moved(start)?),
                        None => record.stretches[0],
                    };
                    folders.push((inside, place, depth + 1));
                }
                self.found.push((item, record));
                if self.found.len() > MAX_ENTRIES {
                    return Err(Fault::unsupported("it holds more than 5 million files").into());
                }
            }
            open.extend(folders.into_iter().rev());
        }
        Ok(())
    }

    /// The records of a folder, without the two for itself and the one above it.
    fn folder(&mut self, (start, size): (u64, u64)) -> Result<Vec<Record>> {
        if size > MAX_FOLDER {
            return Err(Fault::damaged("a folder is larger than it can be").into());
        }
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        let bytes = self.input.at(start, size)?;
        if bytes.len() < size {
            return Err(Fault::damaged("it ends early").into());
        }
        let mut records: Vec<Record> = Vec::new();
        for sector in bytes.chunks(2048) {
            let mut at = 0;
            while sector.get(at).is_some_and(|length| *length != 0) {
                let record = Record::of(&sector[at..], self.block)
                    .ok_or_else(|| Fault::damaged("a folder is wrong"))?;
                at += usize::from(sector[at]);
                if matches!(record.name.as_slice(), [0 | 1]) {
                    continue;
                }
                match records.last_mut() {
                    Some(last) if last.flags & MORE_FOLLOWS != 0 && last.name == record.name => {
                        last.flags = record.flags;
                        last.stretches.extend(record.stretches);
                    }
                    _ => records.push(record),
                }
            }
        }
        Ok(records)
    }

    /// The size of a folder is in its own first record.
    fn size_of_moved(&mut self, start: u64) -> Result<u64> {
        let bytes = self.input.at(start, 2048)?;
        let own =
            Record::of(&bytes, self.block).ok_or_else(|| Fault::damaged("a folder is missing"))?;
        Ok(own.size())
    }

    fn ridge(&mut self, record: &Record) -> Result<Ridge> {
        let mut ridge = Ridge::default();
        let Some(skip) = self.skip else {
            return Ok(ridge);
        };
        let mut area = record.extra.get(skip..).unwrap_or_default().to_vec();
        let mut link_continues = false;
        for _ in 0..MAX_CONTINUED {
            let mut next = None;
            let mut rest = area.as_slice();
            while let [first, second, length, _, ..] = rest {
                let length = usize::from(*length);
                let Some(body) = rest.get(4..length) else {
                    break;
                };
                let mut fields = Fields::new(body);
                match &[*first, *second] {
                    b"NM" => {
                        let flags = fields.u8();
                        if flags & 6 == 0 {
                            let name = ridge.name.get_or_insert_default();
                            name.extend_from_slice(fields.rest());
                        }
                    }
                    b"PX" => ridge.mode = Some(fields.u32()),
                    b"SL" => {
                        fields.u8();
                        let target = ridge.target.get_or_insert_default();
                        link(target, fields.rest(), &mut link_continues);
                    }
                    b"CL" => ridge.moved_to = Some(u64::from(fields.u32()) * self.block),
                    b"RE" => ridge.moved_from = true,
                    b"ZF" => ridge.packed = true,
                    b"CE" => {
                        let start = fields.u32();
                        fields.take(4);
                        let offset = fields.u32();
                        fields.take(4);
                        next = Some((
                            u64::from(start) * self.block + u64::from(offset),
                            fields.u32(),
                        ));
                    }
                    b"ST" => break,
                    _ => {}
                }
                rest = &rest[length..];
            }
            let Some((start, length)) = next else { break };
            let length = usize::try_from(length).unwrap_or(0).min(2048);
            area = self.input.at(start, length)?;
        }
        Ok(ridge)
    }

    fn name(&self, record: &Record, ridge: &Ridge) -> Vec<u8> {
        if let Some(name) = &ridge.name {
            return name.clone();
        }
        if self.joliet {
            let (units, _) = record.name.as_chunks::<2>();
            let units: Vec<u16> = units.iter().map(|unit| u16::from_be_bytes(*unit)).collect();
            let name = String::from_utf16_lossy(&units);
            return without_version(name.as_bytes()).to_vec();
        }
        let name = without_version(&record.name);
        name.strip_suffix(b".").unwrap_or(name).to_vec()
    }

    fn item(&self, name: Vec<u8>, record: &Record, ridge: &Ridge) -> Item {
        let raw = |bytes: Vec<u8>| {
            if self.joliet {
                RawName::meant_as_unicode(bytes)
            } else {
                RawName::unknown(bytes)
            }
        };
        let kind = match (ridge.mode.map_or(0, |mode| mode >> 12 & 15), &ridge.target) {
            (0o12, target) => Kind::Link(raw(target.clone().unwrap_or_default())),
            (0o1, _) => Kind::Special(special::PIPE),
            (0o2 | 0o6, _) => Kind::Special(special::DEVICE),
            (0o14, _) => Kind::Special(special::SOCKET),
            _ if record.is_folder() || ridge.moved_to.is_some() => Kind::Folder,
            _ if ridge.packed => Kind::Special(special::UNKNOWN),
            _ => Kind::File,
        };
        Item {
            size: (kind == Kind::File).then(|| record.size()),
            modified: record.modified,
            mode: ridge.mode.and_then(|mode| u16::try_from(mode & 0o777).ok()),
            ..Item::new(self.found.len() as u64, raw(name), kind)
        }
    }
}

/// `NAME.TXT;1` has a version behind its name that nobody uses.
fn without_version(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|byte| *byte == b';') {
        Some(at) if name[at + 1..].iter().all(u8::is_ascii_digit) => &name[..at],
        _ => name,
    }
}

/// Adds the parts of a link to its target.
fn link(target: &mut Vec<u8>, mut parts: &[u8], continues: &mut bool) {
    while let [flags, length, rest @ ..] = parts {
        let (name, rest) = rest.split_at(usize::from(*length).min(rest.len()));
        parts = rest;
        if !*continues && !target.is_empty() && !target.ends_with(b"/") {
            target.push(b'/');
        }
        match flags & 0xe {
            2 => target.push(b'.'),
            4 => target.extend_from_slice(b".."),
            8 => target.push(b'/'),
            _ => target.extend_from_slice(name),
        }
        *continues = flags & 1 != 0;
    }
}

struct Stretches<'a> {
    input: &'a mut Input,
    left: std::vec::IntoIter<(u64, u64)>,
    current: (u64, u64),
}

impl Read for Stretches<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.current.1 == 0 {
            match self.left.next() {
                Some(next) => self.current = next,
                None => return Ok(0),
            }
        }
        let (start, left) = &mut self.current;
        self.input.seek(SeekFrom::Start(*start))?;
        let most = usize::try_from(*left).unwrap_or(usize::MAX).min(out.len());
        let read = self.input.read(&mut out[..most])?;
        if read == 0 && most > 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        *start += read as u64;
        *left -= read as u64;
        Ok(read)
    }
}

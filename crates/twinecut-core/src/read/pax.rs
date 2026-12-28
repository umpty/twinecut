//! Reads the extended headers of tar by their own length.
//!
//! The crate `tar` splits them at every newline, which breaks values that hold byte 0x0A, and decides
//! the size of an entry on that. So a second walk over the same bytes finds the headers and the
//! blocks of the extensions, and an entry that the two walks see differently is refused.

use std::cell::{Cell, RefCell};
use std::io::{self, Read, Seek, SeekFrom};
use std::rc::Rc;

use ::tar::{EntryType, Header};

use super::fault_error;
use crate::model::Fault;

const BLOCK: u64 = 512;
const MAX_BLOCK: u64 = 64 << 20;
const MAX_RECORDS: usize = 1 << 16;

pub(super) type Records<'a> = Vec<(&'a [u8], &'a [u8])>;

/// What the headers in front of an entry said.
pub(super) struct Seen {
    pub(super) header_at: u64,
    pub(super) size: u64,
    pub(super) pax: Option<Vec<u8>>,
    pub(super) long_name: Option<Vec<u8>>,
    pub(super) long_link: Option<Vec<u8>>,
    /// The crate decides the size of this kind itself.
    pub(super) own_size: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Block {
    Pax,
    Name,
    Link,
}

struct Capture {
    block: Block,
    start: u64,
    size: u64,
    data: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Tap {
    at: u64,
    next_header: u64,
    head: Vec<u8>,
    capture: Option<Capture>,
    pax: Option<Vec<u8>>,
    long_name: Option<Vec<u8>>,
    long_link: Option<Vec<u8>>,
    over: bool,
    pub(super) seen: Option<Seen>,
}

fn refused() -> Fault {
    Fault::damaged("a header is described in two ways")
}

impl Tap {
    pub(super) fn new(at: u64) -> Self {
        Self {
            at,
            next_header: at,
            ..Self::default()
        }
    }

    fn feed(&mut self, bytes: &[u8]) -> Result<(), Fault> {
        let mut bytes = bytes;
        while !bytes.is_empty() && !self.over {
            if self.at < self.next_header {
                let count = usize::try_from(self.next_header - self.at)
                    .map_or(bytes.len(), |gap| gap.min(bytes.len()));
                self.body(&bytes[..count])?;
                bytes = &bytes[count..];
                continue;
            }
            if self.at != self.next_header + self.head.len() as u64 {
                return Err(refused());
            }
            let count = (512 - self.head.len()).min(bytes.len());
            self.head.extend_from_slice(&bytes[..count]);
            self.at += count as u64;
            bytes = &bytes[count..];
            if self.head.len() == 512 {
                let head = std::mem::take(&mut self.head);
                self.header(&head)?;
            }
        }
        Ok(())
    }

    fn body(&mut self, bytes: &[u8]) -> Result<(), Fault> {
        if let Some(capture) = &mut self.capture {
            let end = capture.start + capture.size;
            let from = self.at.max(capture.start);
            let to = (self.at + bytes.len() as u64).min(end);
            if from < to {
                if from != capture.start + capture.data.len() as u64 {
                    return Err(refused());
                }
                let offset = usize::try_from(from - self.at).map_err(|_| refused())?;
                let count = usize::try_from(to - from).map_err(|_| refused())?;
                capture
                    .data
                    .extend_from_slice(&bytes[offset..offset + count]);
                if to == end {
                    let done = self.capture.take().expect("it was just used");
                    match done.block {
                        Block::Pax => self.pax = Some(done.data),
                        Block::Name => self.long_name = Some(done.data),
                        Block::Link => self.long_link = Some(done.data),
                    }
                }
            }
        }
        self.at += bytes.len() as u64;
        Ok(())
    }

    fn header(&mut self, head: &[u8]) -> Result<(), Fault> {
        let header_at = self.next_header;
        if head.iter().all(|byte| *byte == 0) {
            self.over = true;
            return Ok(());
        }
        let header = Header::from_byte_slice(head);
        let Ok(mut size) = header.entry_size() else {
            self.over = true;
            return Ok(());
        };
        let data_at = header_at + BLOCK;
        if self.capture.is_some() {
            return Err(refused());
        }
        // Without one of these marks the crate passes such a block on as an item.
        let known = header.as_ustar().is_some() || header.as_gnu().is_some();
        let block = match header.entry_type() {
            EntryType::XHeader if known => Some(Block::Pax),
            EntryType::GNULongName if known => Some(Block::Name),
            EntryType::GNULongLink if known => Some(Block::Link),
            _ => None,
        };
        let mut own_size = false;
        if let Some(block) = block {
            if size > MAX_BLOCK {
                return Err(Fault::damaged("a header is too large"));
            }
            self.capture = Some(Capture {
                block,
                start: data_at,
                size,
                data: Vec::new(),
            });
            if size == 0 {
                self.capture = None;
            }
        } else {
            let pax = self.pax.take();
            if let Some(told) = pax.as_deref().map(size_of_entry).transpose()?.flatten() {
                size = told;
            }
            if header.entry_type() == EntryType::GNUSparse {
                own_size = true;
                self.over = true;
            }
            self.seen = Some(Seen {
                header_at,
                size,
                pax,
                long_name: self.long_name.take(),
                long_link: self.long_link.take(),
                own_size,
            });
        }
        let padded = size
            .checked_add(BLOCK - 1)
            .ok_or_else(|| Fault::damaged("a size is too large"))?
            & !(BLOCK - 1);
        self.next_header = data_at
            .checked_add(padded)
            .ok_or_else(|| Fault::damaged("a size is too large"))?;
        Ok(())
    }
}

fn size_of_entry(block: &[u8]) -> Result<Option<u64>, Fault> {
    let mut size = None;
    for (key, value) in records(block)? {
        if key == b"size" {
            let told = str::from_utf8(value)
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
                .ok_or_else(|| Fault::damaged("a size in a pax header is not a number"))?;
            size = Some(told);
        }
    }
    Ok(size)
}

/// The records of an extended header: a length in decimal, a space, the key, `=`, the value and a
/// newline, where the length counts everything including itself.
pub(super) fn records(block: &[u8]) -> Result<Records<'_>, Fault> {
    let wrong = || Fault::damaged("a record in a pax header has the wrong length");
    let mut out = Vec::new();
    let mut rest = block;
    while !rest.is_empty() {
        let space = rest
            .iter()
            .take(21)
            .position(|byte| *byte == b' ')
            .filter(|space| *space > 0)
            .ok_or_else(wrong)?;
        let length: usize = str::from_utf8(&rest[..space])
            .ok()
            .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(wrong)?;
        if length <= space + 1 || length > rest.len() || rest[length - 1] != b'\n' {
            return Err(wrong());
        }
        let body = &rest[space + 1..length - 1];
        let equals = body
            .iter()
            .position(|byte| *byte == b'=')
            .ok_or_else(wrong)?;
        if out.len() >= MAX_RECORDS {
            return Err(Fault::damaged("a pax header has too many records"));
        }
        out.push((&body[..equals], &body[equals + 1..]));
        rest = &rest[length..];
    }
    Ok(out)
}

/// Passes everything through and lets the second walk look at it.
pub(super) struct Tapped<R> {
    pub(super) inner: R,
    pub(super) tap: Rc<RefCell<Tap>>,
    pub(super) ended: Rc<Cell<bool>>,
    pub(super) base: u64,
}

impl<R: Read> Read for Tapped<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(out)?;
        if read == 0 && !out.is_empty() {
            self.ended.set(true);
        }
        self.tap
            .borrow_mut()
            .feed(&out[..read])
            .map_err(fault_error)?;
        Ok(read)
    }
}

impl<R: Seek> Seek for Tapped<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = self.inner.seek(to)?;
        self.tap.borrow_mut().at = at.saturating_sub(self.base);
        Ok(at)
    }
}

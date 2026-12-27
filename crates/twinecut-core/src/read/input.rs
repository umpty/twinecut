//! The bytes of an archive, asked for when they are needed.

use std::cell::RefCell;
use std::io::{self, Read, Seek, SeekFrom};
use std::rc::Rc;

use super::{Host, fill};

const SMALL: u32 = 32 << 10;
const LARGE: u32 = 1 << 20;

/// One archive, or one volume of it, that can be read from any position.
pub struct Input {
    host: Rc<RefCell<dyn Host>>,
    /// The parts it consists of: the number, where it starts here, and its size.
    parts: Vec<(u32, u64, u64)>,
    size: u64,
    position: u64,
    buffer: Vec<u8>,
    buffer_start: u64,
    /// How much to ask for. It grows while the reading is in order.
    ahead: u32,
}

impl Input {
    /// All parts put end to end.
    pub(crate) fn joined(host: &Rc<RefCell<dyn Host>>, sizes: &[u64]) -> Self {
        let mut parts = Vec::with_capacity(sizes.len());
        let mut start = 0_u64;
        for (number, size) in (0..).zip(sizes) {
            parts.push((number, start, *size));
            start = start.saturating_add(*size);
        }
        Self {
            host: Rc::clone(host),
            parts,
            size: start,
            position: 0,
            buffer: Vec::new(),
            buffer_start: 0,
            ahead: SMALL,
        }
    }

    /// Every part by itself.
    pub(crate) fn volumes(host: &Rc<RefCell<dyn Host>>, sizes: &[u64]) -> Vec<Self> {
        (0..)
            .zip(sizes)
            .map(|(number, size)| Self {
                parts: vec![(number, 0, *size)],
                size: *size,
                ..Self::joined(host, &[])
            })
            .collect()
    }

    pub(crate) fn size(&self) -> u64 {
        self.size
    }

    /// Where a position in a part is in the whole.
    pub(crate) fn start_of_part(&self, part: u32) -> Option<u64> {
        self.parts
            .get(usize::try_from(part).ok()?)
            .map(|(_, start, _)| *start)
    }

    pub(crate) fn part_count(&self) -> usize {
        self.parts.len()
    }

    /// Reads bytes at a position. Fewer than asked for means that the archive ends there.
    pub(crate) fn at(&mut self, offset: u64, length: usize) -> io::Result<Vec<u8>> {
        self.position = offset;
        let mut bytes = vec![0; length];
        let filled = fill(self, &mut bytes)?;
        bytes.truncate(filled);
        Ok(bytes)
    }

    pub(crate) fn starts_with(&mut self, magic: &[u8]) -> io::Result<bool> {
        Ok(self.at(0, magic.len())? == magic)
    }

    fn refill(&mut self) -> io::Result<()> {
        let in_order = self.position == self.buffer_start + self.buffer.len() as u64;
        self.ahead = if in_order {
            (self.ahead * 2).min(LARGE)
        } else {
            SMALL
        };
        let position = self.position;
        let at = self
            .parts
            .partition_point(|(_, start, _)| *start <= position);
        // Empty parts start where the next one does, so the last that starts here has the bytes.
        let (number, start, size) = self.parts[at - 1];
        let offset = position - start;
        let length = u64::from(self.ahead).min(size - offset);
        let length = u32::try_from(length).unwrap_or(LARGE);
        self.buffer = self.host.borrow_mut().fetch(number, offset, length)?;
        self.buffer_start = position;
        if self.buffer.is_empty() {
            // The file became shorter while it was read.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

impl Read for Input {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.position >= self.size {
            return Ok(0);
        }
        let buffered = self.buffer_start..self.buffer_start + self.buffer.len() as u64;
        if !buffered.contains(&self.position) {
            self.refill()?;
        }
        let at = usize::try_from(self.position - self.buffer_start)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let from = &self.buffer[at..];
        let count = from.len().min(out.len());
        out[..count].copy_from_slice(&from[..count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Input {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::wire::Report;

    /// A host that holds the parts in memory and collects what it is told.
    #[derive(Default)]
    pub(crate) struct Memory {
        pub(crate) parts: Vec<Vec<u8>>,
        pub(crate) told: Vec<Report>,
    }

    impl Host for Memory {
        fn fetch(&mut self, part: u32, offset: u64, length: u32) -> io::Result<Vec<u8>> {
            let part = &self.parts[part as usize];
            let start = usize::try_from(offset).map_or(part.len(), |start| start.min(part.len()));
            let end = (start + length as usize).min(part.len());
            Ok(part[start..end].to_vec())
        }

        fn tell(&mut self, report: &Report) -> io::Result<()> {
            let mut bytes = Vec::new();
            crate::wire::send_report(&mut bytes, report)?;
            let report = crate::wire::receive_report(&mut bytes.as_slice())?;
            self.told.extend(report);
            Ok(())
        }

        fn content(&mut self, data: &[u8]) -> io::Result<()> {
            if let Some(Report::Data(last)) = self.told.last_mut() {
                last.extend_from_slice(data);
            } else {
                self.told.push(Report::Data(data.to_vec()));
            }
            Ok(())
        }
    }

    fn input(parts: &[&[u8]]) -> Input {
        let sizes: Vec<_> = parts.iter().map(|part| part.len() as u64).collect();
        let host: Rc<RefCell<dyn Host>> = Rc::new(RefCell::new(Memory {
            parts: parts.iter().map(|part| part.to_vec()).collect(),
            ..Memory::default()
        }));
        Input::joined(&host, &sizes)
    }

    #[test]
    fn reads_across_the_parts_and_skips_empty_ones() {
        let mut input = input(&[b"ab", b"", b"cde", b"", b"f"]);
        let mut all = String::new();
        input.read_to_string(&mut all).unwrap();
        assert_eq!(all, "abcdef");
        assert_eq!(input.at(1, 3).unwrap(), b"bcd");
        assert_eq!(input.at(4, 9).unwrap(), b"ef");
        assert_eq!(input.at(99, 9).unwrap(), b"");
        assert_eq!(input.seek(SeekFrom::End(-1)).unwrap(), 5);
        assert!(input.seek(SeekFrom::Current(-6)).is_err());
    }

    #[test]
    fn a_part_that_became_shorter_is_an_early_end() {
        let host: Rc<RefCell<dyn Host>> = Rc::new(RefCell::new(Memory {
            parts: vec![vec![1; 10]],
            ..Memory::default()
        }));
        let mut input = Input::joined(&host, &[20]);
        let error = input.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}

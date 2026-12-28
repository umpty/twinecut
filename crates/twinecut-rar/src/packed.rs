// Copyright (c) 2026 Josh Lambert
// Changed for twinecut: decrypts.

//! An entry's packed data as one stream, across the volumes it is split over.

use std::io::{self, Read, Seek, SeekFrom};

use crate::crypt::{Stream, BLOCK};
use crate::entry::Segment;

const PIECE: usize = 64 * 1024;

/// Reads the segments of one entry in order, seeking into each volume as needed. Ends (returns
/// 0) after the last byte of the last segment; a volume that ends early is an error.
///
/// The cipher runs on from one volume into the next, so that only all parts together are a whole
/// number of blocks.
pub(crate) struct Packed<'a, R> {
    volumes: &'a mut [R],
    segments: &'a [Segment],
    next: usize,
    current: usize,
    left: u64,
    stream: Option<Stream>,
    /// Decrypted bytes that were not read yet.
    plain: Vec<u8>,
    place: usize,
    total_left: u64,
}

fn damaged(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, what)
}

impl<'a, R: Read + Seek> Packed<'a, R> {
    pub(crate) fn new(volumes: &'a mut [R], segments: &'a [Segment]) -> Self {
        let total_left = segments
            .iter()
            .fold(0_u64, |sum, segment| sum.saturating_add(segment.length));
        Self {
            volumes,
            total_left,
            segments,
            next: 0,
            current: 0,
            left: 0,
            stream: segments
                .first()
                .and_then(|segment| segment.cipher)
                .map(|cipher| cipher.stream()),
            plain: Vec::new(),
            place: 0,
        }
    }

    /// Packed bytes not read yet.
    pub(crate) fn remaining(&self) -> u64 {
        self.total_left
    }

    /// Goes to the next segment that holds something. `false` when there is none.
    fn advance(&mut self) -> io::Result<bool> {
        while self.left == 0 {
            let Some(segment) = self.segments.get(self.next) else {
                return Ok(false);
            };
            self.next += 1;
            if segment.length == 0 {
                continue;
            }
            self.current = segment.volume as usize;
            let volume = self
                .volumes
                .get_mut(self.current)
                .ok_or_else(|| damaged("missing volume"))?;
            volume.seek(SeekFrom::Start(segment.offset))?;
            self.left = segment.length;
        }
        Ok(true)
    }

    fn raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let most = usize::try_from(self.left).unwrap_or(usize::MAX);
        let want = buf.len().min(most);
        let read = self.volumes[self.current].read(&mut buf[..want])?;
        if read == 0 {
            return Err(damaged("volume ends inside packed data"));
        }
        self.left -= read as u64;
        Ok(read)
    }

    fn decrypt_more(&mut self) -> io::Result<()> {
        let most = usize::try_from(self.total_left).unwrap_or(usize::MAX);
        let mut piece = std::mem::take(&mut self.plain);
        piece.resize(PIECE.min(most), 0);
        let mut filled = 0;
        while filled < piece.len() && self.advance()? {
            filled += self.raw(&mut piece[filled..])?;
        }
        piece.truncate(filled);
        if piece.len() % BLOCK != 0 {
            return Err(damaged("encrypted data that is no whole number of blocks"));
        }
        if let Some(stream) = &mut self.stream {
            stream.decrypt(&mut piece);
        }
        self.plain = piece;
        self.place = 0;
        Ok(())
    }
}

impl<R: Read + Seek> Read for Packed<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.place == self.plain.len() {
            if self.stream.is_none() {
                if !self.advance()? {
                    return Ok(0);
                }
                let count = self.raw(buf)?;
                self.total_left -= count as u64;
                return Ok(count);
            }
            self.decrypt_more()?;
            if self.plain.is_empty() {
                return Ok(0);
            }
        }
        let ready = &self.plain[self.place..];
        let count = ready.len().min(buf.len());
        buf[..count].copy_from_slice(&ready[..count]);
        self.place += count;
        self.total_left -= count as u64;
        Ok(count)
    }
}

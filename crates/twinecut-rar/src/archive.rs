//! Opening an archive, listing its entries across volumes, and extracting them.

use std::io::{self, Read, Seek, Write};

use crate::blake2sp::Blake2sp;
use crate::crypt::{self, Secrets};
use crate::entry::{Checksum, Entry};
use crate::packed::Packed;
use crate::{crc32, rar4, rar5, sfx, Error, LimitKind, Limits, Result, Unsupported};

/// The archive format version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// RAR 1.5 to 4.x (signature `Rar!\x1a\x07\x00`).
    Rar4,
    /// RAR 5 and later (signature `Rar!\x1a\x07\x01\x00`).
    Rar5,
}

/// One file header's share of an entry: the whole entry, or one volume's part of a split one.
#[derive(Debug)]
pub(crate) struct Part {
    pub entry: Entry,
    pub split_before: bool,
    pub split_after: bool,
}

/// What one volume holds.
#[derive(Debug, Default)]
pub(crate) struct VolumeScan {
    pub parts: Vec<Part>,
    /// The main header says the archive is a volume of a multi-volume set.
    pub is_volume: bool,
    pub solid: bool,
    /// RAR 5: the volume number (0 for the first).
    pub volume_number: Option<u32>,
    /// RAR 5: the end of archive header says whether another volume follows.
    pub more_volumes: Option<bool>,
    pub end_found: bool,
    /// The volume ends in the middle of a block.
    pub cut: bool,
}

/// Turns the end of a volume in the middle of a block into a cut volume, when that is allowed.
pub(crate) fn settle(
    limits: &Limits,
    mut scan: VolumeScan,
    result: Result<()>,
) -> Result<VolumeScan> {
    match result {
        Ok(()) => Ok(scan),
        Err(Error::Truncated) if limits.partial => {
            scan.cut = true;
            Ok(scan)
        }
        Err(error) => Err(error),
    }
}

/// Where extracted bytes go, with the running checksums and a hard stop at the declared size.
pub(crate) struct Sink<'a> {
    out: Option<&'a mut dyn Write>,
    hash: bool,
    crc: u32,
    blake: Option<Blake2sp>,
    written: u64,
    limit: u64,
}

impl<'a> Sink<'a> {
    pub(crate) fn new(
        out: Option<&'a mut dyn Write>,
        limit: u64,
        checksum: Option<Checksum>,
    ) -> Self {
        Self {
            hash: out.is_some(),
            out,
            crc: 0,
            blake: matches!(checksum, Some(Checksum::Blake2sp(_))).then(Blake2sp::new),
            written: 0,
            limit,
        }
    }

    /// A sink that verifies but writes nowhere.
    pub(crate) fn verify_only(limit: u64, checksum: Option<Checksum>) -> Self {
        let mut s = Self::new(None, limit, checksum);
        s.hash = true;
        s
    }

    /// A sink that only counts (data skipped inside a solid stream).
    pub(crate) fn discard(limit: u64) -> Self {
        Self::new(None, limit, None)
    }

    pub(crate) fn put(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if data.len() as u64 > self.limit - self.written {
            return Err(Error::Corrupt("uncompressed data exceeds declared size"));
        }
        if self.hash {
            self.crc = crc32::update(self.crc, data);
            if let Some(b) = &mut self.blake {
                b.update(data);
            }
        }
        if let Some(out) = &mut self.out {
            out.write_all(data).map_err(Error::Output)?;
        }
        self.written += data.len() as u64;
        Ok(())
    }

    pub(crate) fn written(&self) -> u64 {
        self.written
    }

    /// Checks the size and the checksum once all data is out.
    pub(crate) fn finish(self, checksum: Option<Checksum>, seal: Option<[u8; 32]>) -> Result<u64> {
        if self.written != self.limit {
            return Err(Error::Truncated);
        }
        if self.hash {
            let mut blake = self.blake.map(Blake2sp::finish);
            let mut crc = self.crc;
            if let Some(key) = &seal {
                crc = crypt::seal_crc(key, crc);
                blake = blake.map(|hash| crypt::seal_hash(key, &hash));
            }
            match checksum {
                Some(Checksum::Crc32(c)) if c != crc => return Err(Error::ChecksumMismatch),
                Some(Checksum::Blake2sp(h)) if blake != Some(h) => {
                    return Err(Error::ChecksumMismatch)
                }
                _ => {}
            }
        }
        Ok(self.written)
    }
}

/// The RAR 5 decoder kept between the entries of a solid stream.
struct SolidState {
    decoder: SolidDecoder,
    /// The entry after the last one decoded.
    next: usize,
}

enum SolidDecoder {
    Rar4(Box<rar4::Solid>),
    Rar5(Box<rar5::Decoder>),
}

/// A RAR archive: its entries, listed when it is opened, and the volumes their data is in.
pub struct Archive<R> {
    volumes: Vec<R>,
    entries: Vec<Entry>,
    format: Format,
    solid: bool,
    limits: Limits,
    written: u64,
    solid_state: Option<SolidState>,
    is_complete: bool,
    is_cut: bool,
}

impl<R> std::fmt::Debug for Archive<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Archive")
            .field("format", &self.format)
            .field("entries", &self.entries.len())
            .field("volumes", &self.volumes.len())
            .field("solid", &self.solid)
            .finish_non_exhaustive()
    }
}

impl<R> Archive<R> {
    /// The archive's files, directories and links, in archive order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Every volume has the mark of its end. An archive that was cut between two files has not.
    pub fn is_complete(&self) -> bool {
        self.is_complete
    }

    /// The archive ends in the middle of a block or of the data of a file, which only
    /// [`Limits::partial`] lets it list.
    pub fn is_cut(&self) -> bool {
        self.is_cut
    }
}

impl<R: Read + Seek> Archive<R> {
    /// Reads an archive and, for a multi-volume set, the rest of its volumes: `next_volume(n)`
    /// is called with `n` = 1, 2, ... (0 is `first`) and returns the volume's source, or `None`
    /// when there is no such volume. It is only called while the archive says more volumes
    /// follow (RAR 5), or while the set is marked multi-volume (RAR 4, whose last volume is
    /// found when the callback returns `None`).
    ///
    /// All headers of all volumes are read now; nothing is decompressed.
    ///
    /// # Errors
    ///
    /// [`Error::NotRar`] when there is no archive; [`Error::Corrupt`] or [`Error::Truncated`]
    /// for damaged headers; [`Error::Unsupported`] for encrypted headers;
    /// [`Error::NotFirstVolume`], [`Error::MissingVolume`] and [`Error::WrongVolume`] for
    /// volume sets; [`Error::Limit`] when an archive exceeds `limits`.
    pub fn with_volumes<F>(
        mut first: R,
        mut next_volume: F,
        limits: Limits,
        password: Option<String>,
    ) -> Result<Self>
    where
        F: FnMut(u32) -> io::Result<Option<R>>,
    {
        let secrets = Secrets::new(password);
        let base = first.stream_position()?;
        let (format, start) = sfx::locate(&mut first, base, limits.sfx_search)?;
        let scan = |src: &mut R, start: u64, index: u32, count: u32| match format {
            Format::Rar4 => rar4::header::scan_volume(src, start, index, &limits, count, &secrets),
            Format::Rar5 => rar5::header::scan_volume(src, start, index, &limits, count, &secrets),
        };
        let mut volumes = vec![first];
        let scan0 = scan(&mut volumes[0], start, 0, 0)?;
        if scan0.parts.first().is_some_and(|p| p.split_before)
            || scan0.volume_number.unwrap_or(0) != 0
        {
            return Err(Error::NotFirstVolume);
        }
        let solid = scan0.solid;
        let mut count = scan0.parts.len() as u32;
        let mut scans = vec![scan0];
        while let Some(last) = scans.last() {
            if last.cut {
                break;
            }
            let pending = last.parts.last().is_some_and(|p| p.split_after);
            let more = last.is_volume && last.more_volumes.unwrap_or(true);
            if !pending && !more {
                break;
            }
            let index = volumes.len() as u32;
            if index >= limits.max_volumes {
                return Err(Error::Limit(LimitKind::Volumes));
            }
            let must = pending || last.more_volumes == Some(true);
            let Some(mut src) = next_volume(index).map_err(Error::Io)? else {
                if must {
                    return Err(Error::MissingVolume(index));
                }
                break;
            };
            let vbase = src.stream_position()?;
            let mut sig = [0u8; 8];
            let n = read_some(&mut src, &mut sig)?;
            if sfx::signature_at(&sig[..n]) != Some(format) {
                return Err(Error::Corrupt(
                    "next volume is not a volume of this archive",
                ));
            }
            let s = scan(&mut src, vbase, index, count)?;
            if let Some(found) = s.volume_number {
                if found != index {
                    return Err(Error::WrongVolume {
                        expected: index,
                        found,
                    });
                }
            }
            if !s.is_volume {
                return Err(Error::Corrupt("next volume is not marked as a volume"));
            }
            count += s.parts.len() as u32;
            volumes.push(src);
            scans.push(s);
        }
        let is_cut = scans.iter().any(|scan| scan.cut);
        let is_complete = !is_cut && scans.iter().all(|scan| scan.end_found);
        let entries = merge(scans)?;
        Ok(Self {
            volumes,
            entries,
            format,
            solid,
            limits,
            written: 0,
            solid_state: None,
            is_complete,
            is_cut,
        })
    }

    /// Extracts entry `index` to `out` and verifies its checksum. Returns the number of bytes
    /// written. In a RAR 5 solid archive the entries before it in the same solid stream are
    /// decoded too (and their output discarded); extracting in archive order decodes each
    /// entry once.
    ///
    /// Nothing is written beyond the entry's declared size. On an error the bytes already
    /// written to `out` are not valid: write to a temporary file and keep it only on `Ok`.
    ///
    /// # Errors
    ///
    /// [`Error::NoSuchEntry`]; [`Error::NotAFile`] for directories and links;
    /// [`Error::Unsupported`] for encrypted data and the features this crate does not read;
    /// [`Error::Limit`] for an entry over the size, ratio, total or memory limits;
    /// [`Error::Corrupt`], [`Error::Truncated`] and [`Error::ChecksumMismatch`] for damaged data;
    /// [`Error::Output`] when writing to `out` fails.
    pub fn extract(&mut self, index: usize, out: &mut dyn Write) -> Result<u64> {
        self.run(index, Some(out))
    }

    /// Decodes entry `index` and verifies its checksum without writing it anywhere. Counts
    /// against no output limit except `max_entry_size` and `max_ratio`.
    ///
    /// # Errors
    ///
    /// As [`Archive::extract`].
    pub fn test(&mut self, index: usize) -> Result<()> {
        self.run(index, None).map(|_| ())
    }

    fn check_limits(&self, e: &Entry) -> Result<()> {
        if e.size > self.limits.max_entry_size {
            return Err(Error::Limit(LimitKind::EntrySize));
        }
        if e.size > self.limits.ratio_floor
            && (e.packed_size == 0 || e.size / e.packed_size > self.limits.max_ratio)
        {
            return Err(Error::Limit(LimitKind::Ratio));
        }
        Ok(())
    }

    fn run(&mut self, index: usize, out: Option<&mut dyn Write>) -> Result<u64> {
        let e = self.entries.get(index).ok_or(Error::NoSuchEntry(index))?;
        if !e.is_file() {
            return Err(Error::NotAFile);
        }
        if e.is_locked() {
            return Err(e.why_locked());
        }
        self.check_limits(e)?;
        let writing = out.is_some();
        if writing
            && e.size > self.limits.max_total_size - self.written.min(self.limits.max_total_size)
        {
            return Err(Error::Limit(LimitKind::TotalSize));
        }
        let checksum = e.checksum;
        let size = e.size;
        let seal = e.data.seal;
        let mut sink = match out {
            Some(o) => Sink::new(Some(o), size, checksum),
            None => Sink::verify_only(size, checksum),
        };
        let result = self.decode(index, &mut sink);
        let n = result.and_then(|()| sink.finish(checksum, seal));
        if n.is_err() {
            // A failed decode leaves no state worth continuing from.
            self.solid_state = None;
        }
        let n = n?;
        if writing {
            self.written += n;
        }
        Ok(n)
    }

    fn decode(&mut self, index: usize, sink: &mut Sink<'_>) -> Result<()> {
        let e = &self.entries[index];
        match e.data.format {
            Format::Rar4 => {
                let method = e.data.method;
                match method {
                    0x30 => self.unstore(index, sink),
                    0x31..=0x35 => {
                        if e.unpack_version < 29 {
                            return Err(Error::Unsupported(Unsupported::OldCompression(
                                e.unpack_version,
                            )));
                        }
                        if self.solid {
                            return self.solid_entry(index, sink);
                        }
                        let size = e.size;
                        let mut input =
                            Packed::new(&mut self.volumes, &self.entries[index].data.segments);
                        rar4::decode(&mut input, size, &self.limits, sink)
                    }
                    m => Err(Error::Unsupported(Unsupported::Method(m))),
                }
            }
            Format::Rar5 => match e.data.method {
                0 => self.unstore(index, sink),
                1..=5 => self.solid_entry(index, sink),
                m => Err(Error::Unsupported(Unsupported::Method(m))),
            },
        }
    }

    fn unstore(&mut self, index: usize, sink: &mut Sink<'_>) -> Result<()> {
        let e = &self.entries[index];
        // Encrypted data ends with a whole block.
        let fill = if e.encrypted { crypt::BLOCK as u64 } else { 1 };
        if e.packed_size < e.size || e.packed_size - e.size >= fill {
            return Err(Error::Corrupt(
                "stored entry's packed and unpacked sizes differ",
            ));
        }
        let mut input = Packed::new(&mut self.volumes, &e.data.segments);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = input.read(&mut buf).map_err(Error::from)?;
            if n == 0 {
                return Ok(());
            }
            let left = usize::try_from(e.size - sink.written()).unwrap_or(usize::MAX);
            sink.put(&buf[..n.min(left)])?;
        }
    }

    /// Whether extracting this entry changes what the entries behind it in the same solid stream
    /// build on.
    fn touches_window(e: &Entry) -> bool {
        let is_stored = match e.data.format {
            Format::Rar4 => e.data.method == 0x30,
            Format::Rar5 => e.data.method == 0,
        };
        !e.is_dir() && !is_stored && e.packed_size > 0
    }

    fn new_decoder(&self, index: usize) -> Result<SolidDecoder> {
        let e = &self.entries[index];
        Ok(match e.data.format {
            Format::Rar4 => {
                SolidDecoder::Rar4(Box::new(rar4::Solid::new(e.dictionary_size, &self.limits)?))
            }
            Format::Rar5 => {
                SolidDecoder::Rar5(Box::new(rar5::Decoder::new(e.data.window, &self.limits)?))
            }
        })
    }

    fn solid_entry(&mut self, index: usize, sink: &mut Sink<'_>) -> Result<()> {
        let e = &self.entries[index];
        let continues = self.solid && e.solid;
        if !continues {
            self.solid_state = None;
            let decoder = self.new_decoder(index)?;
            let decoder = self.one(decoder, index, sink, false)?;
            self.solid_state = Some(SolidState {
                decoder,
                next: index + 1,
            });
            return Ok(());
        }
        // Find where this solid stream starts: the closest compressed entry before this one
        // that does not continue an earlier one.
        let start = (0..index)
            .rev()
            .find(|&j| Self::touches_window(&self.entries[j]) && !self.entries[j].solid)
            .ok_or(Error::Corrupt(
                "declared solid file, but no preceding file starts the stream",
            ))?;
        let (mut decoder, resume) = match self.solid_state.take() {
            Some(s) if s.next > start && s.next <= index => (s.decoder, s.next),
            _ => (self.new_decoder(start)?, start),
        };
        for j in resume..index {
            let p = &self.entries[j];
            if !Self::touches_window(p) {
                continue;
            }
            if p.is_locked() {
                return Err(p.why_locked());
            }
            self.check_limits(p)?;
            let size = p.size;
            let mut skip = Sink::discard(size);
            decoder = self.one(decoder, j, &mut skip, j != start)?;
            if skip.written() != size {
                return Err(Error::Truncated);
            }
        }
        let decoder = self.one(decoder, index, sink, index != start)?;
        self.solid_state = Some(SolidState {
            decoder,
            next: index + 1,
        });
        Ok(())
    }

    fn one(
        &mut self,
        decoder: SolidDecoder,
        index: usize,
        sink: &mut Sink<'_>,
        solid: bool,
    ) -> Result<SolidDecoder> {
        let e = &self.entries[index];
        let size = e.size;
        let mut input = Packed::new(&mut self.volumes, &e.data.segments);
        match decoder {
            SolidDecoder::Rar4(decoder) => {
                if e.unpack_version < 29 {
                    return Err(Error::Unsupported(Unsupported::OldCompression(
                        e.unpack_version,
                    )));
                }
                Ok(SolidDecoder::Rar4(Box::new(
                    decoder.decode(&mut input, size, sink)?,
                )))
            }
            SolidDecoder::Rar5(mut decoder) => {
                if e.data.version != 0 {
                    return Err(Error::Unsupported(Unsupported::Rar5Version(e.data.version)));
                }
                decoder.decode_file(&mut input, size, e.data.window, solid, sink)?;
                Ok(SolidDecoder::Rar5(decoder))
            }
        }
    }

    /// Finds out whether the password is right where the archive does not say so itself: with the
    /// smallest file that needs nothing in front of it.
    ///
    /// # Errors
    ///
    /// [`Error::PasswordNeeded`], or [`Error::PasswordWrong`] when that file does not come out right.
    pub fn check_password(&mut self) -> Result<()> {
        let has_content = |e: &&Entry| e.is_file() && e.encrypted;
        let mut encrypted = self.entries.iter().filter(has_content);
        if let Some(first) = encrypted.clone().find(|e| e.is_locked()) {
            if encrypted.all(Entry::is_locked) {
                return Err(first.why_locked());
            }
        }
        let locked = |e: &Entry| e.is_file() && e.encrypted && !e.is_locked();
        let smallest = (0..self.entries.len())
            .filter(|&index| {
                let e = &self.entries[index];
                locked(e) && e.size > 0 && !(self.solid && e.solid && Self::touches_window(e))
            })
            .min_by_key(|&index| self.entries[index].packed_size);
        // In a solid stream that starts with an empty file, the first with content has to do.
        let first = || {
            (0..self.entries.len())
                .find(|&index| locked(&self.entries[index]) && self.entries[index].size > 0)
        };
        let Some(index) = smallest.or_else(first) else {
            return Ok(());
        };
        match self.test(index) {
            Err(
                Error::ChecksumMismatch
                | Error::Corrupt(_)
                | Error::Truncated
                | Error::Unsupported(_)
                | Error::Limit(_),
            ) => Err(Error::PasswordWrong),
            other => other,
        }
    }
}

fn read_some<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::Io(e)),
        }
    }
    Ok(n)
}

/// Joins the parts of split entries and drops nothing else.
fn merge(scans: Vec<VolumeScan>) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut pending: Option<Entry> = None;
    for scan in scans {
        for part in scan.parts {
            if part.split_before {
                let Some(mut e) = pending.take() else {
                    return Err(Error::Corrupt("file part without its beginning"));
                };
                if e.raw_name != part.entry.raw_name {
                    return Err(Error::Corrupt(
                        "mismatch of file parts split across multi-volume archive",
                    ));
                }
                let p = part.entry;
                e.data.segments.extend(p.data.segments);
                e.packed_size = e.packed_size.saturating_add(p.packed_size);
                e.last_volume = p.last_volume;
                e.checksum = p.checksum;
                e.data.seal = p.data.seal;
                e.size = p.size;
                if part.split_after {
                    pending = Some(e);
                } else {
                    entries.push(e);
                }
            } else {
                if let Some(e) = pending.take() {
                    // The file was announced to continue but did not: keep it listed; its data
                    // will fail to decode or to match its checksum.
                    entries.push(e);
                }
                if part.split_after {
                    pending = Some(part.entry);
                } else {
                    entries.push(part.entry);
                }
            }
        }
    }
    if let Some(e) = pending {
        entries.push(e);
    }
    Ok(entries)
}

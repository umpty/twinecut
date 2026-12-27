//! The compressions that wrap a whole stream, such as the gz in tar.gz.

use std::io::{self, BufRead, BufReader, Cursor, Read};

use ruzstd::decoding::StreamingDecoder;
use ruzstd::decoding::errors::{FrameDecoderError, FrameHeaderError, ReadFrameHeaderError};

use super::{Result, Session, bzip2, fault_error, fault_of, fill};
use crate::model::Fault;

/// Enough to recognise a tar and every compression.
pub(crate) const HEAD: usize = 512;
/// A stream is compressed once, sometimes twice. More is a trap.
const MAX_FILTERS: usize = 4;
const SKIPPABLE_ZSTD: std::ops::RangeInclusive<u32> = 0x184D_2A50..=0x184D_2A5F;

type Stream = Box<dyn Read>;

/// Looks at the first bytes of a stream and gives the whole stream back.
pub(crate) fn peek(mut input: Stream) -> Result<(Vec<u8>, Stream)> {
    let mut head = vec![0; HEAD];
    let filled = fill(&mut input, &mut head)?;
    head.truncate(filled);
    let whole = Cursor::new(head.clone()).chain(input);
    Ok((head, Box::new(whole)))
}

/// Takes off every compression around a stream, and names them from the outside in.
pub(crate) fn unwrap(
    mut input: Stream,
    head: &[u8],
    memory: u64,
) -> Result<(Stream, Vec<&'static str>)> {
    let mut names = Vec::new();
    let mut head = head.to_vec();
    while let Some(kind) = Kind::of(&head) {
        if names.len() == MAX_FILTERS {
            return Err(Fault::unsupported("it is compressed too many times").into());
        }
        names.push(kind.name());
        (head, input) = peek(kind.open(input, memory))?;
    }
    Ok((input, names))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Gzip,
    Bzip2,
    Xz,
    Lzma,
    Lzip,
    Zstd,
    Lz4,
    Compress,
}

impl Kind {
    fn of(head: &[u8]) -> Option<Self> {
        Some(match head {
            [0x1f, 0x8b, 8, ..] => Self::Gzip,
            [
                b'B',
                b'Z',
                b'h',
                b'1'..=b'9',
                0x31,
                0x41,
                0x59,
                0x26,
                0x53,
                0x59,
                ..,
            ]
            | [
                b'B',
                b'Z',
                b'h',
                b'1'..=b'9',
                0x17,
                0x72,
                0x45,
                0x38,
                0x50,
                0x90,
                ..,
            ] => Self::Bzip2,
            [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Self::Xz,
            [b'L', b'Z', b'I', b'P', 0 | 1, ..] => Self::Lzip,
            [0x28, 0xb5, 0x2f, 0xfd, ..] | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..] => Self::Zstd,
            [0x04, 0x22, 0x4d, 0x18, ..] => Self::Lz4,
            [0x1f, 0x9d, bits, ..] if (9..=16).contains(&(bits & 0x1f)) && bits & 0x60 == 0 => {
                Self::Compress
            }
            // It has no signature. These are the settings that every known program writes.
            [0x5d, 0, 0, d2, d3, s0, s1, s2, s3, s4, s5, s6, s7, 0, ..]
                if (u16::from_le_bytes([*d2, *d3])).is_power_of_two()
                    && matches!(
                        u64::from_le_bytes([*s0, *s1, *s2, *s3, *s4, *s5, *s6, *s7]),
                        u64::MAX | 0..=0xff_ffff_ffff
                    ) =>
            {
                Self::Lzma
            }
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Gzip => "gz",
            Self::Bzip2 => "bz2",
            Self::Xz => "xz",
            Self::Lzma => "lzma",
            Self::Lzip => "lz",
            Self::Zstd => "zst",
            Self::Lz4 => "lz4",
            Self::Compress => "Z",
        }
    }

    fn open(self, input: Stream, memory: u64) -> Stream {
        let input = BufReader::with_capacity(64 << 10, input);
        let kilobytes = u32::try_from(memory >> 10).unwrap_or(u32::MAX);
        match self {
            Self::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(input, true, kilobytes)),
            Self::Lzma => match lzma_rust2::LzmaReader::new_mem_limit(input, kilobytes, None) {
                Ok(reader) => Box::new(reader),
                Err(error) => Box::new(Broken(fault_of(error))),
            },
            Self::Compress => Box::new(Compress::new(input)),
            Self::Gzip | Self::Bzip2 | Self::Lzip | Self::Zstd | Self::Lz4 => Box::new(Members {
                kind: self,
                memory,
                state: State::Between(input),
                any: false,
            }),
        }
    }
}

/// A stream that could not even be started.
struct Broken(Fault);

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(fault_error(self.0.clone()))
    }
}

type Buffered = BufReader<Stream>;

enum State {
    Between(Buffered),
    Gzip(Box<flate2::bufread::GzDecoder<Buffered>>),
    Bzip2(bzip2::Decoder<Buffered>),
    Lzip(Box<lzma_rust2::LzipReader<Buffered>>),
    Zstd(Box<StreamingDecoder<Buffered, ruzstd::decoding::FrameDecoder>>),
    Lz4(Box<lz4_flex::frame::FrameDecoder<Buffered>>),
    End,
}

/// Decodes compressed streams that follow each other, which every one of these formats allows.
struct Members {
    kind: Kind,
    memory: u64,
    state: State,
    any: bool,
}

impl Members {
    /// Starts the next stream, or ends when there is none.
    fn next(&mut self, mut input: Buffered) -> io::Result<State> {
        let head = input.fill_buf()?;
        if head.is_empty() {
            return Ok(State::End);
        }
        if self.any && !self.starts(head) {
            // Tapes and some programs fill the end with zeros. Anything else does not belong there.
            return if all_zero(input)? {
                Ok(State::End)
            } else {
                Err(io::Error::other("there is something else behind its end"))
            };
        }
        self.any = true;
        Ok(match self.kind {
            Kind::Gzip => State::Gzip(Box::new(flate2::bufread::GzDecoder::new(input))),
            Kind::Bzip2 => State::Bzip2(bzip2::Decoder::new(input)),
            Kind::Lzip => State::Lzip(Box::new(lzma_rust2::LzipReader::new(input))),
            Kind::Lz4 => State::Lz4(Box::new(lz4_flex::frame::FrameDecoder::new(input))),
            _ => self.zstd(input)?,
        })
    }

    fn starts(&self, head: &[u8]) -> bool {
        match self.kind {
            Kind::Gzip => head.starts_with(&[0x1f, 0x8b]) || head == [0x1f],
            Kind::Bzip2 => head.starts_with(b"BZh"),
            Kind::Lzip => head.starts_with(b"LZIP"),
            Kind::Lz4 => head.starts_with(&[0x04, 0x22, 0x4d, 0x18]),
            _ => head[0] != 0,
        }
    }

    fn zstd(&self, mut input: Buffered) -> io::Result<State> {
        let mut magic = [0; 4];
        let peeked = input.fill_buf()?;
        if peeked.len() >= 4 {
            magic.copy_from_slice(&peeked[..4]);
        }
        if SKIPPABLE_ZSTD.contains(&u32::from_le_bytes(magic)) {
            let mut head = [0; 8];
            input.read_exact(&mut head)?;
            let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
            let skipped = io::copy(&mut input.by_ref().take(length.into()), &mut io::sink())?;
            if skipped != u64::from(length) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return Ok(State::Between(input));
        }
        match StreamingDecoder::new_with_max_window_size(input, self.memory) {
            Ok(decoder) => Ok(State::Zstd(Box::new(decoder))),
            Err(error) => Err(zstd_error(error)),
        }
    }
}

fn zstd_error(error: FrameDecoderError) -> io::Error {
    match error {
        FrameDecoderError::WindowSizeTooBig { .. } => fault_error(Fault::Memory),
        FrameDecoderError::DictNotProvided { .. } => fault_error(Fault::unsupported(
            "it needs a dictionary that is not in the archive",
        )),
        FrameDecoderError::ReadFrameHeaderError(
            ReadFrameHeaderError::MagicNumberReadError(error)
            | ReadFrameHeaderError::FrameDescriptorReadError(error)
            | ReadFrameHeaderError::WindowDescriptorReadError(error)
            | ReadFrameHeaderError::DictionaryIdReadError(error)
            | ReadFrameHeaderError::FrameContentSizeReadError(error),
        ) => error,
        FrameDecoderError::FrameHeaderError(FrameHeaderError::WindowTooBig { .. }) => {
            fault_error(Fault::Memory)
        }
        other => io::Error::other(other.to_string()),
    }
}

fn all_zero(mut input: impl BufRead) -> io::Result<bool> {
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Ok(true);
        }
        if buffer.iter().any(|byte| *byte != 0) {
            return Ok(false);
        }
        let length = buffer.len();
        input.consume(length);
    }
}

impl Read for Members {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let read = match &mut self.state {
                State::End => return Ok(0),
                State::Between(_) => 0,
                State::Gzip(decoder) => decoder.read(out)?,
                State::Bzip2(decoder) => decoder.read(out)?,
                State::Lzip(decoder) => decoder.read(out)?,
                State::Zstd(decoder) => decoder.read(out)?,
                State::Lz4(decoder) => decoder.read(out)?,
            };
            if read > 0 {
                return Ok(read);
            }
            let input = match std::mem::replace(&mut self.state, State::End) {
                State::Between(input) => input,
                State::Gzip(decoder) => decoder.into_inner(),
                State::Bzip2(decoder) => decoder.into_inner(),
                State::Lzip(decoder) => decoder.into_inner(),
                State::Lz4(decoder) => decoder.into_inner(),
                State::Zstd(decoder) => {
                    let told = decoder.decoder.get_checksum_from_data();
                    if told.is_some() && told != decoder.decoder.get_calculated_checksum() {
                        return Err(io::Error::other("its checksum does not match"));
                    }
                    decoder.into_inner()
                }
                State::End => return Ok(0),
            };
            self.state = self.next(input)?;
        }
    }
}

const FIRST_FREE: usize = 257;
const CLEAR: usize = 256;

/// Decodes the `.Z` files of the Unix program compress, a form of LZW.
struct Compress<R> {
    input: R,
    started: bool,
    blocks: bool,
    max_bits: u32,
    bits: u32,
    /// The bits read but not used, the lowest first.
    hold: u64,
    held: u32,
    /// Codes come in groups of eight, and a change of width starts a new group.
    in_group: u32,
    prefix: Vec<u16>,
    suffix: Vec<u8>,
    previous: Option<usize>,
    first: u8,
    pending: Vec<u8>,
}

impl<R: Read> Compress<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            started: false,
            blocks: false,
            max_bits: 9,
            bits: 9,
            hold: 0,
            held: 0,
            in_group: 0,
            prefix: Vec::new(),
            suffix: Vec::new(),
            previous: None,
            first: 0,
            pending: Vec::new(),
        }
    }

    fn start(&mut self) -> io::Result<()> {
        let mut head = [0; 3];
        self.input.read_exact(&mut head)?;
        self.blocks = head[2] & 0x80 != 0;
        self.max_bits = u32::from(head[2] & 0x1f).clamp(9, 16);
        self.reset();
        self.started = true;
        Ok(())
    }

    fn reset(&mut self) {
        let free = if self.blocks { FIRST_FREE } else { CLEAR };
        self.prefix.clear();
        self.prefix.resize(free, 0);
        self.suffix.clear();
        self.suffix.extend((0..=255_u8).chain([0]).take(free));
        self.previous = None;
    }

    /// The next code. `None` is the end.
    fn code(&mut self) -> io::Result<Option<usize>> {
        while self.held < self.bits {
            let mut byte = [0];
            if fill(&mut self.input, &mut byte)? == 0 {
                return Ok(None);
            }
            self.hold |= u64::from(byte[0]) << self.held;
            self.held += 8;
        }
        let code = self.hold & ((1 << self.bits) - 1);
        self.hold >>= self.bits;
        self.held -= self.bits;
        self.in_group = (self.in_group + 1) % 8;
        Ok(usize::try_from(code).ok())
    }

    fn change_width(&mut self, bits: u32) -> io::Result<()> {
        while self.in_group != 0 {
            if self.code()?.is_none() {
                break;
            }
        }
        self.bits = bits;
        Ok(())
    }

    fn step(&mut self) -> io::Result<bool> {
        if self.prefix.len() == 1 << self.bits && self.bits < self.max_bits {
            self.change_width(self.bits + 1)?;
        }
        let Some(code) = self.code()? else {
            return Ok(false);
        };
        if self.blocks && code == CLEAR {
            self.change_width(9)?;
            self.reset();
            return Ok(true);
        }
        let Some(previous) = self.previous else {
            let byte = u8::try_from(code).map_err(|_| damaged())?;
            self.first = byte;
            self.previous = Some(code);
            self.pending.push(byte);
            return Ok(true);
        };
        let known = code < self.prefix.len();
        if !known && code != self.prefix.len() {
            return Err(damaged());
        }
        let mut at = if known {
            code
        } else {
            self.pending.push(self.first);
            previous
        };
        while at > 255 {
            self.pending.push(self.suffix[at]);
            at = usize::from(self.prefix[at]);
        }
        self.first = self.suffix[at];
        self.pending.push(self.first);
        if self.prefix.len() < 1 << self.max_bits {
            self.prefix
                .push(u16::try_from(previous).map_err(|_| damaged())?);
            self.suffix.push(self.first);
        }
        self.previous = Some(code);
        self.pending.reverse();
        Ok(true)
    }
}

fn damaged() -> io::Error {
    io::Error::other("its compressed data is wrong")
}

impl<R: Read> Read for Compress<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if !self.started {
            self.start()?;
        }
        while self.pending.is_empty() {
            if !self.step()? {
                return Ok(0);
            }
        }
        let count = self.pending.len().min(out.len());
        out[..count].copy_from_slice(&self.pending[..count]);
        self.pending.drain(..count);
        Ok(count)
    }
}

/// Reads a stream to its end, so that every checksum in it is compared.
pub(crate) fn drain(session: &Session, mut input: impl Read) -> Result<()> {
    if !session.listing() {
        io::copy(&mut input, &mut io::sink())?;
    }
    Ok(())
}

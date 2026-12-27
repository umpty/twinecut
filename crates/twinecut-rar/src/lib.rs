//! Reads RAR archives in safe Rust with no dependencies beyond the standard library: RAR 1.5 to
//! 4.x (stored, LZSS with Huffman tables, PPMd variant H, the standard filters) and RAR 5 (stored,
//! LZSS, its filters, CRC32 and BLAKE2sp checksums), single files, multi-volume sets and
//! self-extracting archives. It is a port of libarchive's RAR readers.
//!
//! This copy, for twinecut, also reads files and headers with a password and RAR 4 solid streams.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
// The decoders keep libarchive's names and index their tables as libarchive does, so a port can be
// read beside its source.
#![allow(clippy::needless_range_loop)]

mod archive;
mod bits;
mod blake2sp;
mod crc32;
mod crypt;
mod entry;
mod limits;
mod packed;
mod ppmd7;
mod rar4;
mod rar5;
mod sfx;
mod time;

pub use archive::{Archive, Format};
pub use entry::{Checksum, Entry, EntryKind, HostOs, Method, NameEncoding};
pub use limits::Limits;
pub use time::DateTime;

use std::fmt;
use std::io;

/// What can go wrong reading a RAR archive.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// It is encrypted and no password was given.
    PasswordNeeded,
    /// The password does not fit.
    PasswordWrong,
    /// Reading or seeking the archive failed.
    Io(io::Error),
    /// Writing the extracted data failed.
    Output(io::Error),
    /// No RAR signature at the start of the source, nor after an executable stub within the
    /// search limit.
    NotRar,
    /// The archive is damaged or is not valid RAR data.
    Corrupt(&'static str),
    /// The archive ends before the data it describes.
    Truncated,
    /// The extracted data does not match the checksum stored in the archive.
    ChecksumMismatch,
    /// A valid RAR feature this crate does not read.
    Unsupported(Unsupported),
    /// A limit set in [`Limits`] would be exceeded.
    Limit(LimitKind),
    /// The archive continues in a volume the volume callback did not supply.
    MissingVolume(u32),
    /// A volume belongs to another set, or volumes are out of order.
    WrongVolume {
        /// The volume number expected (0 for the first volume).
        expected: u32,
        /// The volume number found.
        found: u32,
    },
    /// The source is a later volume of a set, not the first one.
    NotFirstVolume,
    /// The entry index is out of range.
    NoSuchEntry(usize),
    /// The entry is a directory or a link and has no data to extract.
    NotAFile,
}

/// RAR features this crate recognises but does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unsupported {
    /// The entry's data is encrypted.
    EncryptedData,
    /// The archive's headers are encrypted: not even the file names can be read.
    EncryptedHeaders,
    /// A RAR 4 entry compressed by RAR 1.5 or 2.x (the value is the unpack version).
    OldCompression(u8),
    /// A RAR 4 compression method byte other than the six known ones.
    Method(u8),
    /// A RAR 5 compression algorithm version other than 0 (version 1 is RAR 7's).
    Rar5Version(u8),
    /// A RAR 5 dictionary larger than 4 GiB.
    Dictionary,
    /// A RAR 4 filter program that is not one of the standard filters.
    VmProgram,
    /// A RAR 5 filter type other than delta, x86 or ARM.
    Filter(u8),
    /// A RAR 5 file whose unpacked size is unknown.
    UnknownSize,
    /// A RAR 5 hash type other than BLAKE2sp.
    HashType,
    /// A RAR 4 entry whose host operating system is unknown.
    HostOs(u8),
    /// A RAR 5 entry whose host operating system is unknown.
    Rar5HostOs,
    /// A RAR 5 main header extra record other than the locator.
    MainExtra,
}

/// Which limit of [`Limits`] an archive would exceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LimitKind {
    /// `max_memory`: decoder memory (dictionary, PPMd model, filter buffers).
    Memory,
    /// `max_entry_size`: one entry's unpacked size.
    EntrySize,
    /// `max_total_size`: bytes written by all extractions together.
    TotalSize,
    /// `max_ratio`: unpacked size divided by packed size.
    Ratio,
    /// `max_entries`: entries in the archive.
    Entries,
    /// `max_volumes`: volumes in the set.
    Volumes,
    /// `sfx_search`: how far to look for the archive after an executable stub.
    SfxSearch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "archive I/O error: {e}"),
            Self::Output(e) => write!(f, "output I/O error: {e}"),
            Self::NotRar => write!(f, "not a RAR archive"),
            Self::Corrupt(what) => write!(f, "damaged RAR archive: {what}"),
            Self::Truncated => write!(f, "the RAR archive ends early"),
            Self::ChecksumMismatch => write!(f, "checksum mismatch in extracted data"),
            Self::Unsupported(what) => write!(f, "unsupported RAR feature: {what}"),
            Self::Limit(what) => write!(f, "limit exceeded: {what}"),
            Self::MissingVolume(n) => write!(f, "volume {} of the set is missing", n + 1),
            Self::WrongVolume { expected, found } => write!(
                f,
                "wrong volume: expected volume {}, found volume {}",
                expected + 1,
                found + 1
            ),
            Self::NotFirstVolume => write!(f, "this is not the first volume of the set"),
            Self::NoSuchEntry(i) => write!(f, "no entry {i} in the archive"),
            Self::NotAFile => write!(f, "the entry is not a file"),
            Self::PasswordNeeded => write!(f, "a password is needed"),
            Self::PasswordWrong => write!(f, "the password is wrong"),
        }
    }
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EncryptedData => write!(f, "encrypted data"),
            Self::EncryptedHeaders => write!(f, "encrypted headers"),
            Self::OldCompression(v) => write!(f, "RAR {}.{} compression", v / 10, v % 10),
            Self::Method(m) => write!(f, "compression method 0x{m:02x}"),
            Self::Rar5Version(v) => write!(f, "RAR 5 compression version {v}"),
            Self::Dictionary => write!(f, "dictionary larger than 4 GiB"),
            Self::VmProgram => write!(f, "RAR 4 filter program that is not a standard filter"),
            Self::Filter(t) => write!(f, "RAR 5 filter type {t}"),
            Self::UnknownSize => write!(f, "file of unknown size"),
            Self::HashType => write!(f, "hash type other than BLAKE2sp"),
            Self::HostOs(h) => write!(f, "host operating system {h}"),
            Self::Rar5HostOs => write!(f, "RAR 5 host operating system"),
            Self::MainExtra => write!(f, "main header extra record"),
        }
    }
}

impl fmt::Display for LimitKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Memory => "decoder memory (max_memory)",
            Self::EntrySize => "entry size (max_entry_size)",
            Self::TotalSize => "total extracted size (max_total_size)",
            Self::Ratio => "compression ratio (max_ratio)",
            Self::Entries => "number of entries (max_entries)",
            Self::Volumes => "number of volumes (max_volumes)",
            Self::SfxSearch => "self-extractor search (sfx_search)",
        })
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) | Self::Output(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Self::Truncated
        } else {
            Self::Io(e)
        }
    }
}

/// Convenience alias for results returned by this crate.
pub type Result<T> = std::result::Result<T, Error>;

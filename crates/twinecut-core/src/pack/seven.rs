//! Writes a 7z: one block with everything in it, compressed with LZMA2.

use std::fs::File;
use std::io;
use std::num::NonZero;

use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, NtTime, Password, SourceReader};

use super::{Content, Entry, Error, Kind, Meter};

const LEVEL: u32 = 6;
/// More would take more memory than most computers have to spare: each takes 400 MB.
const MOST_THREADS: usize = 3;
/// As much as 7-Zip takes. A smaller one makes archives of many alike files half as large again.
const DICTIONARY: u64 = 32 << 20;
const CHUNK: u64 = 64 << 20;
/// A guess at the password costs `2^19` rounds, as in 7-Zip.
const ROUNDS: u8 = 19;
const UNIX: u32 = 0x8000;
const IS_FOLDER: u32 = 0x10;
const IS_FILE: u32 = 0x20;
/// From 1601, where Windows starts to count, to 1970.
const EPOCH: i64 = 11_644_473_600;

fn attributes(entry: &Entry) -> u32 {
    let (kind, windows) = match entry.kind {
        Kind::File => (0o100_000, IS_FILE),
        Kind::Folder => (0o040_000, IS_FOLDER),
        Kind::Link => (0o120_000, IS_FILE),
    };
    (kind | u32::from(entry.mode)) << 16 | UNIX | windows
}

fn header(entry: &Entry) -> Result<ArchiveEntry, Error> {
    let name = str::from_utf8(&entry.name)
        .map_err(|_| Error::Name(String::from_utf8_lossy(&entry.name).into_owned()))?;
    let mut header = if entry.kind == Kind::Folder {
        ArchiveEntry::new_directory(name)
    } else {
        ArchiveEntry::new_file(name)
    };
    header.has_stream = has_content(entry);
    header.has_windows_attributes = true;
    header.windows_attributes = attributes(entry);
    let (seconds, nanoseconds) = entry.modified;
    if let Ok(seconds) = u64::try_from(seconds + EPOCH) {
        header.has_last_modified_date = true;
        header.last_modified_date =
            NtTime::new(seconds * 10_000_000 + u64::from(nanoseconds / 100));
    }
    Ok(header)
}

fn has_content(entry: &Entry) -> bool {
    entry.kind == Kind::Link || entry.kind == Kind::File && entry.size > 0
}

/// Files of one kind lie next to each other, where the compression finds what they share.
fn ending(entry: &Entry) -> Vec<u8> {
    if !has_content(entry) {
        return Vec::new();
    }
    let name = entry.name.rsplit(|byte| *byte == b'/').next();
    let mut parts = name.unwrap_or_default().rsplitn(2, |byte| *byte == b'.');
    let ending = parts.next().filter(|_| parts.next().is_some());
    ending.unwrap_or_default().to_ascii_lowercase()
}

fn failed(error: sevenz_rust2::Error) -> io::Error {
    match error {
        sevenz_rust2::Error::Io(error, _) => error,
        other => io::Error::other(other.to_string()),
    }
}

pub(super) fn write<'a>(
    file: File,
    entries: &'a [Entry],
    password: Option<&str>,
    meter: &Meter<'a>,
) -> io::Result<File> {
    let mut writer = ArchiveWriter::new(file).map_err(failed)?;
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    let threads = u32::try_from(threads.min(MOST_THREADS)).unwrap_or(1);
    let mut compression = Lzma2Options::from_level_mt(LEVEL, threads, CHUNK);
    let size = entries.iter().map(|entry| entry.size).sum::<u64>();
    let dictionary = size.clamp(1 << 20, DICTIONARY);
    compression.set_dictionary_size(u32::try_from(dictionary).unwrap_or(u32::MAX));
    let mut methods = vec![compression.into()];
    if let Some(password) = password {
        let mut cipher = AesEncoderOptions::new(Password::new(password));
        cipher.num_cycles_power = ROUNDS;
        methods.insert(0, cipher.into());
    }
    writer.set_content_methods(methods);
    let mut headers = Vec::new();
    let mut contents = Vec::new();
    let mut entries: Vec<&Entry> = entries.iter().collect();
    entries.sort_by_key(|entry| (has_content(entry), ending(entry)));
    for entry in entries {
        let header = header(entry).map_err(|error| meter.trouble(error))?;
        if has_content(entry) {
            headers.push(header);
            contents.push(SourceReader::new(Content::new(entry, meter)));
        } else {
            if entry.kind == Kind::File {
                meter.file();
            }
            writer
                .push_archive_entry::<io::Empty>(header, None)
                .map_err(failed)?;
        }
    }
    if !headers.is_empty() {
        writer
            .push_archive_entries(headers, contents)
            .map_err(failed)?;
    }
    writer.finish()
}

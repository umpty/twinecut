//! Zip archives.

mod cipher;
mod directory;

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use directory::{Cipher, File};

use super::{Input, Result, Session, apple, fault_error};
use crate::model::{Fault, Item, Kind, RawName};

const MAX_LINK: u64 = 64 << 10;

/// Whether this is a zip. One with a program in front of it is recognised by its end.
pub(crate) fn is_zip(input: &mut Input) -> io::Result<bool> {
    let head = input.at(0, 4)?;
    Ok(match head.as_slice() {
        [b'P', b'K', 3, 4] | [b'P', b'K', 5, 6] | [b'P', b'K', 7, 8] | [b'P', b'K', b'0', b'0'] => {
            true
        }
        [b'M', b'Z', ..] | [0x7f, b'E', b'L', b'F'] | [b'#', b'!', ..] => {
            directory::has_end(input)?
        }
        _ => false,
    })
}

pub(crate) fn read(session: &Session, mut input: Input) -> Result<()> {
    session.about("zip", false)?;
    let directory = directory::read(&mut input)?;
    if directory.surplus > 0 {
        session.note(format!(
            "there are {} bytes behind the end of the archive",
            directory.surplus
        ))?;
    }
    let mut files = directory.files;
    files.sort_by_key(|file| (file.start, file.index));
    // Files that share their bytes are how a small zip becomes petabytes.
    let shared = files.windows(2).any(|pair| {
        let end = (pair[0].start)
            .saturating_add(directory::LOCAL_LENGTH as u64)
            .saturating_add(pair[0].stored);
        end > pair[1].start
    });
    if shared {
        return Err(Fault::damaged("files in it share the same bytes, as in a zip bomb").into());
    }
    if session.listing() {
        files.sort_by_key(|file| file.index);
    } else {
        check_password(session, &mut input, &files)?;
    }
    for file in files {
        if session.wants(file.index) {
            one(session, &mut input, &file)?;
        }
    }
    Ok(())
}

/// Finds out before the first file is told whether the password is there and right.
fn check_password(session: &Session, input: &mut Input, files: &[File]) -> Result<()> {
    let first = files.iter().find(|file| {
        session.wants(file.index)
            && file.stored > 0
            && matches!(file.cipher, Cipher::Old(_) | Cipher::Aes(_))
    });
    match first.map(|file| decrypted(session, input, file)) {
        Some(Err(fault @ (Fault::PasswordNeeded | Fault::PasswordWrong))) => Err(fault.into()),
        // Any other fault belongs to the file and is told with it.
        _ => Ok(()),
    }
}

fn one(session: &Session, input: &mut Input, file: &File) -> Result<()> {
    let mut item = Item {
        size: (file.kind == Kind::File).then_some(file.size),
        modified: file.modified,
        mode: file.mode,
        windows: file.windows,
        encrypted: file.cipher != Cipher::None,
        ..Item::new(file.index, file.name.clone(), file.kind.clone())
    };
    match &file.kind {
        Kind::Link(_) => {
            let mut target = Vec::new();
            let result = open(session, input, file).and_then(|content| {
                let read = content.take(MAX_LINK).read_to_end(&mut target);
                read.map(drop).map_err(super::fault_of)
            });
            item.kind = Kind::Link(RawName {
                bytes: target,
                ..file.name
            });
            match result {
                Ok(()) => session.item(item),
                Err(fault) => session.unreadable(item, fault),
            }
        }
        Kind::File if session.listing() => session.item(apple::listed(item)),
        Kind::Folder if apple::is_holder(&item) => Ok(()),
        Kind::File => match open(session, input, file) {
            Ok(mut content) => apple::file(session, item, &mut content).map(drop),
            Err(fault) => session.unreadable(item, fault),
        },
        _ => session.item(item),
    }
}

/// The stored bytes of a file without their encryption.
fn decrypted<'a>(
    session: &Session,
    input: &'a mut Input,
    file: &File,
) -> std::result::Result<Box<dyn Read + 'a>, Fault> {
    let start = directory::content(input, file).map_err(super::fault_of)?;
    input
        .seek(SeekFrom::Start(start))
        .map_err(super::fault_of)?;
    let stored = Whole {
        input: input.take(file.stored),
    };
    let password = || {
        let password = session.password.as_deref();
        password.map(str::as_bytes).ok_or(Fault::PasswordNeeded)
    };
    match file.cipher {
        Cipher::None => Ok(Box::new(stored)),
        Cipher::Old(check) => match cipher::Old::new(stored, password()?, check) {
            Ok(Some(open)) => Ok(Box::new(open)),
            Ok(None) => Err(Fault::PasswordWrong),
            Err(error) => Err(super::fault_of(error)),
        },
        Cipher::Aes(strength) => {
            match cipher::Aes::new(stored, file.stored, strength, password()?) {
                Ok(Some(open)) => Ok(Box::new(open)),
                Ok(None) => Err(Fault::PasswordWrong),
                Err(error) => Err(super::fault_of(error)),
            }
        }
        Cipher::Unknown => Err(Fault::unsupported(
            "it is encrypted in a way that twinecut does not know",
        )),
    }
}

/// Content that has to be there up to its last byte.
struct Whole<R> {
    input: io::Take<R>,
}

impl<R: Read> Read for Whole<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let read = self.input.read(out)?;
        if read == 0 && self.input.limit() > 0 && !out.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(read)
    }
}

fn open<'a>(
    session: &Session,
    input: &'a mut Input,
    file: &File,
) -> std::result::Result<Box<dyn Read + 'a>, Fault> {
    let stored = BufReader::with_capacity(64 << 10, decrypted(session, input, file)?);
    let content = unpacked(stored, file, session.memory).map_err(super::fault_of)?;
    Ok(Box::new(Checked {
        content,
        left: file.size,
        crc: file.crc,
        hasher: crc32fast::Hasher::new(),
        guess: matches!(file.cipher, Cipher::Old(_)),
    }))
}

fn unpacked<'a>(
    mut stored: BufReader<Box<dyn Read + 'a>>,
    file: &File,
    memory: u64,
) -> io::Result<Box<dyn Read + 'a>> {
    let kilobytes = u32::try_from(memory >> 10).unwrap_or(u32::MAX);
    let within = |needed: u32| {
        if needed > kilobytes {
            Err(fault_error(Fault::Memory))
        } else {
            Ok(())
        }
    };
    Ok(match file.method {
        0 => Box::new(stored),
        8 => Box::new(flate2::bufread::DeflateDecoder::new(stored)),
        9 => Box::new(deflate64::Deflate64Decoder::with_buffer(stored)),
        12 => Box::new(crate::read::bzip2::Decoder::new(stored)),
        14 => {
            let mut head = [0; 9];
            stored.read_exact(&mut head)?;
            let dictionary = u32::from_le_bytes([head[5], head[6], head[7], head[8]]);
            within(lzma_rust2::lzma_get_memory_usage_by_props(
                dictionary, head[4],
            )?)?;
            Box::new(lzma_rust2::LzmaReader::new_with_props(
                stored, file.size, head[4], dictionary, None,
            )?)
        }
        20 | 93 => {
            match ruzstd::decoding::StreamingDecoder::new_with_max_window_size(stored, memory) {
                Ok(decoder) => Box::new(decoder),
                Err(error) => return Err(io::Error::other(error.to_string())),
            }
        }
        95 => Box::new(lzma_rust2::XzReader::new_mem_limit(stored, true, kilobytes)),
        98 => {
            let mut head = [0; 2];
            stored.read_exact(&mut head)?;
            let settings = u32::from(u16::from_le_bytes(head));
            let (order, megabytes) = ((settings & 15) + 1, (settings >> 4 & 0xff) + 1);
            within(megabytes << 10)?;
            let decoder = ppmd_rust::Ppmd8Decoder::new(
                stored,
                order,
                megabytes << 20,
                (settings >> 12).into(),
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
            Box::new(decoder)
        }
        other => {
            let name = match other {
                1 => "shrink",
                2..=5 => "reduce",
                6 => "implode",
                94 => "MP3",
                96 => "JPEG",
                97 => "WavPack",
                _ => "an unknown method",
            };
            return Err(fault_error(Fault::unsupported(format!(
                "it is compressed with {name}, which twinecut does not read"
            ))));
        }
    })
}

/// Compares the size and the checksum with what the list says.
struct Checked<'a> {
    content: Box<dyn Read + 'a>,
    left: u64,
    crc: Option<u32>,
    hasher: crc32fast::Hasher,
    /// Whether a wrong password could have come this far.
    guess: bool,
}

impl Checked<'_> {
    fn wrong(&self, what: &str) -> io::Error {
        io::Error::other(if self.guess {
            format!("{what}, or the password is wrong")
        } else {
            what.to_owned()
        })
    }
}

impl Read for Checked<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            // One more read gives decoders and seals the chance to say that something is wrong.
            if self.content.read(&mut [0])? > 0 {
                return Err(self.wrong("it is larger than it says"));
            }
            let crc = std::mem::take(&mut self.hasher).finalize();
            return match self.crc.take() {
                Some(told) if told != crc => Err(self.wrong("its checksum does not match")),
                _ => Ok(0),
            };
        }
        let most = usize::try_from(self.left)
            .unwrap_or(usize::MAX)
            .min(out.len());
        let read = self.content.read(&mut out[..most]).map_err(|error| {
            if self.guess && error.get_ref().is_none_or(|inner| !inner.is::<Fault>()) {
                self.wrong("its compressed data is wrong")
            } else {
                error
            }
        })?;
        if read == 0 {
            return Err(self.wrong("it is smaller than it says"));
        }
        self.left -= read as u64;
        self.hasher.update(&out[..read]);
        Ok(read)
    }
}

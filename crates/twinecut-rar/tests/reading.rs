//! The test archives of libarchive, many of which are broken on purpose. The other archives that this
//! reader is tested with are those of twinecut itself.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use twinecut_rar::{Archive, Error, Limits, Unsupported};

type Opened = Archive<Cursor<Vec<u8>>>;

fn open(bytes: Vec<u8>, password: Option<&str>) -> Result<Opened, Error> {
    let password = password.map(str::to_owned);
    Archive::with_volumes(
        Cursor::new(bytes),
        |_| Ok(None),
        Limits::default(),
        password,
    )
}

/// The files that come out right, and what is wrong with the first that does not.
fn read(bytes: Vec<u8>, password: Option<&str>) -> (usize, Option<Error>) {
    let mut archive = match open(bytes, password) {
        Ok(archive) => archive,
        Err(error) => return (0, Some(error)),
    };
    let mut good = 0;
    for index in 0..archive.entries().len() {
        if !archive.entries()[index].is_file() {
            continue;
        }
        match archive.extract(index, &mut std::io::sink()) {
            Ok(size) => {
                assert_eq!(size, archive.entries()[index].size);
                good += 1;
            }
            Err(error) => return (good, Some(error)),
        }
    }
    (good, None)
}

fn archives() -> BTreeMap<String, Vec<u8>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/archives");
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            let name = name.strip_suffix(".rar")?;
            let name = name.trim_start_matches("test_read_format_").to_owned();
            Some((name, std::fs::read(entry.path()).unwrap()))
        })
        .collect()
}

#[test]
fn what_is_whole_is_whole_and_the_rest_is_not() {
    let mut told = Vec::new();
    for (name, bytes) in archives() {
        let password = name.contains("encrypt").then_some("password");
        let (good, error) = read(bytes, password);
        let end = error.map_or_else(|| "whole".to_owned(), |error| error.to_string());
        told.push(format!("{name}: {good} {end}"));
    }
    let expected = include_str!("expected.txt");
    let told = told.join("\n") + "\n";
    if told != expected {
        let new = Path::new(env!("CARGO_TARGET_TMPDIR")).join("expected.txt");
        std::fs::write(&new, &told).unwrap();
        for (now, before) in told.lines().zip(expected.lines()) {
            assert_eq!(now, before, "see {}", new.display());
        }
        panic!("see {}", new.display());
    }
}

/// Nothing may panic, whatever changes, and the time stays short.
#[test]
fn no_change_makes_it_fall_over() {
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |below: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        usize::try_from(random % below as u64).unwrap()
    };
    for (name, bytes) in archives() {
        if name.contains("encrypt") {
            continue;
        }
        for _ in 0..60 {
            let mut changed = bytes.clone();
            for _ in 0..=next(3) {
                let at = next(changed.len());
                changed[at] = u8::try_from(next(256)).unwrap();
            }
            changed.truncate(changed.len() - next(changed.len()) / 4);
            drop(read(changed, None));
        }
    }
}

#[test]
fn an_archive_behind_a_program_is_found() {
    let whole = archives().remove("rar5_compressed").unwrap();
    for start in [&b"MZ"[..], b"\x7fELF"] {
        let mut program = start.to_vec();
        program.resize(4992, 0x90);
        program.extend(&whole);
        assert!(matches!(read(program, None), (1, None)));
        let mut nothing = start.to_vec();
        nothing.resize(4992, 0x90);
        assert!(matches!(read(nothing, None).1, Some(Error::NotRar)));
    }
}

#[test]
fn limits_hold() {
    let whole = archives().remove("rar5_compressed").unwrap();
    for change in [
        |limits: &mut Limits| limits.max_entry_size = 10,
        |limits: &mut Limits| limits.max_total_size = 10,
        |limits: &mut Limits| limits.max_memory = 10,
        |limits: &mut Limits| limits.max_entries = 0,
        |limits: &mut Limits| {
            limits.max_ratio = 0;
            limits.ratio_floor = 0;
        },
    ] {
        let mut limits = Limits::default();
        change(&mut limits);
        let opened = Archive::with_volumes(Cursor::new(whole.clone()), |_| Ok(None), limits, None);
        let result = opened.and_then(|mut archive| archive.extract(0, &mut std::io::sink()));
        let error = result.unwrap_err();
        assert!(matches!(error, Error::Limit(_)), "{error}");
        assert!(error.to_string().starts_with("limit exceeded: "));
    }
}

#[test]
fn every_error_has_words() {
    use std::error::Error as _;
    let broken = || std::io::Error::other("broken");
    assert!(Error::Output(broken()).source().is_some());
    assert!(Error::NotRar.source().is_none());
    for error in [
        Error::Io(broken()),
        Error::Output(broken()),
        Error::NotRar,
        Error::Truncated,
        Error::ChecksumMismatch,
        Error::MissingVolume(1),
        Error::NotFirstVolume,
        Error::NoSuchEntry(1),
        Error::NotAFile,
        Error::PasswordNeeded,
        Error::PasswordWrong,
        Error::WrongVolume {
            expected: 1,
            found: 2,
        },
        Error::Unsupported(Unsupported::OldCompression(20)),
        Error::Unsupported(Unsupported::Method(9)),
        Error::Unsupported(Unsupported::Rar5Version(1)),
        Error::Unsupported(Unsupported::UnknownSize),
    ] {
        assert_ne!(error.to_string(), "");
    }
}

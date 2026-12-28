//! Finds the files that together are one archive.

use std::io;
use std::path::{Path, PathBuf};

use crate::model::Joint;

/// An archive on disk: all of its parts in order, and what to call the thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parts {
    pub files: Vec<PathBuf>,
    pub joint: Joint,
    /// The name without the endings of an archive.
    pub stem: String,
}

const MOST: u32 = 100_000;

/// Endings that say how something is packed, not what it is.
const ENDINGS: [&str; 34] = [
    "zip", "zipx", "rar", "7z", "tar", "iso", "gz", "bz2", "xz", "zst", "lz4", "lz", "lzma", "z",
    "tgz", "tbz", "tbz2", "txz", "tzst", "tlz", "taz", "cbz", "cbr", "cb7", "cbt", "exe", "jar",
    "war", "apk", "epub", "whl", "sfx", "run", "udf",
];

/// Endings of what many people do not know to be an archive, and would rather pack.
const OF_PROGRAMS: [&str; 9] = [
    "exe", "jar", "war", "apk", "epub", "whl", "sfx", "run", "udf",
];

/// Whether the name says that a file is an archive or a part of one.
pub fn looks_like_archive(name: &str) -> bool {
    let ending = name
        .rsplit_once('.')
        .map(|(_, ending)| ending.to_ascii_lowercase());
    let Some(ending) = ending else { return false };
    if OF_PROGRAMS.contains(&ending.as_str()) {
        return false;
    }
    ENDINGS.contains(&ending.as_str()) || Numbers::of(name, &|_| true).is_some()
}

/// How the parts of an archive are numbered.
enum Numbers {
    /// `a.zip.001`, `a.7z.002`
    Cut { base: String, width: usize },
    /// `a.part01.rar`
    Part {
        base: String,
        width: usize,
        ending: String,
    },
    /// `a.rar`, `a.r00`, `a.r01`
    OldRar { base: String, ending: String },
    /// `a.z01`, `a.z02`, `a.zip`
    Zip { base: String, ending: String },
}

fn number(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

impl Numbers {
    fn of(name: &str, exists: &impl Fn(&str) -> bool) -> Option<Self> {
        let (base, ending) = name.rsplit_once('.')?;
        let small = ending.to_ascii_lowercase();
        if ending.len() >= 3 && number(ending).is_some() {
            return Some(Self::Cut {
                base: base.to_owned(),
                width: ending.len(),
            });
        }
        if matches!(small.as_str(), "rar" | "exe")
            && let Some((stem, part)) = base.rsplit_once('.')
            && let Some((word, digits)) = part.split_at_checked(4)
            && word.eq_ignore_ascii_case("part")
            && number(digits).is_some()
        {
            return Some(Self::Part {
                base: format!("{stem}.{word}"),
                width: digits.len(),
                ending: ending.to_owned(),
            });
        }
        let numbered = |letter: char| {
            small
                .strip_prefix(letter)
                .is_some_and(|digits| digits.len() == 2 && number(digits).is_some())
        };
        // The number goes with the case of the letter: A.RAR and A.R00.
        let same_case = |letter: &str| {
            if ending.starts_with(|first: char| first.is_ascii_uppercase()) {
                letter.to_uppercase()
            } else {
                letter.to_owned()
            }
        };
        let old_rar = || Self::OldRar {
            base: base.to_owned(),
            ending: same_case("rar"),
        };
        let zip = || Self::Zip {
            base: base.to_owned(),
            ending: same_case("zip"),
        };
        if numbered('r') && exists(&format!("{base}.{}", same_case("rar"))) {
            return Some(old_rar());
        }
        if numbered('z') {
            return Some(zip());
        }
        if small == "rar" && exists(&format!("{base}.{}", same_case("r00"))) {
            return Some(old_rar());
        }
        if small == "zip" && exists(&format!("{base}.{}", same_case("z01"))) {
            return Some(zip());
        }
        None
    }

    /// The names of all parts, up to the first that is not there.
    fn names(&self, exists: &impl Fn(&str) -> bool) -> Vec<String> {
        let until_missing = |first: u32, name: &dyn Fn(u32) -> String| -> Vec<String> {
            (first..MOST)
                .map(name)
                .take_while(|name| exists(name))
                .collect()
        };
        match self {
            Self::Cut { base, width } => {
                let name = |number: u32| format!("{base}.{number:0width$}");
                let first = u32::from(!exists(&name(0)));
                until_missing(first, &name)
            }
            Self::Part {
                base,
                width,
                ending,
            } => {
                let mut names =
                    until_missing(1, &|number| format!("{base}{number:0width$}.{ending}"));
                // The first of a self extracting set is a program.
                if names.is_empty() || ending.eq_ignore_ascii_case("exe") {
                    let first = format!("{base}{:0width$}.exe", 1);
                    let rest = (2..MOST)
                        .map(|number| format!("{base}{number:0width$}.rar"))
                        .take_while(|name| exists(name));
                    if exists(&first) {
                        names = std::iter::once(first).chain(rest).collect();
                    }
                }
                names
            }
            Self::OldRar { base, ending } => {
                let capital = ending.starts_with('R');
                let letters = if capital { 'R'..='Z' } else { 'r'..='z' };
                let rest = letters
                    .flat_map(|letter| (0..100).map(move |number| (letter, number)))
                    .map(|(letter, number)| format!("{base}.{letter}{number:02}"))
                    .take_while(|name| exists(name));
                std::iter::once(format!("{base}.{ending}"))
                    .chain(rest)
                    .collect()
            }
            Self::Zip { base, ending } => {
                let letter = ending.chars().next().unwrap_or('z');
                let mut names = until_missing(1, &|number| format!("{base}.{letter}{number:02}"));
                names.push(format!("{base}.{ending}"));
                names
            }
        }
    }

    fn base(&self) -> &str {
        match self {
            Self::Cut { base, .. } | Self::OldRar { base, .. } | Self::Zip { base, .. } => base,
            Self::Part { base, .. } => base.rsplit_once('.').map_or(base, |(stem, _)| stem),
        }
    }

    fn joint(&self) -> Joint {
        match self {
            Self::Cut { .. } | Self::Zip { .. } => Joint::Cut,
            Self::Part { .. } | Self::OldRar { .. } => Joint::Volumes,
        }
    }
}

fn without_endings(name: &str) -> &str {
    let mut stem = name;
    while let Some((shorter, ending)) = stem.rsplit_once('.') {
        if shorter.is_empty() || !ENDINGS.contains(&ending.to_ascii_lowercase().as_str()) {
            break;
        }
        stem = shorter;
    }
    stem
}

/// What to call the folder for an archive.
fn stem(name: &str) -> String {
    let mut stem = without_endings(name);
    if stem == name {
        // Something has to differ, or the folder could not stand next to the archive.
        stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        if stem.is_empty() {
            stem = name;
        }
    }
    stem.to_owned()
}
/// Whether two names point to the same file.
fn same(one: &Path, other: &Path) -> bool {
    one.canonicalize()
        .is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

/// Finds all parts of the archive that `file` is, or is a part of.
pub fn find(file: &Path) -> io::Result<Parts> {
    let kind = file.metadata()?;
    if kind.is_dir() {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    let alone = |name: &str| Parts {
        files: vec![file.to_owned()],
        joint: Joint::Cut,
        stem: stem(name),
    };
    let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        return Ok(alone(&name));
    };
    let exists = |name: &str| file.with_file_name(name).is_file();
    let Some(numbers) = Numbers::of(name, &exists) else {
        return Ok(alone(name));
    };
    let files: Vec<PathBuf> = numbers
        .names(&exists)
        .iter()
        .map(|name| file.with_file_name(name))
        .collect();
    // A name that only looks like a part, or a part behind a gap.
    if !files.iter().any(|part| same(part, file)) {
        return match numbers {
            Numbers::Cut { .. } if number_of(name) != Some(1) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("a part in front of {name} is missing"),
            )),
            Numbers::Part { .. } | Numbers::OldRar { .. } | Numbers::Zip { .. } => {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("a part in front of {name} is missing"),
                ))
            }
            Numbers::Cut { .. } => Ok(alone(name)),
        };
    }
    if let Some(missing) = files.iter().find(|part| !part.is_file()) {
        let name = missing.file_name().unwrap_or_default().to_string_lossy();
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("the part {name} is missing"),
        ));
    }
    Ok(Parts {
        files,
        joint: numbers.joint(),
        stem: without_endings(numbers.base()).to_owned(),
    })
}

fn number_of(name: &str) -> Option<u32> {
    number(name.rsplit_once('.')?.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(present: &[&str], file: &str) -> Option<Vec<String>> {
        let exists = |name: &str| present.contains(&name);
        Numbers::of(file, &exists).map(|numbers| numbers.names(&exists))
    }

    #[test]
    fn a_name_tells_what_is_an_archive() {
        for name in [
            "a.zip",
            "A.RAR",
            "a.tar.gz",
            "a.7z.001",
            "a.z01",
            "a.r00",
            "a.part2.rar",
        ] {
            assert!(looks_like_archive(name), "{name}");
        }
        for name in [
            "a",
            "zip",
            "a.txt",
            "a.exe",
            "book.epub",
            ".hidden",
            "a.pdf",
        ] {
            assert!(!looks_like_archive(name), "{name}");
        }
    }

    #[test]
    fn finds_the_parts_from_any_of_them() {
        let cut = ["a.7z.001", "a.7z.002", "a.7z.003"];
        for name in cut {
            assert_eq!(all(&cut, name).unwrap(), cut);
        }
        let rar = ["a.part1.rar", "a.part2.rar"];
        assert_eq!(all(&rar, "a.part2.rar").unwrap(), rar);
        let old = ["A.RAR", "A.R00", "A.R01"];
        assert_eq!(all(&old, "A.R01").unwrap(), old);
        assert_eq!(all(&old, "A.RAR").unwrap(), old);
        let zip = ["a.z01", "a.z02", "a.zip"];
        assert_eq!(all(&zip, "a.zip").unwrap(), zip);
        assert_eq!(all(&zip, "a.z02").unwrap(), zip);
        let program = ["a.part1.exe", "a.part2.rar"];
        assert_eq!(all(&program, "a.part2.rar").unwrap(), program);
    }

    #[test]
    fn an_ordinary_name_has_no_parts() {
        for name in ["a.zip", "a.rar", "a.tar.gz", "a", "a.12", "a.r00"] {
            assert!(all(&[name], name).is_none(), "{name}");
        }
    }

    #[test]
    fn the_name_of_the_folder_has_no_ending() {
        assert_eq!(stem("photos.tar.gz"), "photos");
        assert_eq!(stem("photos.zip"), "photos");
        assert_eq!(stem("version 1.2.zip"), "version 1.2");
        assert_eq!(stem("report.docx"), "report");
        assert_eq!(stem(".zip"), ".zip");
        assert_eq!(stem("archive"), "archive");
    }
}

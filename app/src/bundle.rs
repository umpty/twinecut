//! What was chosen to be packed, until somebody says how. The window sees names, never paths.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use twinecut_core::names;
use twinecut_core::pack::Format;
use twinecut_core::parts;

use crate::jobs::Bundle;

/// So many names are shown. The others are counted.
const MOST_SHOWN: usize = 3;

pub(crate) struct Packing {
    paths: Vec<PathBuf>,
    folder: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct About {
    /// What the archive will be called, without its ending.
    name: String,
    /// The first of what goes into it.
    shown: Vec<String>,
    count: usize,
    /// The folder that it goes into.
    folder: String,
}

/// How to pack it, as the window says it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Way {
    name: String,
    format: String,
    password: String,
}

/// Whether what was dropped are archives, all of them. Anything else is there to be packed.
pub(crate) fn are_archives(paths: &[PathBuf]) -> bool {
    paths.iter().all(|path| {
        let name = path.file_name().unwrap_or_default();
        parts::looks_like_archive(&name.to_string_lossy()) && !path.is_dir()
    })
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

fn shown(path: &Path) -> String {
    names::shown(&name_of(path))
}

impl Packing {
    pub(crate) fn new() -> Self {
        Self {
            paths: Vec::new(),
            folder: PathBuf::new(),
        }
    }

    /// Adds what is not there yet. The archive goes next to the first, unless another place is chosen.
    pub(crate) fn add(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if self.folder == Path::new("")
                && let Some(folder) = path.parent()
            {
                folder.clone_into(&mut self.folder);
            }
            if !self.paths.contains(&path) {
                self.paths.push(path);
            }
        }
    }

    pub(crate) fn put_into(&mut self, folder: PathBuf) {
        self.folder = folder;
    }

    pub(crate) fn about(&self) -> About {
        let shown_paths = self.paths.iter().take(MOST_SHOWN);
        About {
            name: match self.paths.as_slice() {
                [one] => name_of(one),
                _ => "archive".to_owned(),
            },
            shown: shown_paths.map(|path| shown(path)).collect(),
            count: self.paths.len(),
            folder: shown(&self.folder),
        }
    }

    /// Checks what the window says. The error is for the user.
    pub(crate) fn finish(&self, way: Way) -> Result<Bundle, String> {
        let format = Format::ALL
            .into_iter()
            .find(|format| format.ending() == way.format)
            .ok_or("this kind of archive is not known")?;
        if self.paths.is_empty() {
            return Err("there is nothing to pack".to_owned());
        }
        let name = way.name.trim();
        // The ending is added anyway.
        let ending = format!(".{}", format.ending());
        let name = name.strip_suffix(&ending).unwrap_or(name);
        if name.is_empty() {
            return Err("it needs a name".to_owned());
        }
        Ok(Bundle {
            paths: self.paths.clone(),
            folder: self.folder.clone(),
            name: name.to_owned(),
            format,
            password: (!way.password.is_empty()).then_some(way.password),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn way(name: &str, format: &str) -> Way {
        Way {
            name: name.to_owned(),
            format: format.to_owned(),
            password: String::new(),
        }
    }

    #[test]
    fn tells_what_goes_in_and_where() {
        let mut packing = Packing::new();
        assert!(packing.finish(way("a", "zip")).is_err());
        packing.add(vec![PathBuf::from("/home/kim/notes")]);
        assert_eq!(packing.about().name, "notes");
        assert_eq!(packing.about().folder, "kim");
        packing.add(vec![
            PathBuf::from("/home/kim/notes"),
            PathBuf::from("/home/other/a"),
            PathBuf::from("/home/other/b"),
            PathBuf::from("/home/other/c"),
        ]);
        let about = packing.about();
        assert_eq!((about.name.as_str(), about.count), ("archive", 4));
        assert_eq!(about.shown, ["notes", "a", "b"]);
        packing.put_into(PathBuf::from("/mnt/disk"));
        let bundle = packing.finish(way(" mine.zip ", "zip")).unwrap();
        assert_eq!((bundle.name.as_str(), bundle.password), ("mine", None));
        assert_eq!(bundle.folder, Path::new("/mnt/disk"));
        assert!(packing.finish(way("a", "rar")).is_err());
        assert!(packing.finish(way(".zip", "zip")).is_err());
    }

    #[test]
    fn a_folder_among_archives_is_there_to_be_packed() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        std::fs::create_dir(path("folder.zip")).unwrap();
        assert!(are_archives(&[path("a.zip"), path("b.rar")]));
        assert!(!are_archives(&[path("a.zip"), path("b.txt")]));
        assert!(!are_archives(&[path("folder.zip")]));
    }
}

//! What is in an archive, folder by folder. Archives can hold millions of items, so the window only
//! ever gets the ones that it shows.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;
use twinecut_core::archive::Listing;
use twinecut_core::charset::Charset;
use twinecut_core::model::Kind;
use twinecut_core::names;

const MOST_ROWS: usize = 5000;
const MOST_FOUND: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Row {
    /// The whole name in the archive, by which it is taken out.
    pub(crate) path: String,
    /// What is shown.
    pub(crate) name: String,
    pub(crate) folder: bool,
    pub(crate) size: Option<u64>,
    /// Seconds since 1970.
    pub(crate) modified: Option<i64>,
    pub(crate) locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub(crate) struct Rows {
    pub(crate) rows: Vec<Row>,
    /// How many there are, also when not all are here.
    pub(crate) count: usize,
}

pub(crate) struct Inside {
    pub(crate) file: PathBuf,
    pub(crate) format: String,
    pub(crate) password: Option<String>,
    pub(crate) charset: Charset,
    pub(crate) files: usize,
    pub(crate) bytes: u64,
    /// The rows of every folder. The empty name is the archive itself.
    folders: BTreeMap<String, Vec<Row>>,
}

impl Inside {
    pub(crate) fn new(file: PathBuf, listing: Listing) -> Self {
        let mut inside = Self {
            file,
            format: listing.format,
            password: listing.password,
            charset: listing.charset,
            files: 0,
            bytes: 0,
            folders: BTreeMap::from([(String::new(), Vec::new())]),
        };
        for (name, item) in listing.items {
            let path = names::key(&name).to_owned();
            if path.is_empty() || item.kind == Kind::Attributes {
                continue;
            }
            let folder = item.kind == Kind::Folder;
            if folder && inside.folders.contains_key(&path) {
                // It was already there because of what is in it.
                continue;
            }
            inside.files += usize::from(!folder);
            inside.bytes = inside.bytes.saturating_add(item.size.unwrap_or(0));
            if folder {
                inside.folders.insert(path.clone(), Vec::new());
            }
            inside.add(Row {
                name: String::new(),
                folder,
                size: item.size,
                modified: item.modified.map(|moment| moment.seconds),
                locked: item.encrypted,
                path,
            });
        }
        for rows in inside.folders.values_mut() {
            rows.sort_by_cached_key(|row| (!row.folder, row.name.to_lowercase()));
        }
        inside
    }

    /// Puts a row in its folder, and makes the folders around it that the archive does not mention.
    fn add(&mut self, mut row: Row) {
        loop {
            let (around, name) = row.path.rsplit_once('/').unwrap_or(("", &row.path));
            row.name = names::shown(name);
            let around = around.to_owned();
            if let Some(rows) = self.folders.get_mut(&around) {
                rows.push(row);
                return;
            }
            self.folders.insert(around.clone(), vec![row]);
            row = Row {
                path: around,
                name: String::new(),
                folder: true,
                size: None,
                modified: None,
                locked: false,
            };
        }
    }

    pub(crate) fn folder(&self, path: &str) -> Rows {
        let rows = self.folders.get(path).map_or(&[][..], Vec::as_slice);
        Rows {
            count: rows.len(),
            rows: rows.iter().take(MOST_ROWS).cloned().collect(),
        }
    }

    /// Everything with these letters in its name, with the folders around it in the name.
    pub(crate) fn find(&self, letters: &str) -> Rows {
        let letters = letters.to_lowercase();
        let mut found = Rows {
            rows: Vec::new(),
            count: 0,
        };
        for row in self.folders.values().flatten() {
            if row.name.to_lowercase().contains(&letters) {
                found.count += 1;
                if found.rows.len() < MOST_FOUND {
                    found.rows.push(Row {
                        name: names::shown(&row.path),
                        ..row.clone()
                    });
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twinecut_core::model::{Item, RawName};

    fn inside(names: &[(&str, Kind)]) -> Inside {
        let items = (0..)
            .zip(names)
            .map(|(index, (name, kind))| {
                let item = Item::new(index, RawName::unicode(*name), kind.clone());
                ((*name).to_owned(), item)
            })
            .collect();
        Inside::new(
            PathBuf::from("a.zip"),
            Listing {
                format: "zip".into(),
                items,
                charset: Charset::UTF_8,
                notes: Vec::new(),
                password: None,
            },
        )
    }

    fn names(rows: &Rows) -> Vec<&str> {
        rows.rows.iter().map(|row| row.name.as_str()).collect()
    }

    #[test]
    fn folders_come_first_and_exist_without_being_mentioned() {
        let inside = inside(&[
            ("b.txt", Kind::File),
            ("./docs/deep/one.txt", Kind::File),
            ("A.txt", Kind::File),
            ("docs/", Kind::Folder),
            ("empty/", Kind::Folder),
        ]);
        assert_eq!(
            names(&inside.folder("")),
            ["docs", "empty", "A.txt", "b.txt"]
        );
        assert_eq!(names(&inside.folder("docs")), ["deep"]);
        assert_eq!(inside.folder("docs/deep").rows[0].path, "docs/deep/one.txt");
        assert_eq!(names(&inside.folder("empty")), [""; 0]);
        assert_eq!(names(&inside.folder("nowhere")), [""; 0]);
        assert_eq!(inside.files, 3);
    }

    #[test]
    fn finds_in_every_folder() {
        let inside = inside(&[("docs/One.txt", Kind::File), ("one/two.txt", Kind::File)]);
        assert_eq!(names(&inside.find("ONE")), ["one", "docs/One.txt"]);
        assert_eq!(inside.find("x").count, 2);
    }

    #[test]
    fn a_hostile_name_stays_harmless() {
        let inside = inside(&[("../../\u{202e}x", Kind::File), ("a//b", Kind::File)]);
        assert!(!inside.find("x").rows[0].name.contains('\u{202e}'));
        assert_eq!(names(&inside.folder("a/")), ["b"]);
    }
}

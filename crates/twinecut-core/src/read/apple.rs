//! The files whose names start with `._`, in which macOS keeps what other systems have no place for.

use std::io::Read;

use super::{Result, Session, fault_of};
use crate::model::{Fault, Item, Kind, RawName};

/// More than a real one ever needs. A larger file is a file like any other.
const MOST: u64 = 32 << 20;
const MAGIC: [u8; 4] = [0, 5, 0x16, 7];
const RESOURCES: u32 = 2;
const FINDER: u32 = 9;
const FINDER_LENGTH: usize = 32;
const MAX_ATTRIBUTES: usize = 200;

/// The name of the item that a `._` file belongs to.
fn owner(name: &[u8]) -> Option<Vec<u8>> {
    let name = name.strip_prefix(b"__MACOSX/").unwrap_or(name);
    let cut = name
        .iter()
        .rposition(|byte| *byte == b'/')
        .map_or(0, |at| at + 1);
    let (folder, file) = name.split_at(cut);
    let file = file.strip_prefix(b"._").filter(|file| !file.is_empty())?;
    Some([folder, file].concat())
}

/// Whether an item only exists to hold such files, which the unpacked files get as attributes.
pub(crate) fn is_holder(item: &Item) -> bool {
    let name = item
        .name
        .bytes
        .strip_suffix(b"/")
        .unwrap_or(&item.name.bytes);
    item.kind == Kind::Folder && (name == b"__MACOSX" || name.starts_with(b"__MACOSX/"))
}

/// What a list calls such a file, of which it does not see the content.
pub(crate) fn listed(mut item: Item) -> Item {
    if item.kind == Kind::File
        && item.name.bytes.starts_with(b"__MACOSX/")
        && let Some(owner) = owner(&item.name.bytes)
    {
        item.kind = Kind::Attributes;
        item.name.bytes = owner;
    }
    item
}

/// Tells a file, or the attributes in it when it is one of these.
pub(crate) fn file(session: &Session, item: Item, content: &mut dyn Read) -> Result<Option<Fault>> {
    let small = item.size.is_some_and(|size| size <= MOST);
    let Some(owner) = owner(&item.name.bytes).filter(|_| small) else {
        return session.file(item, content);
    };
    let mut bytes = Vec::new();
    if let Err(error) = content.take(MOST).read_to_end(&mut bytes) {
        let fault = fault_of(error);
        session.unreadable(item, fault.clone())?;
        return Ok(Some(fault));
    }
    if item.size != Some(bytes.len() as u64) {
        let fault = Fault::damaged("it has another size than it says");
        session.unreadable(item, fault.clone())?;
        return Ok(Some(fault));
    }
    let Some(attributes) = attributes(&bytes) else {
        return session.file(item, &mut bytes.as_slice());
    };
    session.item(Item {
        name: RawName {
            bytes: owner,
            ..item.name
        },
        kind: Kind::Attributes,
        attributes,
        ..item
    })?;
    Ok(None)
}

/// Reads the attributes. `None` when the file is something else or is damaged.
fn attributes(file: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let short = |at: usize| Some(u16::from_be_bytes(file.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_be_bytes(file.get(at..at + 4)?.try_into().ok()?));
    let part = |at: u32, length: u32| {
        let at = usize::try_from(at).ok()?;
        file.get(at..at.checked_add(usize::try_from(length).ok()?)?)
    };
    if !file.starts_with(&MAGIC) {
        return None;
    }
    let mut found = Vec::new();
    for entry in 0..usize::from(short(24)?) {
        let at = 26 + entry * 12;
        let (kind, offset, length) = (long(at)?, long(at + 4)?, long(at + 8)?);
        let content = part(offset, length)?;
        match kind {
            RESOURCES if !is_empty_resources(content) => {
                found.push(("com.apple.ResourceFork".to_owned(), content.to_vec()));
            }
            FINDER => {
                let info = content.get(..FINDER_LENGTH)?;
                if info.iter().any(|byte| *byte != 0) {
                    found.push(("com.apple.FinderInfo".to_owned(), info.to_vec()));
                }
                // The other attributes stand behind it, after two bytes of filling.
                let header = usize::try_from(offset).ok()? + FINDER_LENGTH + 2;
                if file.get(header..header + 4) != Some(b"ATTR") {
                    continue;
                }
                let count = usize::from(short(header + 34)?);
                if count > MAX_ATTRIBUTES {
                    return None;
                }
                let mut at = header + 36;
                for _ in 0..count {
                    let value = part(long(at)?, long(at + 4)?)?;
                    let length = usize::from(*file.get(at + 10)?);
                    let name = file.get(at + 11..at + 11 + length)?;
                    let name = str::from_utf8(name).ok()?.trim_end_matches('\0');
                    found.push((name.to_owned(), value.to_vec()));
                    at += (11 + length).next_multiple_of(4);
                }
            }
            _ => {}
        }
    }
    Some(found)
}

/// macOS always writes a resource fork, also when there is none. That one has no resources in it.
fn is_empty_resources(content: &[u8]) -> bool {
    let long = |at: usize| {
        let bytes = content.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(bytes))
    };
    content.is_empty() || content.len() <= 286 && long(8) == Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_file_it_belongs_to() {
        let owner =
            |name: &str| owner(name.as_bytes()).map(|name| String::from_utf8(name).unwrap());
        assert_eq!(owner("__MACOSX/a/._b"), Some("a/b".into()));
        assert_eq!(owner("a/._b"), Some("a/b".into()));
        assert_eq!(owner("._b"), Some("b".into()));
        assert_eq!(owner("._"), None);
        assert_eq!(owner("a/b"), None);
    }

    #[test]
    fn a_damaged_one_has_no_attributes() {
        assert_eq!(attributes(b""), None);
        assert_eq!(attributes(&MAGIC), None);
        let mut file = MAGIC.to_vec();
        file.resize(24, 0);
        file.extend_from_slice(&[0, 1, 0, 0, 0, 9, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 1]);
        assert_eq!(attributes(&file), None);
    }
}

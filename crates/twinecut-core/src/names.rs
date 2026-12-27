//! From the bytes that an archive calls a name to a path that is safe to create.

use crate::charset::Charset;
use crate::model::RawName;

/// Which names a file system takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rules {
    Unix,
    Windows,
}

impl Rules {
    pub const HERE: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Unix
    };
}

/// A path inside of the folder that is unpacked into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    /// The names of the folders and the file. Empty for the folder itself.
    pub parts: Vec<String>,
    /// Whether it had to differ from the name in the archive.
    pub changed: bool,
}

/// The name as text. The character set only matters when the archive does not tell it.
pub fn text(name: &RawName, charset: Charset) -> String {
    let text = match str::from_utf8(&name.bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => charset.decode(&name.bytes),
    };
    if name.backslash {
        text.replace('\\', "/")
    } else {
        text
    }
}

/// Makes a path of a name. `None` when it leads out of the folder.
pub fn inside(name: &str, rules: Rules) -> Option<Inside> {
    let mut rest = name;
    let mut changed = false;
    // A drive or a share of Windows, and the root of any system, are left off.
    let stripped = rest.strip_prefix("//?/").unwrap_or(rest);
    if let [letter, b':', after @ ..] = stripped.as_bytes()
        && letter.is_ascii_alphabetic()
        && (after.first() == Some(&b'/') || rules == Rules::Windows)
    {
        rest = &stripped[2..];
        changed = true;
    }
    changed |= rest.starts_with('/');
    let mut parts = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => {
                let safe = match rules {
                    Rules::Unix => part.replace('\0', "_"),
                    Rules::Windows => for_windows(part),
                };
                changed |= safe != part;
                parts.push(safe);
            }
        }
    }
    Some(Inside { parts, changed })
}

const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Windows takes fewer names, gives some of them to devices, and cuts dots and spaces off the end.
fn for_windows(part: &str) -> String {
    let mut name: String = part
        .chars()
        .map(|letter| match letter {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '\0'..='\x1f' => '_',
            letter => letter,
        })
        .collect();
    if name.ends_with(['.', ' ']) {
        name.pop();
        name.push('_');
    }
    let stem = name.split('.').next().unwrap_or(&name).trim_end();
    let upper = stem.to_uppercase();
    let is_numbered = ["COM", "LPT"].iter().any(|device| {
        let number = upper.strip_prefix(device).unwrap_or_default();
        matches!(
            number,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"
        )
    });
    if is_numbered || DEVICES.contains(&upper.as_str()) {
        let at = stem.len();
        name.insert(at, '_');
    }
    name
}

/// Whether a link that lies `depth` folders deep stays inside of the folder that is unpacked into.
///
/// Going up is only allowed at the start, where every folder is a real one. After that the target only
/// goes down, and when that is through another link, that one stays inside as well.
pub fn link_stays_inside(target: &str, depth: usize, rules: Rules) -> bool {
    if target.is_empty() || target.starts_with('/') || target.contains('\0') {
        return false;
    }
    if rules == Rules::Windows && target.contains(['\\', ':']) {
        return false;
    }
    let mut up = 0;
    let mut going_down = false;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." if going_down => return false,
            ".." => up += 1,
            _ => going_down = true,
        }
    }
    up <= depth
}

/// The same item can be called `a`, `./a`, `/a` and `a/`.
pub fn key(name: &str) -> &str {
    let mut name = name.trim_end_matches('/');
    while let Some(rest) = name.strip_prefix("./").or_else(|| name.strip_prefix('/')) {
        name = rest;
    }
    name
}

/// Whether an item is `folder` itself or something in it. Both are keys, see [`key`].
pub fn is_within(item: &str, folder: &str) -> bool {
    item.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Another name for something of which the name is taken: `photo 2.jpg` after `photo.jpg`.
pub fn numbered(name: &str, number: u32) -> String {
    let (stem, ending) = split_ending(name);
    format!("{stem} {number}{ending}")
}

/// Cuts the ending off, together with the one of the tar inside, and keeps the dot with it.
fn split_ending(name: &str) -> (&str, &str) {
    let Some(at) = name.rfind('.').filter(|at| *at > 0) else {
        return (name, "");
    };
    let (stem, ending) = name.split_at(at);
    if ending.len() < 2 || ending.len() > 12 || ending.contains(' ') {
        return (name, "");
    }
    match stem.strip_suffix(".tar") {
        Some(shorter) if !shorter.is_empty() => name.split_at(shorter.len()),
        _ => (stem, ending),
    }
}

/// A name for people, without anything that could move the cursor, hide text or turn it around.
pub fn shown(name: &str) -> String {
    name.chars()
        .map(|letter| {
            let hidden = letter.is_control()
                || matches!(letter,
                    '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}'
                    | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
                    | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
                    | '\u{e0000}'..='\u{e007f}');
            if hidden { '\u{fffd}' } else { letter }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(name: &str) -> Option<(String, bool)> {
        inside(name, Rules::Unix).map(|inside| (inside.parts.join("/"), inside.changed))
    }

    fn windows(name: &str) -> String {
        inside(name, Rules::Windows).unwrap().parts.join("/")
    }

    #[test]
    fn a_name_that_leads_out_is_no_path() {
        for name in ["..", "../a", "a/../../b", "a/..", "/../a", "C:/../a"] {
            assert_eq!(unix(name), None, "{name}");
        }
        assert_eq!(unix("a/..b/.c"), Some(("a/..b/.c".into(), false)));
    }

    #[test]
    fn the_root_of_a_disk_is_left_off() {
        assert_eq!(unix("/etc/passwd"), Some(("etc/passwd".into(), true)));
        assert_eq!(unix("C:/a/b"), Some(("a/b".into(), true)));
        assert_eq!(unix("//?/C:/a"), Some(("a".into(), true)));
        assert_eq!(unix("a:b"), Some(("a:b".into(), false)));
        assert_eq!(windows("C:a"), "a");
        assert_eq!(unix("./a//b/"), Some(("a/b".into(), false)));
    }

    #[test]
    fn windows_gets_names_that_it_takes() {
        for (name, safe) in [
            ("con", "con_"),
            ("Con.txt", "Con_.txt"),
            ("aux.tar.gz", "aux_.tar.gz"),
            ("com1", "com1_"),
            ("COM\u{b2}.x", "COM\u{b2}_.x"),
            ("nul .txt", "nul_ .txt"),
            ("com10", "com10"),
            ("console", "console"),
            ("a.", "a_"),
            ("a ", "a_"),
            ("a..", "a._"),
            ("ab:c", "ab_c"),
            ("x\"<>|?*\t", "x_______"),
        ] {
            assert_eq!(windows(name), safe, "{name}");
        }
    }

    #[test]
    fn a_link_may_go_up_only_as_far_as_it_is_deep() {
        let stays = |target, depth| link_stays_inside(target, depth, Rules::Unix);
        assert!(stays("a", 0));
        assert!(stays("../a", 1));
        assert!(stays("./../../a/b", 2));
        for (target, depth) in [
            ("../a", 0),
            ("../../a", 1),
            ("/etc", 5),
            ("a/../../b", 1),
            ("a/../b", 3),
            ("", 1),
        ] {
            assert!(!stays(target, depth), "{target}");
        }
        assert!(!link_stays_inside("C:/x", 1, Rules::Windows));
        assert!(!link_stays_inside("..\\x", 0, Rules::Windows));
    }

    #[test]
    fn a_number_goes_in_front_of_the_ending() {
        assert_eq!(numbered("photo.jpg", 2), "photo 2.jpg");
        assert_eq!(numbered("a.tar.gz", 3), "a 3.tar.gz");
        assert_eq!(numbered("folder", 2), "folder 2");
        assert_eq!(numbered(".profile", 2), ".profile 2");
        assert_eq!(numbered("version 1. final", 2), "version 1. final 2");
    }

    #[test]
    fn nothing_hidden_is_shown() {
        assert_eq!(
            shown("a\u{1b}[2Jb\u{202e}gpj.exe"),
            "a\u{fffd}[2Jb\u{fffd}gpj.exe"
        );
        assert_eq!(shown("\u{e9}t\u{e9}"), "\u{e9}t\u{e9}");
    }
}

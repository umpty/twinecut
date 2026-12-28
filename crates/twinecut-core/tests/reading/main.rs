//! Reads archives in this process, where nothing is hidden behind a pipe.

#[expect(dead_code, reason = "the tests of the command need more of it")]
#[path = "../../../twinecut/tests/cli/make.rs"]
mod make;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use twinecut_core::model::{Fault, Item, Joint, Kind, Order, Task};
use twinecut_core::read::{Host, read, serve};
use twinecut_core::wire::{self, Report};

use make::{Tar, Zip};

/// Holds the parts in memory and remembers what it is told.
struct Memory {
    parts: Vec<Vec<u8>>,
    format: String,
    items: Vec<(Item, Vec<u8>, Option<Fault>)>,
    notes: Vec<String>,
    end: Option<Result<(), Fault>>,
    /// How much content is accepted before it stops listening.
    patience: usize,
}

impl Host for Memory {
    fn fetch(&mut self, part: u32, offset: u64, length: u32) -> io::Result<Vec<u8>> {
        let part = self
            .parts
            .get(part as usize)
            .expect("it asks for real parts");
        let start = usize::try_from(offset).map_or(part.len(), |start| start.min(part.len()));
        let end = (start + length as usize).min(part.len());
        Ok(part[start..end].to_vec())
    }

    fn tell(&mut self, report: &Report) -> io::Result<()> {
        // Every message has to survive the pipe as well.
        let mut bytes = Vec::new();
        wire::send_report(&mut bytes, report)?;
        let report = wire::receive_report(&mut bytes.as_slice())?.expect("it was sent");
        match report {
            Report::About(about) => self.format = about.format,
            Report::Item(item) => self.items.push((*item, Vec::new(), None)),
            Report::ItemEnd(fault) => {
                self.items.last_mut().expect("an item has begun").2 = fault;
            }
            Report::Note(note) => self.notes.push(note),
            Report::Done => self.end = Some(Ok(())),
            Report::Failed(fault) => self.end = Some(Err(fault)),
            Report::Data(_) | Report::Need { .. } => return Err(io::ErrorKind::InvalidData.into()),
        }
        Ok(())
    }

    fn content(&mut self, data: &[u8]) -> io::Result<()> {
        self.patience = self
            .patience
            .checked_sub(data.len())
            .ok_or(io::ErrorKind::BrokenPipe)?;
        let item = self.items.last_mut().expect("an item has begun");
        item.1.extend_from_slice(data);
        Ok(())
    }
}

impl Memory {
    fn whole(&self) -> bool {
        self.end == Some(Ok(())) && self.items.iter().all(|(_, _, fault)| fault.is_none())
    }

    fn files(&self) -> BTreeMap<String, &[u8]> {
        self.items
            .iter()
            .filter(|(item, ..)| item.kind == Kind::File)
            .map(|(item, content, _)| {
                let mut name = String::from_utf8_lossy(&item.name.bytes).into_owned();
                if item.name.backslash {
                    name = name.replace('\\', "/");
                }
                (name, content.as_slice())
            })
            .collect()
    }
}

fn archive(name: &str) -> Vec<u8> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../twinecut/tests/archives");
    std::fs::read(folder.join(name)).expect("the archive is in the repository")
}

fn run(parts: Vec<Vec<u8>>, joint: Joint, task: Task, password: Option<&str>) -> Memory {
    let sizes = parts.iter().map(|part| part.len() as u64).collect();
    let host = Rc::new(RefCell::new(Memory {
        parts,
        format: String::new(),
        items: Vec::new(),
        notes: Vec::new(),
        end: None,
        patience: 64 << 20,
    }));
    let order = Order {
        task,
        password: password.map(str::to_owned),
        parts: sizes,
        joint,
        memory: 128 << 20,
    };
    let as_host: Rc<RefCell<dyn Host>> = host.clone();
    // It only fails when the host has had enough, and then there is no end.
    drop(read(&as_host, order));
    drop(as_host);
    Rc::into_inner(host)
        .expect("the reading is over")
        .into_inner()
}

fn all(bytes: Vec<u8>, password: Option<&str>) -> Memory {
    run(vec![bytes], Joint::Cut, Task::All, password)
}

/// The archives that hold the whole tree, with the name of their format.
const TREES: [(&str, &str); 33] = [
    ("deflate.zip", "zip"),
    ("bzip2.zip", "zip"),
    ("LZMA.zip", "zip"),
    ("PPMd.zip", "zip"),
    ("Deflate64.zip", "zip"),
    ("split.zip", "zip"),
    ("old-password.zip", "zip"),
    ("aes128.zip", "zip"),
    ("aes192.zip", "zip"),
    ("aes256.zip", "zip"),
    ("zip64.zip", "zip"),
    ("lzma2.7z", "7z"),
    ("blocks.7z", "7z"),
    ("password.7z", "7z"),
    ("names.7z", "7z"),
    ("one.tar.Z", "tar.Z"),
    ("one.tar.bz2", "tar.bz2"),
    ("one.tar.lz", "tar.lz"),
    ("one.tar.lz4", "tar.lz4"),
    ("one.tar.lzma", "tar.lzma"),
    ("one.tar.xz", "tar.xz"),
    ("one.tar.zst", "tar.zst"),
    ("pax.tar.gz", "tar.gz"),
    ("ridge.iso", "iso"),
    ("rar4.rar", "rar"),
    ("rar4-text.rar", "rar"),
    ("rar5.rar", "rar"),
    ("rar5-solid.rar", "rar"),
    ("rar5-links.rar", "rar"),
    ("rar4-solid.rar", "rar"),
    ("rar4-password.rar", "rar"),
    ("rar5-password.rar", "rar"),
    ("rar5-names.rar", "rar"),
];

#[test]
fn every_format_tells_the_same_tree() {
    let expected = all(archive("deflate.zip"), None);
    let expected = expected.files();
    // `hard` is a second name in a tar, and a file with the same content elsewhere.
    for (name, format) in TREES {
        let found = all(archive(name), Some("secret"));
        assert!(found.whole(), "{name}: {:?}", found.end);
        assert_eq!(found.format, format);
        let files = found.files();
        for (path, content) in &expected {
            let path = if format == "iso" {
                path.trim_start_matches("tree/")
            } else {
                path
            };
            match files.get(path) {
                Some(found) => assert_eq!(found, content, "{name} {path}"),
                // Which of the two is the file depends on the order of the folder.
                None => assert!(
                    ["hard", "a.txt"].iter().any(|end| path.ends_with(end)),
                    "{name} {path}"
                ),
            }
        }
        let list = run(vec![archive(name)], Joint::Cut, Task::List, Some("secret"));
        assert!(list.whole());
        assert_eq!(list.items.len(), found.items.len(), "{name}");
        assert!(list.items.iter().all(|(_, content, _)| content.is_empty()));
        for (unpacked, ..) in &found.items {
            let mut listed = list
                .items
                .iter()
                .map(|(item, ..)| item.clone())
                .find(|item| item.index == unpacked.index)
                .expect("the list has every item");
            if format == "7z" && matches!(listed.kind, Kind::Link(_)) {
                // The target is packed like the content of a file, so a list does not have it.
                listed.kind = unpacked.kind.clone();
            }
            assert_eq!(&listed, unpacked, "{name}");
        }
    }
}

#[test]
fn only_what_is_wanted_is_told() {
    for (name, _) in TREES {
        let list = run(vec![archive(name)], Joint::Cut, Task::List, Some("secret"));
        let wanted = list
            .items
            .iter()
            .find(|(item, ..)| item.name.bytes.ends_with(b"noise.bin"))
            .map(|(item, ..)| item.index)
            .expect("it is in every archive");
        let task = Task::Only(vec![wanted]);
        let found = run(vec![archive(name)], Joint::Cut, task, Some("secret"));
        assert!(found.whole(), "{name}");
        assert_eq!(found.items.len(), 1, "{name}");
        assert_eq!(found.items[0].1.len(), 4000, "{name}");
    }
}

#[test]
fn parts_are_read_as_one() {
    let parts: Vec<_> = ["cut.7z.001", "cut.7z.002", "cut.7z.003"]
        .map(archive)
        .into();
    let found = run(parts.clone(), Joint::Cut, Task::All, None);
    assert!(found.whole());
    assert_eq!(found.files()["tree/docs/a.txt"], b"hello\n");
    let some = run(parts[..2].to_vec(), Joint::Cut, Task::All, None);
    assert!(!some.whole());
}

fn content_of(name: &str) -> Memory {
    let found = all(archive(name), None);
    assert!(found.whole(), "{name}: {:?}", found.end);
    found
}

#[test]
fn what_stands_behind_each_other_belongs_together() {
    for name in ["twice.gz", "twice.zst"] {
        let found = content_of(name);
        assert_eq!(found.items.len(), 1, "{name}");
        assert_eq!(found.items[0].1, b"hello\nhello\n", "{name}");
    }
    let found = content_of("stream.zip");
    assert_eq!(found.files()["-"], b"zip in a pipe\n");
    let found = content_of("long-gnu.tar.gz");
    let (item, content, _) = found.items.last().unwrap();
    assert_eq!(
        (item.name.bytes.len(), content.as_slice()),
        (370, &b"x"[..])
    );
}

#[test]
fn a_rar_in_parts_is_read_from_all_of_them() {
    for names in [
        [
            "volumes.part1.rar",
            "volumes.part2.rar",
            "volumes.part3.rar",
        ],
        ["oldvolumes.rar", "oldvolumes.r00", "oldvolumes.r01"],
    ] {
        let parts: Vec<_> = names.map(archive).into();
        let found = run(parts.clone(), Joint::Volumes, Task::All, None);
        assert!(found.whole(), "{names:?}: {:?}", found.end);
        assert_eq!(found.files()["tree/docs/lines.txt"].len(), 29_668);
        let some = run(parts[..2].to_vec(), Joint::Volumes, Task::All, None);
        assert!(!some.whole(), "{names:?}");
        let last = run(parts[1..].to_vec(), Joint::Volumes, Task::All, None);
        assert!(!last.whole(), "{names:?}");
    }
}

/// Between two files nothing is torn, and only the missing end tells.
#[test]
fn a_rar_that_was_cut_anywhere_is_not_whole() {
    for name in [
        "rar4.rar",
        "rar5.rar",
        "rar5-solid.rar",
        "volumes.part3.rar",
    ] {
        let whole = archive(name);
        for length in 0..whole.len() {
            let cut = whole[..length].to_vec();
            let found = if name.starts_with("volumes") {
                let first = ["volumes.part1.rar", "volumes.part2.rar"].map(archive);
                let parts = [first.to_vec(), vec![cut]].concat();
                run(parts, Joint::Volumes, Task::All, None)
            } else {
                all(cut, None)
            };
            assert!(!found.whole(), "{name} cut at {length}");
        }
    }
}

/// Sound, a picture, a program and text, which RAR packs in ways of their own, by RAR 6.23.
#[test]
fn every_kind_of_rar_gives_the_same_files() {
    let expected = all(archive("rar/want.tar.gz"), None);
    let expected = expected.files();
    assert_eq!(expected.len(), 8);
    let long = "long password ".repeat(5);
    for (name, password) in [
        ("solid4", "secret"),
        ("solid5", "secret"),
        ("hash5", "secret"),
        ("letters4", "geheim é你"),
        ("letters5", "geheim é你"),
        ("long4", long.as_str()),
        ("text4", ""),
        ("textonly4", ""),
        ("sound4", ""),
        ("volumes4", "secret"),
        ("volumes5", "secret"),
    ] {
        let parts: Vec<_> = if name.starts_with("volumes") {
            (1..=4)
                .map(|part| archive(&format!("rar/{name}.part{part}.rar")))
                .collect()
        } else {
            vec![archive(&format!("rar/{name}.rar"))]
        };
        let open = |password| run(parts.clone(), Joint::Volumes, Task::All, password);
        let found = open(Some(password).filter(|password| !password.is_empty()));
        assert!(found.whole(), "{name}: {:?}", found.end);
        assert!(found.files() == expected, "{name}");
        if password.is_empty() {
            continue;
        }
        for (password, fault) in [
            (None, Fault::PasswordNeeded),
            (Some("Secret"), Fault::PasswordWrong),
        ] {
            let found = open(password);
            assert_eq!(found.end, Some(Err(fault)), "{name}");
            assert_eq!(found.items.len(), 0, "{name}");
        }
    }
}

#[test]
fn parts_of_a_rar_in_the_wrong_order_are_never_whole() {
    for name in ["volumes4", "volumes5"] {
        let part = |number: usize| archive(&format!("rar/{name}.part{number}.rar"));
        for order in [
            &[1, 3, 4][..],
            &[2, 1, 3, 4],
            &[1, 2, 2, 3, 4],
            &[1, 1],
            &[4],
            &[1, 2, 3],
        ] {
            let parts: Vec<_> = order.iter().map(|number| part(*number)).collect();
            let found = run(parts, Joint::Volumes, Task::All, Some("secret"));
            assert!(!found.whole(), "{name} {order:?}");
        }
    }
}

#[test]
fn names_that_are_not_hidden_are_told_without_the_password() {
    for (name, count) in [
        ("rar4-password.rar", 11),
        ("rar5-password.rar", 11),
        ("rar/letters5.rar", 11),
        ("rar/hash5.rar", 0),
        ("rar/solid4.rar", 0),
    ] {
        let found = run(vec![archive(name)], Joint::Cut, Task::List, None);
        assert_eq!(found.items.len(), count, "{name}");
        if count == 0 {
            assert_eq!(found.end, Some(Err(Fault::PasswordNeeded)), "{name}");
        } else {
            assert!(found.whole(), "{name}: {:?}", found.end);
            let locked = found.items.iter().filter(|(item, ..)| item.encrypted);
            assert!(locked.count() >= 7, "{name}");
        }
    }
}

/// A checksum that depends on the password has to be checked too.
#[test]
fn a_changed_byte_behind_a_password_is_noticed() {
    for name in ["rar4-password.rar", "rar5-password.rar", "rar/hash5.rar"] {
        let whole = archive(name);
        // At the end is a copy of the names for RAR itself, which nothing here reads.
        for at in (whole.len() / 3..whole.len() * 9 / 10).step_by(97) {
            let mut bytes = whole.clone();
            bytes[at] ^= 1;
            assert!(!all(bytes, Some("secret")).whole(), "{name} at {at}");
        }
    }
}

#[test]
fn holes_are_zeros() {
    for name in ["holes-gnu.tar", "holes-pax.tar"] {
        let found = content_of(name);
        let content = found.files()["holes"];
        assert_eq!(content.len(), 3 << 20, "{name}");
        assert!(content.starts_with(b"start\0"), "{name}");
        assert_eq!(&content[2_000_000..2_000_004], b"end\0", "{name}");
        let used = content.iter().filter(|byte| **byte != 0).count();
        assert_eq!(used, 8, "{name}");
    }
}

#[test]
fn what_macos_stores_next_to_a_file_becomes_its_attributes() {
    for name in ["mac.zip", "mac.tar.gz"] {
        let found = content_of(name);
        let marked: Vec<_> = found
            .items
            .iter()
            .filter(|(item, ..)| item.name.bytes == b"tree/sub/marked.txt")
            .flat_map(|(item, ..)| &item.attributes)
            .map(|(name, value)| (name.as_str(), value.len()))
            .collect();
        assert!(marked.contains(&("com.example.note", 4)), "{marked:?}");
        assert!(marked.contains(&("com.apple.FinderInfo", 32)), "{marked:?}");
        assert!(
            marked.contains(&("com.apple.ResourceFork", 5)),
            "{marked:?}"
        );
        assert_eq!(found.files().len(), 2, "{name}");
    }
}

/// The same work as in the process without rights, with a thread at the other end of the pipes.
#[test]
fn the_reading_process_talks_over_its_pipes() {
    let bytes = archive("deflate.zip");
    let order = |parts| {
        wire::Command::Order(Order {
            task: Task::All,
            password: None,
            parts,
            joint: Joint::Cut,
            memory: 128 << 20,
        })
    };
    for readable in [true, false] {
        let (from, mut to_reader) = io::pipe().unwrap();
        let (mut from_reader, to) = io::pipe().unwrap();
        wire::send_command(&mut to_reader, &order(vec![bytes.len() as u64])).unwrap();
        let reader = std::thread::spawn(move || serve(from, to));
        let (mut content, mut end) = (0, None);
        while let Some(report) = wire::receive_report(&mut from_reader).unwrap() {
            match report {
                Report::Need { offset, length, .. } => {
                    let start = usize::try_from(offset).unwrap();
                    let stop = (start + length as usize).min(bytes.len());
                    let answer = if readable {
                        wire::Command::Bytes(bytes[start..stop].to_vec())
                    } else {
                        wire::Command::Unreadable("the disk is gone".to_owned())
                    };
                    wire::send_command(&mut to_reader, &answer).unwrap();
                }
                Report::Data(data) => content += data.len(),
                Report::Done => end = Some(Ok(())),
                Report::Failed(fault) => end = Some(Err(fault)),
                _ => {}
            }
        }
        reader.join().unwrap().unwrap();
        if readable {
            assert!(end == Some(Ok(())) && content > 30_000, "{end:?} {content}");
        } else {
            let fault = Fault::Input("the disk is gone".to_owned());
            assert_eq!(end, Some(Err(fault)));
        }
    }
    let (from, mut to_reader) = io::pipe().unwrap();
    wire::send_command(&mut to_reader, &wire::Command::Bytes(Vec::new())).unwrap();
    assert!(serve(from, io::sink()).is_err());
}

#[test]
fn what_no_folder_can_hold_is_told_as_such() {
    let tar = Tar::new()
        .entry(b'6', b"pipe", b"", b"")
        .entry(b'3', b"device", b"", b"")
        .entry(b'V', b"label", b"", b"")
        .file("a", b"x")
        .done();
    let found = all(tar, None);
    assert!(found.whole());
    let kinds: Vec<_> = found.items.iter().map(|(item, ..)| &item.kind).collect();
    assert!(matches!(
        kinds[..],
        [
            Kind::Special(_),
            Kind::Special(_),
            Kind::Special(_),
            Kind::File
        ]
    ));
    let pipe = Zip::new().made_on(3, "pipe", b"", 0o010_644).done();
    assert!(matches!(all(pipe, None).items[0].0.kind, Kind::Special(_)));
}

#[test]
fn what_is_not_read_is_named() {
    // A disc with UDF only.
    let mut disc = vec![0; 40 << 11];
    for (sector, mark) in [(16, b"BEA01"), (17, b"NSR02"), (18, b"TEA01")] {
        disc[(sector << 11) + 1..][..5].copy_from_slice(mark);
    }
    let unsupported = |bytes: Vec<u8>, what: &str| {
        let found = all(bytes, None);
        let fault = found.items.first().and_then(|item| item.2.clone());
        let fault = fault.or(found.end.and_then(Result::err));
        assert!(
            matches!(&fault, Some(Fault::Unsupported(why)) if why.contains(what)),
            "{fault:?}"
        );
    };
    unsupported(disc, "UDF");
    for (method, name) in [
        (1_u8, "shrink"),
        (3, "reduce"),
        (6, "implode"),
        (97, "WavPack"),
    ] {
        let mut zip = Zip::new().file("a", b"abc").done();
        zip[8] = method;
        let list = zip
            .windows(4)
            .position(|four| four == b"PK\x01\x02")
            .unwrap();
        zip[list + 10] = method;
        unsupported(zip, name);
    }
}

#[test]
fn bytes_around_a_zip_are_no_problem_and_are_told() {
    let zip = Zip::new().file("a", b"abc").done();
    let behind = [zip.as_slice(), &[b'x'; 100]].concat();
    let found = all(behind, None);
    assert!(found.whole());
    assert_eq!(found.notes.len(), 1, "{:?}", found.notes);
    let in_front = [b"#!/bin/sh\nexit\n", zip.as_slice()].concat();
    let found = all(in_front, None);
    assert!(found.whole());
    assert_eq!(found.files()["a"], b"abc");
}

#[test]
fn a_password_is_asked_for_and_checked_before_anything_is_told() {
    for name in [
        "old-password.zip",
        "aes256.zip",
        "password.7z",
        "names.7z",
        "rar4-password.rar",
        "rar5-password.rar",
        "rar5-names.rar",
    ] {
        let without = all(archive(name), None);
        assert_eq!(without.end, Some(Err(Fault::PasswordNeeded)), "{name}");
        assert_eq!(without.items.len(), 0);
        for wrong in ["", "Secret", "secret "] {
            let found = all(archive(name), Some(wrong));
            assert_eq!(
                found.end,
                Some(Err(Fault::PasswordWrong)),
                "{name} {wrong:?}"
            );
            assert_eq!(found.items.len(), 0);
        }
    }
}

/// Changes and cuts every archive in thousands of ways. Nothing may panic, and nothing may be whole
/// that is not the same as before.
#[test]
fn no_change_makes_it_fall_over() {
    let names = TREES
        .iter()
        .map(|(name, _)| *name)
        // Making the key again every time would take minutes. The fuzzing does that.
        .filter(|name| !name.contains("rar4-password") && !name.contains("rar5-names"))
        .chain(["joliet.iso", "twice.gz", "holes-pax.tar"]);
    let mut random = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = |below: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        usize::try_from(random % below as u64).expect("it is below a size")
    };
    for name in names {
        let whole = archive(name);
        for round in 0..60 {
            let mut bytes = whole.clone();
            // The headers are where the traps are, and they are at the start or the end.
            for _ in 0..=next(4) {
                let near = next(bytes.len().min(700));
                let at = match next(3) {
                    0 => near,
                    1 => bytes.len() - 1 - near,
                    _ => next(bytes.len()),
                };
                bytes[at] = match next(4) {
                    0 => 0,
                    1 => 0xff,
                    2 => bytes[at] ^ 1 << next(8),
                    _ => bytes[next(whole.len())],
                };
            }
            if round % 3 == 0 {
                bytes.truncate(next(whole.len()));
            }
            for task in [Task::List, Task::All] {
                let joint = Joint::Cut;
                drop(run(vec![bytes.clone()], joint, task, Some("secret")));
            }
        }
    }
}

/// A folder that is its own parent would never end.
#[test]
fn folders_of_a_disc_that_contain_each_other_are_noticed() {
    let mut disc = archive("ridge.iso");
    let number = |disc: &[u8], at: usize| {
        let bytes = disc[at..at + 4].try_into().expect("it is long enough");
        u32::from_le_bytes(bytes) as usize
    };
    let first = 16 * 2048 + 156;
    let (place, size) = (first + 2, first + 10);
    let mut at = number(&disc, place) * 2048;
    // The first two are the folder itself and the one around it.
    for _ in 0..2 {
        at += usize::from(disc[at]);
    }
    assert_eq!(disc[at + 25] & 2, 2, "it is a folder");
    disc.copy_within(place..size + 8, at + 2);
    let found = run(vec![disc], Joint::Cut, Task::List, None);
    let expected = Fault::damaged("its folders contain each other");
    assert_eq!(found.end, Some(Err(expected)));
}

fn record(key: &str, value: &[u8]) -> Vec<u8> {
    let rest = 1 + key.len() + 1 + value.len() + 1;
    let mut length = rest + 1;
    while length.to_string().len() + rest != length {
        length = length.to_string().len() + rest;
    }
    let mut bytes = format!("{length} {key}=").into_bytes();
    bytes.extend_from_slice(value);
    bytes.push(b'\n');
    bytes
}

fn with_pax(block: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
    Tar::new()
        .entry(b'x', b"PaxHeader", b"", block)
        .file(name, data)
        .done()
}

#[test]
fn pax_records_are_split_by_their_length_not_at_newlines() {
    let tag = b"bplist00\n\x01\n\n\xff";
    let mut block = record("SCHILY.xattr.com.apple.metadata:_kMDItemUserTags", tag);
    block.extend(record("comment", b"first\nsecond\n"));
    block.extend(record("path", b"tree/real.txt"));
    let found = all(with_pax(&block, "plain.txt", b"hello"), None);
    assert!(found.whole(), "{:?}", found.end);
    assert_eq!(found.files()["tree/real.txt"], b"hello");
    let item = &found.items[0].0;
    assert_eq!(
        item.attributes,
        vec![(
            "com.apple.metadata:_kMDItemUserTags".to_owned(),
            tag.to_vec()
        )]
    );
}

#[test]
fn a_record_inside_a_value_is_not_a_record() {
    let mut block = record(
        "comment",
        b"x\n30 path=../../escape\n28 size=0000000000000\n",
    );
    block.extend(record("path", b"safe.txt"));
    let found = all(with_pax(&block, "plain.txt", b"hello"), None);
    assert!(found.whole(), "{:?}", found.end);
    assert_eq!(found.files().keys().collect::<Vec<_>>(), ["safe.txt"]);
    assert_eq!(found.files()["safe.txt"], b"hello");
    let fake = b"x\n21 path=../../escape\n";
    let found = all(with_pax(&record("comment", fake), "plain.txt", b"hi"), None);
    assert!(found.whole(), "{:?}", found.end);
    assert_eq!(found.files().keys().collect::<Vec<_>>(), ["plain.txt"]);
}

#[test]
fn a_size_in_pax_is_used_next_to_a_newline_in_a_value() {
    let mut block = record("size", b"5");
    block.extend(record("comment", b"a\nb"));
    let mut bytes = Tar::new()
        .entry(b'x', b"PaxHeader", b"", &block)
        .entry(b'0', b"plain.txt", b"", b"")
        .file("next.txt", b"more")
        .done();
    let at = 512 + block.len().next_multiple_of(512) + 512;
    let mut data = b"hello".to_vec();
    data.resize(512, 0);
    bytes.splice(at..at, data);
    let found = all(bytes, None);
    assert!(found.whole(), "{:?}", found.end);
    assert_eq!(found.files()["plain.txt"], b"hello");
    assert_eq!(found.files()["next.txt"], b"more");
}

#[test]
fn a_size_after_a_newline_in_a_value_is_not_lost() {
    let mut block = record("comment", b"a\nb");
    block.extend(record("size", b"5"));
    let mut bytes = Tar::new()
        .entry(b'x', b"PaxHeader", b"", &block)
        .entry(b'0', b"plain.txt", b"", b"")
        .done();
    let at = 512 + block.len().next_multiple_of(512) + 512;
    let mut data = b"hello".to_vec();
    data.resize(512, 0);
    bytes.splice(at..at, data);
    let found = all(bytes, None);
    assert!(!found.whole());
    assert!(found.files().is_empty());
}

#[test]
fn pax_records_with_a_wrong_length_are_damage() {
    let long = record("path", b"safe.txt");
    let mut short = long.clone();
    short[..2].copy_from_slice(b"05");
    let mut past = b"9999 path=x\n".to_vec();
    past.extend(record("comment", b"y"));
    let wrong: [&[u8]; 8] = [
        &short,
        &past,
        b"99999999999999999999999999 path=x\n",
        b"18446744073709551615 path=x\n",
        b"0 path=x\n",
        b" path=x\n",
        b"12 path\n",
        b"abc path=x\n",
    ];
    for block in wrong {
        let found = all(with_pax(block, "plain.txt", b"hello"), None);
        assert!(!found.whole(), "{:?}", String::from_utf8_lossy(block));
        assert!(
            found.files().is_empty(),
            "{:?}",
            String::from_utf8_lossy(block)
        );
    }
}

#[test]
fn a_huge_pax_header_is_refused_without_reading_it() {
    let mut head = Tar::new()
        .entry(b'x', b"PaxHeader", b"", b"")
        .file("plain.txt", b"hello")
        .done();
    head[124..135].copy_from_slice(b"77777777777");
    let sum: u32 = head[..512]
        .iter()
        .enumerate()
        .map(|(at, byte)| {
            u32::from(if (148..156).contains(&at) {
                b' '
            } else {
                *byte
            })
        })
        .sum();
    head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let found = all(head, None);
    assert!(!found.whole());
    assert!(found.files().is_empty());
    let block = vec![b'x'; 70 << 20];
    let found = all(with_pax(&block, "plain.txt", b"hello"), None);
    assert!(!found.whole());
    assert!(found.files().is_empty());
}

#[test]
fn changed_pax_headers_never_break_the_reading() {
    let mut block = record("size", b"5");
    block.extend(record("SCHILY.xattr.user.x", b"a\nb"));
    block.extend(record("path", b"tree/real.txt"));
    let mut bytes = Tar::new()
        .entry(b'x', b"PaxHeader", b"", &block)
        .entry(b'0', b"plain.txt", b"", b"")
        .file("next.txt", b"more")
        .done();
    let at = 512 + block.len().next_multiple_of(512) + 512;
    let mut data = b"hello".to_vec();
    data.resize(512, 0);
    bytes.splice(at..at, data);
    let found = all(bytes.clone(), None);
    assert!(found.whole(), "{:?}", found.end);
    for at in 0..2048 {
        for change in [0x01, 0x80, 0xff] {
            let mut changed = bytes.clone();
            changed[at] ^= change;
            drop(all(changed, None));
        }
    }
}

/// A header with the mark of ustar (1), of GNU (2) or with none (0).
fn header(kind: u8, name: &[u8], link: &[u8], data: &[u8], mark: u8) -> Vec<u8> {
    let mut head = [0; 512];
    head[..name.len()].copy_from_slice(name);
    head[100..107].copy_from_slice(b"0000644");
    head[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
    head[148..156].copy_from_slice(b"        ");
    head[156] = kind;
    head[157..157 + link.len()].copy_from_slice(link);
    match mark {
        1 => head[257..265].copy_from_slice(b"ustar\x0000"),
        2 => head[257..265].copy_from_slice(b"ustar  \0"),
        _ => {}
    }
    let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
    head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let mut bytes = head.to_vec();
    bytes.extend_from_slice(data);
    bytes.resize(bytes.len().next_multiple_of(512), 0);
    bytes
}

#[test]
fn a_block_without_the_mark_of_tar_is_an_item_and_not_an_extension() {
    let mut bytes = header(b'x', b"a", b"", &record("path", b"p0"), 1);
    bytes.extend(header(b'x', b"b", b"", &record("path", b"v"), 0));
    bytes.extend(header(b'0', b"p0", b"", b"four", 1));
    bytes.extend([0; 1024]);
    let listed = run(vec![bytes.clone()], Joint::Cut, Task::List, None);
    let unpacked = run(vec![bytes], Joint::Cut, Task::All, None);
    let names = |found: &Memory| -> Vec<Vec<u8>> {
        found
            .items
            .iter()
            .map(|(item, ..)| item.name.bytes.clone())
            .collect()
    };
    assert_eq!(names(&listed), names(&unpacked));
    assert_eq!(listed.end, unpacked.end);
}

struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % most as u64).expect("it is small")
    }
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "mixes of hostile headers run in containers and on workers"
)]
fn what_is_listed_is_what_is_unpacked_for_random_mixes_of_headers() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let names: [&[u8]; 4] = [b"p0", b"v", b"f3", b"deep/er"];
    for round in 0..4000 {
        let mut bytes = Vec::new();
        for _ in 0..=dice.below(5) {
            let mark = u8::try_from(dice.below(3)).expect("it is small");
            let name = names[dice.below(4)];
            let other = names[dice.below(4)];
            match dice.below(8) {
                0 => bytes.extend(header(b'x', b"x", b"", &record("path", other), mark)),
                1 => bytes.extend(header(b'x', b"x", b"", &record("linkpath", other), mark)),
                2 => bytes.extend(header(b'L', b"l", b"", other, mark)),
                3 => bytes.extend(header(b'K', b"k", b"", other, mark)),
                4 => bytes.extend(header(b'g', b"g", b"", &record("path", other), mark)),
                5 => bytes.extend(header(b'2', name, other, b"", mark)),
                6 => bytes.extend(header(b'5', b"dir/", b"", b"", mark)),
                _ => bytes.extend(header(b'0', name, b"", b"data", mark)),
            }
        }
        bytes.extend([0; 1024]);
        let listed = run(vec![bytes.clone()], Joint::Cut, Task::List, None);
        let unpacked = run(vec![bytes], Joint::Cut, Task::All, None);
        let seen = |found: &Memory| -> Vec<_> {
            found
                .items
                .iter()
                .map(|(item, ..)| (item.name.bytes.clone(), item.size, item.kind.clone()))
                .collect()
        };
        assert_eq!(seen(&listed), seen(&unpacked), "round {round}");
        assert_eq!(listed.end, unpacked.end, "round {round}");
    }
}

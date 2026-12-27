//! Archives that real programs made. compare/make.sh tells how.

use std::collections::BTreeMap;
use std::fs;

use crate::common::{Desk, answer};

const MOMENT: u64 = 1_614_834_368;

fn lines() -> String {
    let numbers = (0..3000).map(|number| (number * 7919 % 10007).to_string());
    numbers
        .flat_map(|number| ["line ".to_owned(), number, "\n".to_owned()])
        .collect()
}

fn check(name: &str, state: &BTreeMap<String, String>, at: &str) {
    let content = |path: &str| state.get(&format!("{at}{path}")).map(String::as_str);
    assert_eq!(content("docs/a.txt"), Some("hello\n"), "{name}");
    assert_eq!(content("docs/lines.txt"), Some(lines().as_str()), "{name}");
    assert_eq!(content("hard"), Some("hello\n"), "{name}");
    assert_eq!(content("none"), Some(""), "{name}");
    assert_eq!(content("empty/"), Some(""), "{name}");
    assert!(content("noise.bin").is_some(), "{name}");
}

#[test]
fn unpacks_what_real_programs_pack() {
    for name in [
        "deflate.zip",
        "bzip2.zip",
        "LZMA.zip",
        "PPMd.zip",
        "Deflate64.zip",
        "split.zip",
        "lzma2.7z",
        "blocks.7z",
        "one.tar.Z",
        "one.tar.bz2",
        "one.tar.lz",
        "one.tar.lz4",
        "one.tar.lzma",
        "one.tar.xz",
        "one.tar.zst",
        "pax.tar.gz",
    ] {
        let desk = Desk::new();
        desk.real(name);
        let answer = desk.unpack(name);
        // Without the right to create links Windows leaves one out, and says so.
        let without_links = cfg!(windows) && answer.err.contains("does not let you create links");
        assert!(answer.code == 0 || without_links, "{name}: {}", answer.err);
        assert!(answer.out.trim_end().ends_with("tree"), "{}", answer.out);
        let state = desk.state();
        check(name, &state, "tree/");
        if !without_links {
            assert_eq!(state["tree/link"], "-> docs/a.txt", "{name}");
        }
        let modified = fs::metadata(desk.path("tree/docs/a.txt"))
            .and_then(|data| data.modified())
            .unwrap();
        let since = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
        // The formats of DOS keep steps of two seconds.
        assert!(since.as_secs().abs_diff(MOMENT) <= 2, "{name}: {since:?}");
    }
}

#[cfg(unix)]
#[test]
fn keeps_permissions_and_the_time_of_folders() {
    use std::os::unix::fs::PermissionsExt;
    for name in ["deflate.zip", "lzma2.7z", "pax.tar.gz"] {
        let desk = Desk::new();
        desk.real(name);
        assert_eq!(desk.unpack(name).code, 0);
        let mode = |path: &str| {
            let data = fs::metadata(desk.path(path)).unwrap();
            data.permissions().mode() & 0o777
        };
        assert_eq!(mode("tree/bin/run"), 0o755, "{name}");
        assert_eq!(mode("tree/docs/a.txt"), 0o640, "{name}");
        for folder in ["tree", "tree/docs"] {
            let modified = fs::metadata(desk.path(folder)).unwrap().modified().unwrap();
            let since = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
            assert_eq!(since.as_secs(), MOMENT, "{name} {folder}");
        }
    }
}

#[test]
fn unpacks_discs() {
    let desk = Desk::new();
    desk.real("joliet.iso");
    assert_eq!(desk.unpack("joliet.iso").code, 0);
    check("joliet.iso", &desk.state(), "joliet/");
    let desk = Desk::new();
    desk.real("ridge.iso");
    let answer = desk.unpack("ridge.iso");
    assert!(answer.code == 0 || cfg!(windows), "{}", answer.err);
    check("ridge.iso", &desk.state(), "ridge/");
}

#[test]
fn finds_all_parts_from_any_of_them() {
    for start in ["cut.7z.001", "cut.7z.002", "cut.7z.003"] {
        let desk = Desk::new();
        for part in ["cut.7z.001", "cut.7z.002", "cut.7z.003"] {
            desk.real(part);
        }
        let answer = desk.unpack(start);
        assert!(answer.code == 0 || cfg!(windows), "{}", answer.err);
        check(start, &desk.state(), "tree/");
    }
}

#[test]
fn passwords_open_what_they_should() {
    for name in ["old-password.zip", "aes256.zip", "password.7z", "names.7z"] {
        let desk = Desk::new();
        desk.real(name);
        let without = desk.unpack(name);
        assert_eq!(without.code, 1, "{name}");
        assert!(without.err.contains("it has a password"), "{}", without.err);
        desk.put("wrong", b"not it\n");
        let wrong = desk.run(&["unpack", "--password-file", "wrong", name]);
        assert_eq!(wrong.code, 1, "{name}");
        assert!(wrong.err.contains("the password is wrong"), "{}", wrong.err);
        assert!(!wrong.err.contains("not it"));
        let wrong = desk.run(&["test", "--password-file", "wrong", name]);
        assert_eq!(wrong.code, 3, "{name}");
        assert!(!desk.path("tree").exists());

        let right = answer(
            desk.command()
                .env("TWINECUT_PASSWORD", "secret")
                .args(["unpack", name]),
        );
        assert!(right.code == 0 || cfg!(windows), "{name}: {}", right.err);
        check(name, &desk.state(), "tree/");
        desk.put("right", b"secret\r\nmore\n");
        let test = desk.run(&["test", "--password-file", "right", name]);
        assert_eq!(test.code, 0, "{name}: {}", test.err);
    }
}

#[test]
fn a_single_compressed_file_gets_the_name_without_the_ending() {
    let desk = Desk::new();
    desk.real("twice.gz");
    assert_eq!(desk.unpack("twice.gz").code, 0);
    assert_eq!(desk.state()["twice"], "hello\nhello\n");
}

#[test]
fn puts_the_holes_back_into_a_file() {
    let desk = Desk::new();
    desk.real("holes-pax.tar");
    assert_eq!(desk.unpack("holes-pax.tar").code, 0);
    let holes = fs::read(desk.path("holes")).unwrap();
    assert_eq!(holes.len(), 3 << 20);
    assert!(holes.starts_with(b"start\0"));
    assert_eq!(&holes[2_000_000..2_000_004], b"end\0");
}

#[test]
fn unpacks_rar_from_the_disk() {
    let desk = Desk::new();
    for name in [
        "rar5-links.rar",
        "volumes.part1.rar",
        "volumes.part2.rar",
        "volumes.part3.rar",
        "oldvolumes.rar",
        "oldvolumes.r00",
        "oldvolumes.r01",
        "rar5-password.rar",
    ] {
        desk.real(name);
    }
    for name in ["rar5-links.rar", "volumes.part2.rar", "oldvolumes.r01"] {
        let answer = desk.unpack(name);
        assert_eq!(answer.code, 0, "{name}: {}", answer.err);
    }
    let state = desk.state();
    for folder in ["tree", "tree 2", "tree 3"] {
        assert_eq!(state[&format!("{folder}/docs/a.txt")], "hello\n");
        assert_eq!(state[&format!("{folder}/docs/lines.txt")].len(), 29_668);
    }
    let answer = desk.unpack("rar5-password.rar");
    assert_eq!(answer.code, 1);
    assert!(
        answer.err.contains("a RAR with a password"),
        "{}",
        answer.err
    );
    assert!(!answer.err.contains("damaged: "), "{}", answer.err);
}

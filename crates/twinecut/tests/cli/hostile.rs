//! Archives that want something else than to be unpacked.

use crate::common::Desk;
use crate::make::{Tar, Zip, gzip};

/// Unpacks into a folder of its own and makes sure that nothing around it changed.
fn unpack(archive: &[u8]) -> (Desk, crate::common::Answer) {
    let desk = Desk::new();
    std::fs::create_dir(desk.path("in")).expect("the desk works");
    desk.put("in/a.archive", archive);
    desk.put("treasure", b"mine");
    let answer = desk.run(&["unpack", "in/a.archive"]);
    let state = desk.state();
    assert_eq!(state["treasure"], "mine");
    let outside: Vec<_> = state
        .keys()
        .filter(|name| !name.starts_with("in/") && *name != "treasure")
        .collect();
    assert!(outside.is_empty(), "{outside:?}");
    let hidden: Vec<_> = state
        .keys()
        .filter(|name| name.contains(".twine"))
        .collect();
    assert!(hidden.is_empty(), "{hidden:?}");
    (desk, answer)
}

#[test]
fn a_path_that_leads_out_is_left_out() {
    for name in ["../treasure", "a/../../treasure", "a/b/../../../treasure"] {
        for archive in [
            Zip::new()
                .file(name, b"stolen")
                .file("good", b"good")
                .done(),
            Tar::new()
                .file(name, b"stolen")
                .file("good", b"good")
                .done(),
        ] {
            let (desk, answer) = unpack(&archive);
            assert_eq!(answer.code, 1, "{name}");
            assert!(answer.err.contains("it points outside"), "{}", answer.err);
            assert!(answer.err.contains(name), "{}", answer.err);
            assert_eq!(desk.state()["in/good"], "good");
        }
    }
}

#[test]
fn a_path_from_the_root_starts_in_the_folder_instead() {
    let root = if cfg!(windows) {
        "C:/treasure"
    } else {
        "/treasure"
    };
    let archive = Zip::new().file(root, b"copy").file("b", b"b").done();
    let (desk, answer) = unpack(&archive);
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert!(answer.err.contains("is now treasure"), "{}", answer.err);
    assert_eq!(desk.state()["in/a/treasure"], "copy");
}

#[test]
fn backslashes_of_windows_do_not_lead_out_either() {
    let archive = Zip::new()
        .made_on(0, "..\\..\\treasure", b"stolen", 0)
        .made_on(0, "docs\\good", b"good", 0)
        .done();
    let (desk, answer) = unpack(&archive);
    assert_eq!(answer.code, 1);
    assert_eq!(desk.state()["in/docs/good"], "good");
}

#[test]
fn nothing_is_written_through_a_link() {
    let desk = Desk::new();
    let far = desk.path("far");
    std::fs::create_dir(&far).unwrap();
    let far = far.to_str().unwrap().replace('\\', "/");
    for target in [far.as_str(), "..", "../far"] {
        for archive in [
            Tar::new()
                .link("door", target)
                .file("door/stolen", b"x")
                .done(),
            Zip::new()
                .link("door", target)
                .file("door/stolen", b"x")
                .done(),
            Tar::new()
                .link("door", target)
                .hard_link("copy", "door/treasure")
                .file("other", b"")
                .done(),
        ] {
            let (inner, answer) = unpack(&archive);
            assert_eq!(answer.code, 1, "{target}");
            let links: Vec<_> = inner
                .state()
                .into_values()
                .filter(|content| content.starts_with("->"))
                .collect();
            assert!(links.is_empty(), "{links:?}");
        }
    }
    assert_eq!(desk.names(), ["far/"]);
}

#[cfg(unix)]
#[test]
fn links_within_the_folder_stay_and_the_others_go() {
    let archive = Tar::new()
        .file("a/file", b"content")
        .link("a/good", "file")
        .link("a/up", "../b/x")
        .link("a/out", "../../treasure")
        .link("a/root", "/etc/passwd")
        .link("a/round", "good/../../../treasure")
        .link("b/x", "../a/file")
        .done();
    let (desk, answer) = unpack(&archive);
    let state = desk.state();
    assert_eq!(answer.code, 1);
    assert_eq!(state["in/a/a/good"], "-> file");
    assert_eq!(state["in/a/a/up"], "-> ../b/x");
    assert_eq!(state["in/a/b/x"], "-> ../a/file");
    for name in ["a/out", "a/root", "a/round"] {
        assert!(!state.contains_key(&format!("in/a/{name}")));
        assert!(
            answer
                .err
                .contains(&format!("left out {name}: it points outside"))
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_needs_the_folder_around_it_gets_one() {
    // On its own it would point to whatever stands next to the archive.
    let alone = Tar::new().link("treasure-too", "treasure").done();
    let (desk, answer) = unpack(&alone);
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert_eq!(desk.state()["in/a/treasure-too"], "-> treasure");

    let up = Tar::new().file("x/f", b"").link("x/l", "../y").done();
    let (desk, _) = unpack(&up);
    assert_eq!(desk.state()["in/a/x/l"], "-> ../y");
}

#[test]
fn a_hard_link_only_reaches_what_came_out_of_the_archive() {
    let archive = Tar::new()
        .file("a", b"content")
        .hard_link("b", "a")
        .hard_link("c", "../treasure")
        .hard_link("d", "/etc/passwd")
        .done();
    let (desk, answer) = unpack(&archive);
    assert_eq!(answer.code, 1);
    assert_eq!(desk.state()["in/a/b"], "content");
    assert_eq!(
        answer.err.matches("another name of").count(),
        2,
        "{}",
        answer.err
    );
}

#[test]
fn devices_and_pipes_are_left_out_by_name() {
    let archive = Tar::new()
        .entry(b'3', b"disk", b"", b"")
        .entry(b'6', b"pipe", b"", b"")
        .file("file", b"")
        .done();
    let (desk, answer) = unpack(&archive);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("left out disk: it is a device"));
    assert!(answer.err.contains("left out pipe: it is a pipe"));
    assert_eq!(desk.names(), ["in/", "in/a.archive", "in/file", "treasure"]);
}

#[test]
fn nothing_that_exists_is_replaced() {
    let desk = Desk::new();
    desk.put("a.zip", &Zip::new().file("a.txt", b"new").done());
    desk.put("a.txt", b"old");
    std::fs::create_dir(desk.path("b")).unwrap();
    desk.put("b.zip", &Zip::new().file("1", b"1").file("2", b"2").done());
    for _ in 0..2 {
        for archive in ["a.zip", "b.zip"] {
            let answer = desk.unpack(archive);
            assert_eq!(answer.code, 0, "{archive}: {}", answer.err);
        }
    }
    let state = desk.state();
    assert_eq!(state["a.txt"], "old");
    assert_eq!(state["a 2.txt"], "new");
    assert_eq!(state["a 3.txt"], "new");
    assert!(state.contains_key("b/") && !state.contains_key("b/1"));
    assert_eq!(state["b 2/1"], "1");
    assert_eq!(state["b 3/2"], "2");
}

#[test]
fn two_files_with_the_same_name_are_both_kept() {
    let archive = Zip::new()
        .file("d/x.txt", b"first")
        .file("d/x.txt", b"second")
        .done();
    let (desk, answer) = unpack(&archive);
    let state = desk.state();
    assert_eq!(answer.code, 0);
    assert_eq!(state["in/d/x.txt"], "first");
    assert_eq!(state["in/d/x 2.txt"], "second");
    assert!(answer.err.contains("d/x.txt is now d/x 2.txt"));
}

#[test]
fn names_that_differ_in_capitals_are_both_kept() {
    let archive = Zip::new().file("d/A", b"1").file("d/a", b"2").done();
    let (desk, _) = unpack(&archive);
    let mut contents: Vec<_> = desk
        .state()
        .into_iter()
        .filter(|(name, _)| name.starts_with("in/d/") && name != "in/d/")
        .map(|(_, content)| content)
        .collect();
    contents.sort();
    assert_eq!(contents, ["1", "2"]);
}

#[test]
fn files_that_share_their_bytes_are_a_bomb() {
    let archive = Zip::new().file("a", b"0000000000").once_more_as("b").done();
    let (desk, answer) = unpack(&archive);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("zip bomb"), "{}", answer.err);
    assert_eq!(desk.names(), ["in/", "in/a.archive", "treasure"]);
}

#[test]
fn what_says_that_it_becomes_huge_is_refused_before_it_starts() {
    let mut archive = Zip::new();
    for name in ["a", "b", "c"] {
        archive = archive.file(name, b"x").that_says(4_000_000_000);
    }
    let (desk, answer) = unpack(&archive.done());
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("--large"), "{}", answer.err);
    assert_eq!(desk.names(), ["in/", "in/a.archive", "treasure"]);
}

#[test]
fn a_file_cannot_be_larger_or_smaller_than_the_list_says() {
    for size in [1, 100] {
        let archive = Zip::new().file("a", b"0000000000").that_says(size).done();
        let (desk, answer) = unpack(&archive);
        assert_eq!(answer.code, 1);
        assert!(answer.err.contains("than it says"), "{}", answer.err);
        assert_eq!(desk.names(), ["in/", "in/a.archive", "treasure"]);
    }
}

#[test]
fn compression_in_compression_ends_somewhere() {
    let mut bytes = b"x".to_vec();
    for _ in 0..10 {
        bytes = gzip(&bytes);
    }
    let (_, answer) = unpack(&bytes);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("too many times"), "{}", answer.err);
}

#[test]
fn a_name_cannot_write_on_the_terminal() {
    let archive = Zip::new()
        .file("../\u{1b}[2Jgone\u{202e}txt.exe\nfake: line", b"")
        .file("ok", b"")
        .done();
    let (_, answer) = unpack(&archive);
    assert!(!answer.err.contains(['\u{1b}', '\u{202e}']));
    assert_eq!(answer.err.lines().count(), 1, "{}", answer.err);
}

#[test]
fn rubbish_is_no_archive() {
    for rubbish in [
        &b""[..],
        b"PK",
        b"PK\x03\x04",
        b"PK\x05\x06",
        b"7z\xbc\xaf\x27\x1c",
        b"Rar!\x1a\x07\x00",
        b"Rar!\x1a\x07\x01\x00",
        b"hello world, this is only text",
        &vec![0; 4096],
        &vec![0xff; 70_000],
    ] {
        let (desk, answer) = unpack(rubbish);
        assert_eq!(answer.code, 1);
        assert_eq!(answer.out, "");
        assert_eq!(desk.names(), ["in/", "in/a.archive", "treasure"]);
    }
}

#[test]
fn what_does_not_fit_on_this_system_is_named_and_the_rest_comes_out() {
    let desk = Desk::new();
    let deep = format!("{}end", "a/".repeat(2000));
    let entry = |name: &str| {
        let mut record = format!(" path={name}\n");
        let mut length = record.len();
        length += (length + 4).to_string().len();
        record.insert_str(0, &length.to_string());
        record
    };
    let archive = Tar::new()
        .file("taken", b"a file")
        .file("taken/inside", b"it cannot be here")
        .entry(b'5', b"taken/", b"", b"")
        .entry(b'x', b"extra", b"", entry(&deep).as_bytes())
        .file("deep", b"x")
        .file("good", b"good")
        .done();
    desk.put("a.tar", &archive);
    let answer = desk.unpack("a.tar");
    assert_eq!(answer.code, 1, "{}", answer.err);
    assert!(
        answer.err.contains("left out taken/inside"),
        "{}",
        answer.err
    );
    assert!(answer.err.contains("left out taken/:"), "{}", answer.err);
    assert!(answer.err.contains("too deep"), "{}", answer.err);
    let state = desk.state();
    assert_eq!(state["a/good"], "good");
    assert_eq!(state["a/taken"], "a file");
}

#[test]
fn a_folder_that_may_not_be_written_is_said_and_stays_as_it_was() {
    let desk = Desk::new();
    desk.put("a.zip", &Zip::new().file("a", b"x").done());
    desk.put("file", b"no folder");
    let answer = desk.run(&["unpack", "--to", "file", "a.zip"]);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("cannot be written"), "{}", answer.err);
    assert_eq!(desk.names(), ["a.zip", "file"]);
}

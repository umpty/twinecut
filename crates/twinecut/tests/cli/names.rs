//! Names in old character sets, and names that not every system takes.

use crate::common::Desk;
use crate::make::Zip;

const JAPANESE: &[u8] = b"\x93\xfa\x96{\x8c\xea\x82\xcc\x83e\x83X\x83g\x83t\x83@\x83C\x83\x8b.txt";

#[test]
fn old_names_come_out_right_without_a_question() {
    let desk = Desk::new();
    // Made on Windows with Japanese, German, Russian and Chinese settings.
    let german = Zip::new()
        .file(b"M\x84rchen/\x9aber die Stra\xe1e.txt", b"")
        .file(b"M\x84rchen/Gr\x94\xe1e.txt", b"")
        .file(b"M\x84rchen/Fr\x81hling.txt", b"");
    let russian = Zip::new()
        .file(
            b"\x84\xae\xaa\xe3\xac\xa5\xad\xe2\xeb/\x8e\xe2\xe7\xf1\xe2.txt",
            b"",
        )
        .file(
            b"\x84\xae\xaa\xe3\xac\xa5\xad\xe2\xeb/\x8f\xa8\xe1\xec\xac\xae.txt",
            b"",
        );
    let chinese = Zip::new()
        .file(
            b"\xb9\xa4\xd7\xf7\xb1\xa8\xb8\xe6/\xb5\xda\xd2\xbb\xbc\xbe\xb6\xc8.txt",
            b"",
        )
        .file(
            b"\xb9\xa4\xd7\xf7\xb1\xa8\xb8\xe6/\xd7\xdc\xbd\xe1\xce\xc4\xb5\xb5.txt",
            b"",
        );
    let japanese = Zip::new().file(JAPANESE, b"");
    for (archive, name) in [
        (japanese, "日本語のテストファイル.txt"),
        (german, "Märchen/Über die Straße.txt"),
        (russian, "Документы/Отчёт.txt"),
        (chinese, "工作报告/第一季度.txt"),
    ] {
        desk.put("a.zip", &archive.done());
        let answer = desk.unpack("a.zip");
        assert_eq!(answer.code, 0, "{}", answer.err);
        assert!(
            desk.state().contains_key(name),
            "{name}: {:?}",
            desk.names()
        );
    }
}

#[test]
fn what_is_not_clear_is_asked_and_can_be_answered() {
    let desk = Desk::new();
    desk.put("a.zip", &Zip::new().file(b"\xc4\xe3.txt", b"x").done());
    let answer = desk.unpack("a.zip");
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("--charset"), "{}", answer.err);
    assert_eq!(desk.names(), ["a.zip"]);
    let answer = desk.run(&["unpack", "--charset", "GB18030", "a.zip"]);
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert!(desk.path("你.txt").exists());
    let answer = desk.run(&["unpack", "--charset", "nonsense", "a.zip"]);
    assert_eq!(answer.code, 2);
    assert!(answer.err.contains("shift_jis"));
}

#[test]
fn names_that_windows_refuses_are_changed_there_and_nowhere_else() {
    let desk = Desk::new();
    let archive = Zip::new()
        .file("d/con.txt", b"1")
        .file("d/what?.txt", b"2")
        .file("d/dot.", b"3")
        .done();
    desk.put("a.zip", &archive);
    let answer = desk.unpack("a.zip");
    assert_eq!(answer.code, 0, "{}", answer.err);
    let names = desk.names();
    if cfg!(windows) {
        assert_eq!(
            names,
            ["a.zip", "d/", "d/con_.txt", "d/dot_", "d/what_.txt"]
        );
        assert!(answer.err.contains("d/dot. is now d/dot_"));
    } else {
        assert_eq!(names, ["a.zip", "d/", "d/con.txt", "d/dot.", "d/what?.txt"]);
        assert!(answer.err.is_empty(), "{}", answer.err);
    }
}

#[test]
fn a_name_that_is_too_long_is_cut_and_said() {
    let desk = Desk::new();
    let long = format!("d/{}.txt", "x".repeat(300));
    desk.put("a.zip", &Zip::new().file(&long, b"content").done());
    let answer = desk.unpack("a.zip");
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert!(answer.err.contains("is now d/xxx"), "{}", answer.err);
    let state = desk.state();
    let (name, content) = state.iter().find(|(name, _)| name.contains("xxx")).unwrap();
    assert_eq!(name.rsplit('.').next(), Some("txt"));
    assert_eq!(content, "content");
}

#[test]
fn paths_may_be_longer_than_windows_once_allowed() {
    let desk = Desk::new();
    let folder = "a folder with quite a long name/".repeat(20);
    desk.put(
        "a.zip",
        &Zip::new().file(format!("{folder}f"), b"deep").done(),
    );
    let answer = desk.unpack("a.zip");
    assert_eq!(answer.code, 0, "{}", answer.err);
    let result = std::path::Path::new(answer.out.trim_end()).to_owned();
    let deep = result.parent().unwrap().join(format!("{folder}f"));
    let deep = deep.canonicalize().unwrap_or(deep);
    assert_eq!(std::fs::read(deep).unwrap(), b"deep");
}

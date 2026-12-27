//! Options, output and exit codes.

use crate::common::Desk;
use crate::make::{Tar, Zip};

fn two() -> Vec<u8> {
    Zip::new()
        .file("docs/one.txt", b"one")
        .file("docs/deep/two.txt", b"two")
        .file("three", b"three")
        .done()
}

#[test]
fn one_thing_stands_by_itself_and_more_get_a_folder() {
    let desk = Desk::new();
    desk.put("photos.zip", &two());
    desk.put("single.zip", &Zip::new().file("x/y", b"").done());
    let answer = desk.unpack("photos.zip");
    assert_eq!((answer.code, answer.err.as_str()), (0, ""));
    assert!(answer.out.trim_end().ends_with("photos"));
    assert_eq!(desk.unpack("single.zip").code, 0);
    assert!(desk.path("x/y").exists());
    assert_eq!(desk.run(&["unpack", "--folder", "single.zip"]).code, 0);
    assert!(desk.path("single/x/y").exists());
}

#[test]
fn takes_out_one_file_or_folder() {
    for (name, archive) in [
        ("a.zip", two()),
        (
            "a.tar",
            Tar::new()
                .file("docs/one.txt", b"one")
                .file("docs/deep/two.txt", b"two")
                .file("three", b"three")
                .done(),
        ),
    ] {
        let desk = Desk::new();
        desk.put(name, &archive);
        let one = desk.run(&["unpack", "--only", "docs/one.txt", name]);
        assert_eq!(one.code, 0, "{}", one.err);
        assert_eq!(desk.names(), [name, "one.txt"]);
        let folder = desk.run(&["unpack", "--only", "docs/deep/", name]);
        assert_eq!(folder.code, 0, "{}", folder.err);
        assert_eq!(desk.state()["deep/two.txt"], "two");
        let none = desk.run(&["unpack", "--only", "docs/on", name]);
        assert_eq!(none.code, 1);
        assert!(none.err.contains("docs/on is not in it"), "{}", none.err);
    }
}

#[test]
fn another_folder_can_be_chosen_and_must_exist() {
    let desk = Desk::new();
    desk.put("a.zip", &two());
    std::fs::create_dir(desk.path("there")).unwrap();
    assert_eq!(desk.run(&["unpack", "--to", "there", "a.zip"]).code, 0);
    assert!(desk.path("there/a/three").exists());
    let answer = desk.run(&["unpack", "--to", "nowhere", "a.zip"]);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("nowhere"));
}

#[test]
fn json_tells_the_same_as_the_text() {
    let desk = Desk::new();
    let archive = Zip::new().file("../out", b"").file("in", b"12345").done();
    desk.put("a.zip", &archive);
    let answer = desk.run(&["unpack", "--json", "a.zip"]);
    assert_eq!(answer.code, 1);
    let line: serde_json::Value = serde_json::from_str(&answer.out).unwrap();
    assert_eq!(line["archive"], "a.zip");
    assert_eq!(line["files"], 1);
    assert_eq!(line["bytes"], 5);
    assert_eq!(line["left_out"][0]["name"], "../out");
    assert_eq!(line["error"], serde_json::Value::Null);

    let answer = desk.run(&["list", "--json", "a.zip"]);
    let lines: Vec<serde_json::Value> = answer
        .out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1]["name"], "in");
    assert_eq!(lines[1]["kind"], "file");
    assert_eq!(lines[1]["size"], 5);
    assert_eq!(lines[1]["mode"], 0o644);

    let answer = desk.run(&["unpack", "--json", "missing.zip"]);
    let line: serde_json::Value = serde_json::from_str(&answer.out).unwrap();
    assert!(line["error"].is_string() && line["path"].is_null());
}

#[test]
fn the_list_shows_what_is_inside() {
    let desk = Desk::new();
    let archive = Tar::new()
        .file("docs/one.txt", &[b'x'; 2048])
        .link("link", "docs/one.txt")
        .done();
    desk.put("a.tar", &archive);
    let answer = desk.run(&["list", "a.tar"]);
    assert_eq!(answer.code, 0);
    assert!(answer.out.contains("2.0 KiB") && answer.out.contains("  docs/one.txt"));
    assert!(answer.out.contains("link -> docs/one.txt"));
    assert_eq!(desk.names(), ["a.tar"]);
}

#[test]
fn quiet_leaves_only_errors() {
    let desk = Desk::new();
    desk.put("a.zip", &two());
    let answer = desk.run(&["unpack", "--quiet", "a.zip"]);
    assert_eq!((answer.code, answer.out + &answer.err), (0, String::new()));
    desk.put("b.zip", &Zip::new().file("../x", b"").done());
    let answer = desk.run(&["unpack", "--quiet", "b.zip"]);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("left out ../x"));
}

#[test]
fn one_bad_archive_does_not_stop_the_others() {
    let desk = Desk::new();
    desk.put("bad.zip", b"PK\x03\x04");
    desk.put("good.zip", &Zip::new().file("good", b"").done());
    let answer = desk.run(&["unpack", "missing.zip", "bad.zip", "good.zip"]);
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("missing.zip") && answer.err.contains("bad.zip"));
    assert!(desk.path("good").exists());
}

#[test]
fn test_has_a_code_for_damage_and_one_for_not_knowing() {
    let desk = Desk::new();
    desk.put("good.zip", &two());
    desk.put("text.zip", b"only text");
    desk.put("bad.zip", &Zip::new().file("a", b"abc").that_says(9).done());
    let good = desk.run(&["test", "good.zip"]);
    assert_eq!((good.code, good.out.as_str()), (0, "good.zip: whole\n"));
    assert_eq!(desk.run(&["test", "bad.zip"]).code, 1);
    assert_eq!(desk.run(&["test", "text.zip"]).code, 3);
    assert_eq!(desk.run(&["test", "missing.zip"]).code, 3);
    assert_eq!(desk.run(&["test", "missing.zip", "bad.zip"]).code, 3);
    assert_eq!(desk.names(), ["bad.zip", "good.zip", "text.zip"]);
}

#[test]
fn an_empty_archive_is_whole_and_says_that_it_is_empty() {
    let desk = Desk::new();
    desk.put("a.zip", &Zip::new().done());
    let answer = desk.unpack("a.zip");
    assert_eq!((answer.code, answer.out.as_str()), (0, ""));
    assert!(answer.err.contains("nothing to unpack"), "{}", answer.err);
    assert_eq!(desk.names(), ["a.zip"]);
}

#[test]
fn help_and_wrong_usage() {
    let desk = Desk::new();
    let help = desk.run(&["--help"]);
    assert_eq!(help.code, 0);
    assert!(help.out.contains("Exit codes"));
    let version = desk.run(&["--version"]);
    assert_eq!(
        version.out,
        format!("twinecut {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(desk.run(&["unpack"]).code, 2);
    assert_eq!(desk.run(&["unpak", "a.zip"]).code, 2);
    let completions = desk.run(&["completions", "bash"]);
    assert!(completions.out.contains("twinecut"));
    for page in ["unpack", "list", "test"] {
        let man = desk.run(&["man", page]);
        assert_eq!(man.code, 0);
        assert!(man.out.contains(".SH"));
    }
}

#[test]
fn a_password_file_that_cannot_be_used_is_an_error() {
    let desk = Desk::new();
    desk.put("a.zip", &two());
    desk.put("empty", b"");
    for file in ["empty", "missing"] {
        let answer = desk.run(&["unpack", "--password-file", file, "a.zip"]);
        assert_eq!(answer.code, 1);
        assert!(answer.err.contains("password"), "{}", answer.err);
    }
    assert_eq!(desk.names(), ["a.zip", "empty"]);
}

#[test]
fn the_reading_process_does_nothing_for_anybody_else() {
    let desk = Desk::new();
    let answer = desk.run(&[twinecut_core::archive::READER]);
    assert_eq!(answer.code, 1);
    assert_eq!(answer.out, "");
}

#[test]
fn the_list_names_what_is_no_file_and_what_has_a_password() {
    let desk = Desk::new();
    for name in ["pax.tar.gz", "aes256.zip", "names.7z", "mac.zip"] {
        desk.real(name);
    }
    let pipe = Tar::new().entry(b'6', b"pipe", b"", b"").done();
    desk.put("pipe.tar", &pipe);
    let answer = desk.run(&["list", "pax.tar.gz", "aes256.zip", "names.7z", "pipe.tar"]);
    assert_eq!(answer.code, 1);
    for part in [
        "pax.tar.gz:\n",
        "tree/bin/\n",
        "tree/link -> docs/a.txt",
        "pipe  (",
        "2021-03-04 05:06",
        "tree/docs/a.txt  (password)",
    ] {
        assert!(answer.out.contains(part), "{part}: {}", answer.out);
    }
    let needs = "names.7z: it has a password";
    assert!(answer.err.contains(needs), "{}", answer.err);
    let answer = desk.run(&["list", "--json", "pax.tar.gz", "mac.zip", "pipe.tar"]);
    let mut kinds: Vec<_> = answer
        .out
        .lines()
        .map(|line| serde_json::from_str(line).expect("it is JSON"))
        .map(|line: serde_json::Value| line["kind"].as_str().expect("it has a kind").to_owned())
        .collect();
    kinds.sort();
    kinds.dedup();
    let expected = [
        "attributes",
        "file",
        "folder",
        "link",
        "same file",
        "special",
    ];
    assert_eq!(kinds, expected);
}

#[test]
fn a_reader_that_stops_reading_is_no_error() {
    let desk = Desk::new();
    desk.real("pax.tar.gz");
    let mut child = desk
        .command()
        .args(["list", "pax.tar.gz"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, b"");
}

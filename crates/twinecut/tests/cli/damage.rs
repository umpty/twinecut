//! Archives that are not whole.

use std::fs;

use crate::common::Desk;
use crate::make::{Tar, Zip, gzip};

/// Every kind of archive cut off anywhere has to be refused, and must leave nothing behind.
#[test]
fn a_cut_archive_is_never_whole() {
    for name in [
        "deflate.zip",
        "bzip2.zip",
        "LZMA.zip",
        "lzma2.7z",
        "blocks.7z",
        "one.tar.bz2",
        "one.tar.xz",
        "one.tar.lz",
        "one.tar.lz4",
        "one.tar.zst",
        "pax.tar.gz",
        "twice.gz",
    ] {
        let desk = Desk::new();
        let whole = fs::read(desk.real(name)).unwrap();
        fs::remove_file(desk.path(name)).unwrap();
        // Two streams behind each other are whole after the first.
        let gap = if name == "twice.gz" {
            whole.len() / 2
        } else {
            0
        };
        let step = whole.len() / 9;
        let cuts = (1..9).map(|part| part * step).chain([
            whole.len() - 1,
            whole.len() - 4,
            whole.len() - 9,
        ]);
        for cut in cuts.filter(|cut| *cut != gap) {
            let file = format!("cut.{name}");
            desk.put(&file, &whole[..cut]);
            let answer = desk.unpack(&file);
            assert_eq!(answer.code, 1, "{name} cut at {cut}: {}", answer.err);
            assert!(answer.out.is_empty() && !answer.err.is_empty());
            let tested = desk.run(&["test", &file]);
            assert_ne!(tested.code, 0, "{name} cut at {cut}");
            assert_eq!(desk.names(), [file.as_str()], "{name} cut at {cut}");
            fs::remove_file(desk.path(&file)).unwrap();
        }
    }
}

#[test]
fn a_changed_byte_is_noticed_wherever_there_is_a_checksum() {
    let desk = Desk::new();
    let zip = Zip::new().file("a", &[7; 5000]).done();
    let archives = ["lzma2.7z", "pax.tar.gz", "one.tar.zst"]
        .map(|name| (name, fs::read(desk.real(name)).unwrap()));
    for (name, whole) in archives.into_iter().chain([("stored.zip", zip)]) {
        for part in 1..8 {
            let mut changed = whole.clone();
            // Far enough from the lists at the end of zip and 7z, where names can change unnoticed.
            let at = whole.len() / 2 * part / 9 + 60;
            changed[at] ^= 0x40;
            desk.put(name, &changed);
            let answer = desk.run(&["test", name]);
            assert_ne!(answer.code, 0, "{name} at {at}");
        }
    }
}

#[test]
fn a_tar_that_ends_between_two_files_is_not_whole() {
    let desk = Desk::new();
    let tar = Tar::new().file("a", b"a").file("b", b"b").done();
    desk.put("a.tar", &tar[..1024]);
    let answer = desk.unpack("a.tar");
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("it ends early"), "{}", answer.err);
    // The compression around it shows that nothing was cut off.
    desk.put("b.tar.gz", &gzip(&tar[..1024]));
    let answer = desk.unpack("b.tar.gz");
    assert_eq!(answer.code, 0);
    assert!(answer.err.contains("no mark for its end"), "{}", answer.err);
}

#[test]
fn what_is_left_of_a_damaged_archive_can_be_kept() {
    let desk = Desk::new();
    let mut zip = Zip::new()
        .file("good", b"good")
        .file("bad", b"original")
        .file("last", b"last")
        .done();
    let at = zip.windows(8).position(|part| part == b"original").unwrap();
    zip[at] ^= 1;
    desk.put("a.zip", &zip);
    let answer = desk.unpack("a.zip");
    assert_eq!(answer.code, 1);
    assert!(answer.err.contains("bad: it is damaged: its checksum"));
    assert_eq!(desk.names(), ["a.zip"]);

    let answer = desk.run(&["unpack", "--keep-damaged", "a.zip"]);
    let state = desk.state();
    assert_eq!(answer.code, 1);
    assert_eq!(state["a (damaged)/good"], "good");
    assert_eq!(state["a (damaged)/last"], "last");
    assert!(!state.contains_key("a (damaged)/bad"));
    assert!(state.contains_key("a (damaged)/bad.damaged"));
}

#[test]
fn the_archive_stays_when_something_went_wrong() {
    let desk = Desk::new();
    let whole = fs::read(desk.real("deflate.zip")).unwrap();
    desk.put("deflate.zip", &whole[..whole.len() / 2]);
    let answer = desk.run(&["unpack", "--trash", "deflate.zip"]);
    assert_eq!(answer.code, 1);
    assert_eq!(desk.names(), ["deflate.zip"]);

    // Also when all could be read, but not all could be created.
    desk.put("a.tar", &Tar::new().file("a", b"").link("b", "/x").done());
    let answer = desk.run(&["unpack", "--trash", "--keep-damaged", "a.tar"]);
    assert_eq!(answer.code, 1);
    assert!(desk.path("a.tar").exists());
}

/// Only here is the trash in a folder that a test can choose.
#[cfg(target_os = "linux")]
#[test]
fn the_archive_goes_to_the_trash_when_all_went_well() {
    let desk = Desk::new();
    let home = tempfile::tempdir().unwrap();
    desk.put("a.zip", &Zip::new().file("a", b"a").done());
    let answer = crate::common::answer(
        desk.command()
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path().join("data"))
            .args(["unpack", "--trash", "a.zip"]),
    );
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert_eq!(desk.names(), ["a"]);
}

#[test]
fn a_missing_part_is_named() {
    let desk = Desk::new();
    desk.real("cut.7z.001");
    desk.real("cut.7z.003");
    let answer = desk.unpack("cut.7z.001");
    assert_eq!(answer.code, 1);
    let answer = desk.unpack("cut.7z.003");
    assert!(
        answer
            .err
            .contains("a part in front of cut.7z.003 is missing"),
        "{}",
        answer.err
    );
}

#[cfg(unix)]
#[test]
fn stopping_leaves_nothing_behind() {
    use std::io::Read;
    let desk = Desk::new();
    // The same file again and again, 300 MB together.
    let tar = Tar::new().file("a", &vec![1; 100_000]).done();
    let member = gzip(&tar[..99_840]);
    desk.put("a.tar.gz", &member.repeat(3000));
    let mut child = desk
        .command()
        .args(["unpack", "a.tar.gz"])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let things = || fs::read_dir(desk.path(".")).unwrap().count();
    while things() < 2 && child.try_wait().unwrap().is_none() {
        assert!(started.elapsed().as_secs() < 300);
        std::thread::yield_now();
    }
    let pid = child.id().to_string();
    let killed = std::process::Command::new("kill")
        .args(["-INT", &pid])
        .status();
    assert!(killed.unwrap().success());
    let code = child.wait().unwrap().code();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    // On a fast machine the damaged archive can be finished before the signal arrives.
    assert!(matches!(code, Some(130 | 1)), "{code:?} {err}");
    assert_eq!(desk.names(), ["a.tar.gz"]);
}

/// What was begun has to go also when it may not be changed any more.
#[test]
fn a_damaged_archive_with_a_locked_folder_leaves_nothing_behind() {
    let desk = Desk::new();
    let whole = Tar::new()
        .locked_folder("locked/")
        .locked_folder("locked/inner/")
        .file("locked/inner/a", b"a")
        .file("locked/b", &[b'b'; 5000])
        .done();
    desk.put("a.tar", &whole);
    let answer = desk.unpack("a.tar");
    assert_eq!(answer.code, 0, "{}", answer.err);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["locked/inner", "locked"] {
            let path = desk.path(name);
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o555, "{name}");
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(path, mode).unwrap();
        }
    }
    fs::remove_dir_all(desk.path("locked")).unwrap();
    // It breaks off in the middle of the last file.
    desk.put("a.tar", &whole[..whole.len() - 4000]);
    let answer = desk.unpack("a.tar");
    assert_eq!(answer.code, 1);
    assert_eq!(desk.names(), ["a.tar"]);
    let answer = desk.run(&["unpack", "--keep-damaged", "a.tar"]);
    assert_eq!(answer.code, 1, "{}", answer.err);
}

#[test]
fn what_is_whole_of_a_cut_rar_is_kept_and_no_cut_file_is_called_whole() {
    let names = [
        "rar4.rar",
        "rar5.rar",
        "rar4-solid.rar",
        "rar5-solid.rar",
        "rar/sound4.rar",
        "rar/text4.rar",
    ];
    for name in names {
        let desk = Desk::new();
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/archives");
        let whole = fs::read(from.join(name)).unwrap();
        desk.put("cut.rar", &whole);
        assert_eq!(desk.unpack("cut.rar").code, 0, "{name}");
        let wanted: std::collections::BTreeMap<_, _> = desk
            .state()
            .into_iter()
            .filter(|(key, _)| key != "cut.rar")
            .map(|(key, value)| (key.trim_start_matches("cut/").to_owned(), value))
            .collect();
        let mut most = 0;
        for percent in (30..100).step_by(5) {
            let desk = Desk::new();
            desk.put("cut.rar", &whole[..whole.len() * percent / 100]);
            let plain = desk.unpack("cut.rar");
            assert_eq!(plain.code, 1, "{name} at {percent}");
            assert_eq!(desk.names(), ["cut.rar"], "{name} at {percent}");
            let kept = desk.run(&["unpack", "--keep-damaged", "cut.rar"]);
            assert_eq!(kept.code, 1, "{name} at {percent}");
            let mut found = 0;
            for (key, value) in desk.state() {
                let Some(key) = key.strip_prefix("cut (damaged)/") else {
                    continue;
                };
                if key.is_empty() || key.ends_with('/') || key.ends_with(".damaged") {
                    continue;
                }
                assert_eq!(wanted.get(key), Some(&value), "{name} at {percent}: {key}");
                found += 1;
            }
            most = most.max(found);
        }
        assert!(most > 0, "{name} keeps nothing");
    }
}

#[test]
fn a_zip_with_an_empty_end_record_in_front_of_content_is_damaged() {
    let desk = Desk::new();
    let mut zip = Zip::new().file("a", &[7; 3000]).done();
    let end = zip.len() - 22;
    zip[end + 8..end + 20].fill(0);
    desk.put("a.zip", &zip);
    let answer = desk.unpack("a.zip");
    assert_eq!(answer.code, 1, "{}", answer.err);
    assert!(answer.err.contains("it is damaged"), "{}", answer.err);
    assert_ne!(desk.run(&["test", "a.zip"]).code, 0);
    let empty = [b"PK\x05\x06".as_slice(), &[0; 18]].concat();
    desk.put("b.zip", &empty);
    assert_eq!(desk.run(&["test", "b.zip"]).code, 0);
}

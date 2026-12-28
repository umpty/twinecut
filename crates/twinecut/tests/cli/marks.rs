//! The mark of a download, and the attributes of files.

#[cfg(any(target_os = "macos", windows))]
mod download {
    use crate::common::Desk;
    use crate::make::{Tar, Zip};
    use std::path::Path;

    #[cfg(target_os = "macos")]
    const MARK: &str = "0083;65000000;Safari;6E2A5A0C-0000-4000-8000-000000000000";
    #[cfg(windows)]
    const MARK: &str = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.org/\r\n";

    #[cfg(target_os = "macos")]
    fn mark(file: &Path) {
        xattr::set(file, "com.apple.quarantine", MARK.as_bytes()).expect("the desk works");
    }

    #[cfg(target_os = "macos")]
    fn read(file: &Path) -> Option<String> {
        let mark = xattr::get(file, "com.apple.quarantine").expect("the desk works");
        mark.map(|mark| String::from_utf8(mark).expect("the desk works"))
    }

    #[cfg(windows)]
    fn stream(file: &Path) -> std::path::PathBuf {
        format!("{}:Zone.Identifier", file.display()).into()
    }

    #[cfg(windows)]
    fn mark(file: &Path) {
        std::fs::write(stream(file), MARK).expect("the desk works");
    }

    #[cfg(windows)]
    fn read(file: &Path) -> Option<String> {
        std::fs::read_to_string(stream(file)).ok()
    }

    #[test]
    fn everything_from_a_download_is_marked_as_one() {
        for archive in [
            Zip::new()
                .file("app/run", b"x")
                .file("app/in/deep", b"x")
                .done(),
            Tar::new()
                .file("app/run", b"x")
                .file("app/in/deep", b"x")
                .done(),
        ] {
            let desk = Desk::new();
            let file = desk.put("a.archive", &archive);
            mark(&file);
            let answer = desk.unpack("a.archive");
            assert_eq!(answer.code, 0, "{}", answer.err);
            for file in ["app/run", "app/in/deep"] {
                assert_eq!(read(&desk.path(file)).as_deref(), Some(MARK), "{file}");
            }
            if cfg!(target_os = "macos") {
                for folder in ["app", "app/in"] {
                    assert_eq!(read(&desk.path(folder)).as_deref(), Some(MARK), "{folder}");
                }
            }
        }
    }

    #[test]
    fn a_folder_for_the_archive_and_a_file_that_may_not_be_written_are_marked_too() {
        let desk = Desk::new();
        let archive = Zip::new()
            .made_on(3, "locked", b"x", 0o100_444)
            .made_on(0, "hidden", b"x", 3)
            .done();
        let file = desk.put("a.zip", &archive);
        mark(&file);
        assert_eq!(desk.unpack("a.zip").code, 0);
        for file in ["a/locked", "a/hidden"] {
            assert_eq!(read(&desk.path(file)).as_deref(), Some(MARK), "{file}");
        }
        if cfg!(target_os = "macos") {
            assert_eq!(read(&desk.path("a")).as_deref(), Some(MARK));
        }
    }

    /// macOS looks at the mark of a folder before it starts an application.
    #[cfg(target_os = "macos")]
    #[test]
    fn folders_and_links_of_an_archive_are_marked_too() {
        let desk = Desk::new();
        let archive = Tar::new()
            .entry(b'5', b"app/empty/", b"", b"")
            .file("app/run", b"x")
            .link("app/link", "run")
            .hard_link("app/same", "app/run")
            .done();
        mark(&desk.put("a.tar", &archive));
        let answer = desk.unpack("a.tar");
        assert_eq!(answer.code, 0, "{}", answer.err);
        for path in ["app/empty", "app/link", "app/same"] {
            assert_eq!(read(&desk.path(path)).as_deref(), Some(MARK), "{path}");
        }
    }

    #[test]
    fn what_was_not_downloaded_is_not_marked() {
        let desk = Desk::new();
        desk.put("a.zip", &Zip::new().file("a", b"x").done());
        assert_eq!(desk.unpack("a.zip").code, 0);
        assert_eq!(read(&desk.path("a")), None);
    }
}

/// An archive cannot take the mark away by bringing one of its own.
#[cfg(target_os = "macos")]
#[test]
fn an_archive_cannot_set_the_mark_itself() {
    use crate::common::Desk;
    use crate::make::Tar;
    let record = |key: &str, value: &str| {
        let length = key.len() + value.len() + 3;
        let digits = (length + 2).to_string().len();
        format!("{} {key}={value}\n", length + digits)
    };
    let extra = [
        record("SCHILY.xattr.com.apple.quarantine", "0000;0;;"),
        record("SCHILY.xattr.user.color", "red"),
    ]
    .concat();
    let desk = Desk::new();
    let archive = Tar::new()
        .entry(b'x', b"extra", b"", extra.as_bytes())
        .file("a", b"x")
        .done();
    desk.put("a.tar", &archive);
    let answer = desk.unpack("a.tar");
    assert_eq!(answer.code, 0, "{}", answer.err);
    let get = |name| xattr::get(desk.path("a"), name).unwrap();
    assert_eq!(get("com.apple.quarantine"), None);
    assert_eq!(get("user.color").as_deref(), Some(&b"red"[..]));
}

#[cfg(target_os = "macos")]
#[test]
fn what_macos_keeps_next_to_a_file_comes_back() {
    use crate::common::Desk;
    use std::process::Command;
    let desk = Desk::new();
    std::fs::create_dir(desk.path("app")).unwrap();
    let file = desk.put("app/file", b"content");
    xattr::set(&file, "user.color", b"red").unwrap();
    xattr::set(&file, "com.apple.ResourceFork", b"some resources").unwrap();
    let finder = [b"TEXTttxt".as_slice(), &[0; 24]].concat();
    xattr::set(&file, "com.apple.FinderInfo", &finder).unwrap();
    let packed = Command::new("/usr/bin/ditto")
        .args([
            "-c",
            "-k",
            "--sequesterRsrc",
            "--keepParent",
            "app",
            "a.zip",
        ])
        .current_dir(desk.path("."))
        .status();
    assert!(packed.unwrap().success());
    let packed = Command::new("/usr/bin/tar")
        .args(["-czf", "a.tar.gz", "app"])
        .current_dir(desk.path("."))
        .status();
    assert!(packed.unwrap().success());
    for archive in ["a.zip", "a.tar.gz"] {
        std::fs::remove_dir_all(desk.path("app")).unwrap();
        let answer = desk.unpack(archive);
        assert_eq!(answer.code, 0, "{}", answer.err);
        assert_eq!(answer.out.trim_end().rsplit('/').next(), Some("app"));
        let get = |name| xattr::get(&file, name).unwrap().unwrap_or_default();
        assert_eq!(get("user.color"), b"red", "{archive}");
        assert_eq!(
            get("com.apple.ResourceFork"),
            b"some resources",
            "{archive}"
        );
        assert_eq!(get("com.apple.FinderInfo"), finder, "{archive}");
        let names = desk.names();
        assert!(
            !names
                .iter()
                .any(|name| name.contains("MACOSX") || name.contains("._"))
        );
    }
}

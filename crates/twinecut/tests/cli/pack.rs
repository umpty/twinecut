//! Making archives.

use std::fs;
use std::process::Command;

use crate::common::{Answer, Desk, answer};

/// Numbers without a pattern that a compression would find.
fn scramble(at: u32) -> u32 {
    let mixed = (at ^ at >> 16).wrapping_mul(0x045D_9F3B);
    let mixed = (mixed ^ mixed >> 16).wrapping_mul(0x045D_9F3B);
    mixed ^ mixed >> 16
}

fn desk() -> Desk {
    let desk = Desk::new();
    fs::create_dir_all(desk.path("tree/docs/empty")).expect("the desk works");
    desk.put("tree/docs/a.txt", b"hello\n");
    desk.put("tree/docs/lines.txt", &b"line after line\n".repeat(9000));
    desk.put("tree/none", b"");
    let noise: Vec<u8> = (0..200_000_u32)
        .map(|at| scramble(at).to_be_bytes()[0])
        .collect();
    desk.put("tree/noise.bin", &noise);
    desk.put("tree/größe 你.txt", b"x");
    desk.put("tree/.DS_Store", b"noise");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        symlink("docs/a.txt", desk.path("tree/link")).expect("the desk works");
        let mode = fs::Permissions::from_mode(0o750);
        fs::set_permissions(desk.path("tree/docs/a.txt"), mode).expect("the desk works");
    }
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_614_834_368);
    let file = fs::File::options()
        .write(true)
        .open(desk.path("tree/docs/a.txt"));
    file.expect("the desk works")
        .set_modified(time)
        .expect("the desk works");
    desk
}

fn with_password(desk: &Desk, arguments: &[&str]) -> Answer {
    let mut command = desk.command();
    answer(command.args(arguments).env("TWINECUT_PASSWORD", "geheim é"))
}

/// Unpacks into a folder of its own and compares it with what was packed.
fn comes_back(desk: &Desk, archive: &str) {
    fs::create_dir(desk.path("back")).expect("the desk works");
    let unpacked = with_password(desk, &["unpack", "--to", "back", archive]);
    assert_eq!(unpacked.code, 0, "{}", unpacked.err);
    let state = desk.state();
    let part = |start: &str| -> Vec<(String, String)> {
        let own = |(name, content): (&String, &String)| {
            let name = name.strip_prefix(start)?;
            Some((name.to_owned(), content.clone()))
        };
        state.iter().filter_map(own).collect()
    };
    let mut before = part("tree/");
    before.retain(|(name, _)| name != ".DS_Store");
    assert_eq!(part("back/tree/"), before, "{archive}");
    let metadata = fs::metadata(desk.path("back/tree/docs/a.txt")).expect("the desk works");
    let time = metadata.modified().expect("the desk works");
    let time = time
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the desk works");
    assert_eq!(time.as_secs(), 1_614_834_368, "{archive}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(metadata.permissions().mode() & 0o777, 0o750);
    }
    fs::remove_dir_all(desk.path("back")).expect("the desk works");
}

#[test]
fn what_is_packed_comes_back() {
    let desk = desk();
    for (format, name) in [("zip", "tree.zip"), ("7z", "tree.7z")] {
        let packed = desk.run(&["pack", "--format", format, "tree"]);
        assert_eq!(packed.code, 0, "{}", packed.err);
        assert!(packed.out.trim_end().ends_with(name), "{}", packed.out);
        comes_back(&desk, name);
        let size = fs::metadata(desk.path(name)).expect("the desk works").len();
        assert!((200_000..205_000).contains(&size), "{name} {size}");
        let packed = with_password(&desk, &["pack", "-o", "locked", "--format", format, "tree"]);
        assert_eq!(packed.code, 0, "{}", packed.err);
        let without = desk.run(&["test", "locked"]);
        assert_eq!(without.code, 3);
        assert!(without.err.contains("it has a password"), "{}", without.err);
        // Only a 7z hides the names.
        let bytes = fs::read(desk.path("locked")).expect("the desk works");
        let shows = bytes.windows(9).any(|nine| nine == b"lines.txt");
        assert_eq!(shows, format == "zip");
        comes_back(&desk, "locked");
        fs::remove_file(desk.path("locked")).expect("the desk works");
    }
    assert_eq!(leftovers(&desk), 0);
}

fn leftovers(desk: &Desk) -> usize {
    let names = desk.names();
    names
        .iter()
        .filter(|name| name.starts_with(".twinecut"))
        .count()
}

#[test]
fn nothing_that_exists_is_replaced_by_an_archive() {
    let desk = desk();
    desk.put("tree.zip", b"mine");
    let packed = desk.run(&["pack", "tree"]);
    assert_eq!(packed.code, 0, "{}", packed.err);
    assert!(packed.out.contains("tree 2.zip"), "{}", packed.out);
    assert_eq!(
        fs::read(desk.path("tree.zip")).expect("the desk works"),
        b"mine"
    );
    let packed = desk.run(&["pack", "--output", "tree.zip", "tree"]);
    assert_eq!(packed.code, 1);
    assert!(packed.err.contains("tree.zip exists"), "{}", packed.err);
    assert_eq!(
        fs::read(desk.path("tree.zip")).expect("the desk works"),
        b"mine"
    );
    assert_eq!(leftovers(&desk), 0);
}

#[test]
fn several_things_go_into_one_archive() {
    let desk = desk();
    let packed = desk.run(&["pack", "--json", "tree/docs", "tree/none"]);
    assert_eq!(packed.code, 0, "{}", packed.err);
    let line: serde_json::Value = serde_json::from_str(&packed.out).expect("the desk works");
    assert_eq!(line["files"], 3);
    assert_eq!(line["bytes"], 144_006);
    let listed = desk.run(&["list", "tree/archive.zip"]);
    for name in ["docs/a.txt", "docs/empty/", "none"] {
        assert!(listed.out.contains(name), "{name}: {}", listed.out);
    }
    // The folder itself, by a name that is not its own.
    let inside = answer(
        desk.command()
            .args(["pack", "."])
            .current_dir(desk.path("tree")),
    );
    assert_eq!(inside.code, 0, "{}", inside.err);
    assert!(desk.path("tree/tree.zip").exists(), "{:?}", desk.names());
}

#[test]
fn what_cannot_be_packed_leaves_nothing() {
    let desk = desk();
    fs::create_dir_all(desk.path("other/tree")).expect("the desk works");
    let before = desk.names();
    for (arguments, code, why) in [
        (&["pack", "missing"][..], 1, "missing cannot be read"),
        (
            &["pack", "tree", "other/tree"],
            1,
            "two of them are called tree",
        ),
        (
            &["pack", "-o", "a.rar", "tree"],
            2,
            "does not end in .zip or .7z",
        ),
        (
            &["pack", "-o", "a.zip", "--format", "7z", "tree"],
            2,
            "no name for a 7z",
        ),
        (&["pack", "-o", "no/a.zip", "tree"], 1, "cannot be written"),
        (&["pack", "--password", "tree"], 1, "no terminal"),
        (&["pack"], 2, "PATH"),
    ] {
        let packed = desk.run(arguments);
        assert_eq!(packed.code, code, "{arguments:?}");
        assert!(packed.err.contains(why), "{}", packed.err);
        assert_eq!(desk.names(), before, "{arguments:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_ends_it_and_a_socket_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let desk = desk();
    let _socket =
        std::os::unix::net::UnixListener::bind(desk.path("tree/socket")).expect("the desk works");
    let packed = desk.run(&["pack", "-o", "a.zip", "tree"]);
    assert_eq!(packed.code, 1);
    assert!(
        packed.err.contains("left out tree/socket"),
        "{}",
        packed.err
    );
    assert!(desk.path("a.zip").exists());
    fs::set_permissions(desk.path("tree/none"), fs::Permissions::from_mode(0o0))
        .expect("the desk works");
    if fs::read(desk.path("tree/none")).is_ok() {
        // The user may read everything.
        return;
    }
    for name in ["b.zip", "b.7z"] {
        // A 7z does not look into an empty file.
        fs::set_permissions(
            desk.path("tree/docs/a.txt"),
            fs::Permissions::from_mode(0o0),
        )
        .expect("the desk works");
        let packed = desk.run(&["pack", "-o", name, "tree"]);
        assert_eq!(packed.code, 1);
        assert!(
            packed.err.contains("a.txt cannot be read"),
            "{}",
            packed.err
        );
        assert!(!desk.path(name).exists());
    }
    let left = fs::read_dir(desk.path(".")).expect("the desk works");
    let hidden = |name: std::ffi::OsString| name.to_string_lossy().starts_with(".twinecut");
    assert!(!left.flatten().any(|entry| hidden(entry.file_name())));
}

/// A program of somebody else has to understand it as well.
#[cfg(target_os = "macos")]
#[test]
fn the_tools_of_the_system_read_it() {
    let desk = desk();
    assert_eq!(desk.run(&["pack", "tree"]).code, 0);
    let unzip = Command::new("/usr/bin/unzip")
        .args(["-tq", "tree.zip"])
        .current_dir(desk.path("."))
        .output()
        .expect("the desk works");
    assert!(unzip.status.success(), "{unzip:?}");
    assert_eq!(desk.run(&["pack", "--format", "7z", "tree"]).code, 0);
    for name in ["tree.zip", "tree.7z"] {
        let tar = Command::new("/usr/bin/tar")
            .args(["-tf", name])
            .current_dir(desk.path("."))
            .output()
            .expect("the desk works");
        let list = String::from_utf8_lossy(&tar.stdout).into_owned();
        assert!(list.contains("tree/docs/lines.txt"), "{name}: {list}");
    }
}

#[test]
fn stopping_leaves_no_archive() {
    if cfg!(windows) {
        // There is no signal to send there.
        return;
    }
    let desk = desk();
    let large: Vec<u8> = (0..30_000_000_u32)
        .map(|at| {
            at.wrapping_mul(at)
                .wrapping_mul(2_654_435_761)
                .to_be_bytes()[0]
        })
        .collect();
    desk.put("tree/large", &large);
    let before = desk.names();
    let mut child = desk
        .command()
        .args(["pack", "--format", "7z", "tree"])
        .spawn()
        .expect("the desk works");
    std::thread::sleep(std::time::Duration::from_millis(400));
    let id = child.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-INT", &id])
            .status()
            .expect("the desk works")
            .success()
    );
    assert_eq!(child.wait().expect("the desk works").code(), Some(130));
    assert_eq!(desk.names(), before);
}

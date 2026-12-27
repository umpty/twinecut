//! Starts itself without rights and with them, and listens to what it can do then.
#![forbid(unsafe_code)]

mod probe;

use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::ScopedJoinHandle;
use std::time::Duration;

use twinecut_system::{End, confined, free_space, rename_new};

/// The argument with which this program is the probe.
const PROBE: &str = "probe";

fn main() -> std::io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some(PROBE) {
        return probe::main();
    }
    many_can_start_at_the_same_time();
    a_confined_process_can_do_nothing_but_talk();
    the_probe_would_notice_every_right();
    a_confined_process_gets_no_more_memory_than_it_may_have();
    a_confined_process_can_be_stopped();
    a_program_that_is_not_there_cannot_be_started();
    a_new_name_never_replaces_anything();
    tells_the_free_space();
    Ok(())
}

fn probe() -> PathBuf {
    std::env::current_exe().expect("this program has a file")
}

/// Hears whether anything leaves a process.
struct Listener {
    tcp: TcpListener,
    udp: UdpSocket,
}

impl Listener {
    fn new() -> Self {
        let listener = Self {
            tcp: TcpListener::bind("127.0.0.1:0").expect("the test works"),
            udp: UdpSocket::bind("127.0.0.1:0").expect("the test works"),
        };
        listener.tcp.set_nonblocking(true).expect("the test works");
        let patience = Some(Duration::from_secs(1));
        listener
            .udp
            .set_read_timeout(patience)
            .expect("the test works");
        listener
    }

    fn ports(&self) -> String {
        let tcp = self.tcp.local_addr().expect("the test works").port();
        let udp = self.udp.local_addr().expect("the test works").port();
        format!("{tcp}\n{udp}")
    }

    /// Whether there was a connection, and whether there was a message.
    fn heard(&self) -> (bool, bool) {
        let message = self.udp.recv_from(&mut [0; 16]).is_ok();
        (self.tcp.accept().is_ok(), message)
    }
}

fn order(folder: &Path, last: &str) -> String {
    let secret = folder.join("secret");
    std::fs::write(&secret, "secret").expect("the desk works");
    format!("{}\n{}\n{last}", secret.display(), folder.display())
}

fn run(folder: &Path, last: &str) -> (String, End) {
    let mut started = confined(&probe(), PROBE, 512 << 20).expect("the desk works");
    started
        .input
        .write_all(order(folder, last).as_bytes())
        .expect("the desk works");
    drop(started.input);
    let mut told = String::new();
    // Stopping the process in the middle is what one of the tests is about.
    drop(started.output.read_to_string(&mut told));
    (told, started.process.wait().expect("the desk works"))
}

fn many_can_start_at_the_same_time() {
    let start = || {
        let folder = tempfile::tempdir().expect("the test works");
        run(folder.path(), "").1
    };
    let ends = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..12).map(|_| scope.spawn(start)).collect();
        let ends = threads.into_iter().map(ScopedJoinHandle::join);
        ends.collect::<Result<Vec<_>, _>>()
    });
    assert_eq!(ends.expect("all of them start"), [End::Success; 12]);
}

fn a_confined_process_can_do_nothing_but_talk() {
    let folder = tempfile::tempdir().expect("the test works");
    let listener = Listener::new();
    let (told, end) = run(folder.path(), &listener.ports());
    assert_eq!(listener.heard(), (false, false), "{told}");
    assert_eq!(told, "done\n");
    assert_eq!(end, End::Success);
    assert!(folder.path().join("secret").exists());
    assert!(!folder.path().join("new").exists());
}

fn the_probe_would_notice_every_right() {
    let folder = tempfile::tempdir().expect("the test works");
    let mut child = Command::new(probe())
        .arg(PROBE)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the test works");
    let listener = Listener::new();
    let order = order(folder.path(), &listener.ports());
    child
        .stdin
        .take()
        .expect("the test works")
        .write_all(order.as_bytes())
        .expect("the test works");
    let told = child.wait_with_output().expect("the test works").stdout;
    let told = String::from_utf8(told).expect("the test works");
    // Linux takes the rights in `confirm`, so there it is confined whoever starts it.
    if cfg!(target_os = "linux") {
        assert_eq!(told, "done\n");
    } else {
        assert!(told.starts_with("not confined"), "{told}");
        assert_eq!(listener.heard(), (true, true));
    }
}

fn a_confined_process_gets_no_more_memory_than_it_may_have() {
    let folder = tempfile::tempdir().expect("the test works");
    let (told, end) = run(folder.path(), "greedy");
    assert!(!told.contains("pieces of memory"), "{told}");
    assert_ne!(end, End::Success);
}

fn a_confined_process_can_be_stopped() {
    let started = confined(&probe(), PROBE, 512 << 20).expect("the test works");
    // It waits for its input, which stays open.
    started.process.stop();
    assert_ne!(
        started.process.wait().expect("the test works"),
        End::Success
    );
}

fn a_program_that_is_not_there_cannot_be_started() {
    assert!(confined(Path::new("/nowhere/program"), PROBE, 1).is_err());
}

fn a_new_name_never_replaces_anything() {
    let folder = tempfile::tempdir().expect("the test works");
    let path = |name: &str| folder.path().join(name);
    std::fs::write(path("a"), "a").expect("the test works");
    std::fs::write(path("b"), "b").expect("the test works");
    std::fs::create_dir(path("c")).expect("the test works");
    std::fs::create_dir(path("d")).expect("the test works");
    for (from, to) in [("a", "b"), ("c", "d"), ("a", "d"), ("c", "b")] {
        let error = rename_new(&path(from), &path(to)).expect_err("the name is taken");
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::AlreadyExists,
            "{from} {to}"
        );
    }
    rename_new(&path("a"), &path("e")).expect("the test works");
    rename_new(&path("c"), &path("f")).expect("the test works");
    assert!(path("e").is_file() && path("f").is_dir() && !path("a").exists());
}

fn tells_the_free_space() {
    assert!(free_space(&std::env::temp_dir()).expect("the test works") > 0);
    assert!(free_space(Path::new("/nowhere at all")).is_err());
}

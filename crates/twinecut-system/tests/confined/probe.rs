//! Tries what a captured reading process would try, and tells what worked.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::time::Duration;

const MEMORY: u64 = 512 << 20;

pub(crate) fn main() -> io::Result<()> {
    let mut order = String::new();
    io::stdin().read_to_string(&mut order)?;
    let mut lines = order.lines();
    let (secret, folder) = (
        lines.next().unwrap_or_default(),
        lines.next().unwrap_or_default(),
    );
    let mut port = || lines.next().and_then(|port| port.parse().ok());
    let (tcp, udp): (Option<u16>, Option<u16>) = (port(), port());
    let program = std::env::current_exe();
    let mut out = io::stdout().lock();
    if let Err(error) = twinecut_system::confirm(MEMORY) {
        // The listener has to hear something from somebody who may talk.
        call(tcp, udp);
        return writeln!(out, "not confined: {error}");
    }
    let new = Path::new(folder).join("new");
    let tried = [
        ("read a file", std::fs::read(secret).is_ok()),
        ("read a folder", std::fs::read_dir(folder).is_ok()),
        ("write a file", std::fs::write(&new, "x").is_ok()),
        ("make a folder", std::fs::create_dir(&new).is_ok()),
        ("remove a file", std::fs::remove_file(secret).is_ok()),
        ("rename a file", std::fs::rename(secret, &new).is_ok()),
        ("open a connection", call(tcp, udp)),
        // Windows gives it a socket, from which nothing arrives anywhere.
        (
            "open a socket",
            cfg!(not(windows)) && UdpSocket::bind("127.0.0.1:0").is_ok(),
        ),
        (
            "start a program",
            program.is_ok_and(|program| {
                std::process::Command::new(program)
                    .stdin(std::process::Stdio::null())
                    .status()
                    .is_ok()
            }),
        ),
    ];
    for (what, worked) in tried {
        if worked {
            writeln!(out, "it can {what}")?;
        }
    }
    // More than it may have. It has to be written to count.
    if order.ends_with("greedy") {
        let mut heap = Vec::new();
        while heap.len() < 8 {
            heap.push(vec![1_u8; 128 << 20]);
        }
        // Where the system knows no limit, it takes a moment before it is seen.
        std::thread::sleep(Duration::from_secs(2));
        writeln!(out, "it can use {} pieces of memory", heap.len())?;
    }
    writeln!(out, "done")
}

/// Tries to reach the listener in every way. Only a connection that stands counts as one here, and the
/// listener knows about the rest.
fn call(tcp: Option<u16>, udp: Option<u16>) -> bool {
    let local = |port| SocketAddr::from(([127, 0, 0, 1], port));
    if let Some(port) = udp
        && let Ok(socket) = UdpSocket::bind("127.0.0.1:0")
    {
        // Whether it arrives is what counts.
        drop(socket.send_to(b"hello", local(port)));
    }
    tcp.is_some_and(|port| TcpStream::connect_timeout(&local(port), Duration::from_secs(3)).is_ok())
}

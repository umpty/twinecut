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
    let program = std::env::current_exe();
    let mut out = io::stdout().lock();
    if let Err(error) = twinecut_system::confirm(MEMORY) {
        return writeln!(out, "not confined: {error}");
    }
    let new = Path::new(folder).join("new");
    let address = SocketAddr::from(([127, 0, 0, 1], 9));
    let tried = [
        ("read a file", std::fs::read(secret).is_ok()),
        ("read a folder", std::fs::read_dir(folder).is_ok()),
        ("write a file", std::fs::write(&new, "x").is_ok()),
        ("make a folder", std::fs::create_dir(&new).is_ok()),
        ("remove a file", std::fs::remove_file(secret).is_ok()),
        ("rename a file", std::fs::rename(secret, &new).is_ok()),
        ("open a connection", connects(&address)),
        ("open a socket", UdpSocket::bind("127.0.0.1:0").is_ok()),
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

/// Refused by the other side still means that something left this process.
fn connects(address: &SocketAddr) -> bool {
    match TcpStream::connect_timeout(address, Duration::from_secs(1)) {
        Ok(_) => true,
        Err(error) => matches!(
            error.kind(),
            io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut
        ),
    }
}

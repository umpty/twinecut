//! What twinecut needs from the operating system and the standard library does not have: a process
//! that may do nothing but talk to the one that started it, and two questions about disks.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(target_os = "macos", feature = "services"))]
pub mod services;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as system;
#[cfg(windows)]
use windows as system;

/// A running process without rights, and the two pipes to it.
pub struct Confined {
    /// What is written here arrives at its standard input.
    pub input: Box<dyn Write + Send>,
    /// What it writes to its standard output.
    pub output: Box<dyn Read + Send>,
    pub process: Process,
}

/// A handle on the process, to stop it from anywhere.
#[derive(Clone)]
pub struct Process(Arc<system::Process>);

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Success,
    /// It was stopped because it took more memory than it may.
    Memory,
    Other,
}

impl Process {
    /// Stops the process at once. Does nothing when it already ended.
    pub fn stop(&self) {
        self.0.stop();
    }

    /// Waits until the process has ended.
    pub fn wait(&self) -> io::Result<End> {
        self.0.wait()
    }
}

/// Starts `program` with one argument in a process that cannot open files, reach the network, start
/// programs or take more than `memory` bytes.
///
/// On Linux the process takes these rights from itself, so the program has to call [`confirm`] before
/// anything else. On every system `confirm` fails when the process has rights it should not have.
pub fn confined(program: &Path, argument: &str, memory: u64) -> io::Result<Confined> {
    system::confined(program, argument, memory)
}

/// Gives up what is left of the rights of this process, and checks that they are gone.
pub fn confirm(memory: u64) -> io::Result<()> {
    system::confirm(memory)
}

/// The bytes that this user can still write to the disk that holds `path`.
pub fn free_space(path: &Path) -> io::Result<u64> {
    system::free_space(path)
}

/// Gives a file or folder another name, and fails when that name is taken.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    system::rename_new(from, to)
}

fn not_confined(what: &str) -> io::Error {
    io::Error::other(format!("this process still has rights: {what}"))
}

//! The parts that macOS and Linux share.

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustix::fs::{CWD, RenameFlags};
use rustix::io::Errno;
use rustix::process::{Resource, Rlimit};

#[cfg(target_os = "linux")]
use crate::linux as own;
#[cfg(target_os = "macos")]
use crate::macos as own;
use crate::{Confined, End, not_confined};

pub(crate) struct Process {
    child: Mutex<Child>,
    too_large: AtomicBool,
}

impl Process {
    pub(crate) fn stop(&self) {
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        // It fails only when the process has ended, which is what was asked for.
        drop(child.kill());
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn stop_for_memory(&self) {
        self.too_large.store(true, Ordering::Relaxed);
        self.stop();
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn memory(&self) -> Option<u64> {
        let child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        own::footprint(child.id())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn has_ended(&self) -> bool {
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        !matches!(child.try_wait(), Ok(None))
    }

    pub(crate) fn wait(&self) -> io::Result<End> {
        // Looking now and then keeps the lock free for whoever wants to stop the process.
        let status = loop {
            let ended = self
                .child
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .try_wait()?;
            match ended {
                Some(status) => break status,
                None => std::thread::sleep(LOOK_EVERY),
            }
        };
        Ok(if status.success() {
            End::Success
        } else if self.too_large.load(Ordering::Relaxed) || status.code() == Some(MEMORY) {
            End::Memory
        } else {
            End::Other
        })
    }
}

const LOOK_EVERY: Duration = Duration::from_millis(1);

/// The exit code of a process that got no memory any more.
const MEMORY: i32 = 77;

pub(crate) fn confined(program: &Path, argument: &str, memory: u64) -> io::Result<Confined> {
    let program = program.canonicalize()?;
    let mut command: Command = own::command(&program, argument);
    let mut child = command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pipes = child.stdin.take().zip(child.stdout.take());
    let (input, output) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
    let process = Arc::new(Process {
        child: Mutex::new(child),
        too_large: AtomicBool::new(false),
    });
    own::watch(&process, memory);
    Ok(Confined {
        input: Box::new(input),
        output: Box::new(output),
        process: crate::Process(process),
    })
}

pub(crate) fn confirm(memory: u64) -> io::Result<()> {
    own::give_up(memory)?;
    // Only a refusal proves something. With the limit below it would fail for another reason.
    let refused = std::fs::read_dir("/usr")
        .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied);
    if !refused {
        return Err(not_confined("it can read folders"));
    }
    // Standard input, output and error are open already. Nothing else can follow.
    limit(Resource::Core, 0)?;
    limit(Resource::Fsize, 0)?;
    limit(Resource::Nofile, 3)
}

pub(crate) fn limit(what: Resource, most: u64) -> io::Result<()> {
    let limit = Rlimit {
        current: Some(most),
        maximum: Some(most),
    };
    match rustix::process::setrlimit(what, limit) {
        // The lock is on already, and it forbids this too.
        Err(Errno::PERM) if cfg!(target_os = "linux") => Ok(()),
        other => Ok(other?),
    }
}

pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    let disk = rustix::fs::statvfs(path)?;
    Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
}

pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Some file systems, mostly those of a network, cannot do it in one step.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => match to.symlink_metadata() {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::rename(from, to),
            Err(error) => Err(error),
        },
        other => Ok(other?),
    }
}

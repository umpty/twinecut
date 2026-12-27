//! macOS: the sandbox that comes with the system.

use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use crate::unix::Process;

/// Everything is forbidden except to start this one program, which takes its own file and the root of
/// the disk, where the loader starts to look for the libraries of the system.
const PROFILE: &str = r#"(version 1)
(deny default)
(allow process-exec (literal (param "PROGRAM")))
(allow file-read* (literal (param "PROGRAM")) (literal "/"))
(allow sysctl-read)
"#;

const LOOK_EVERY: Duration = Duration::from_millis(20);

pub(crate) fn command(program: &Path, argument: &str) -> Command {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    let mut parameter = std::ffi::OsString::from("PROGRAM=");
    parameter.push(program);
    command
        .arg("-D")
        .arg(parameter)
        .args(["-p", PROFILE])
        .arg(program)
        .arg(argument);
    command
}

/// The sandbox has done it all before the program started.
#[expect(
    clippy::unnecessary_wraps,
    reason = "other systems can fail to give up their rights"
)]
pub(crate) fn give_up(_: u64) -> io::Result<()> {
    Ok(())
}

/// macOS has no limit for the memory of a process, so somebody has to look.
pub(crate) fn watch(process: &Arc<Process>, memory: u64) {
    let process = Arc::downgrade(process);
    std::thread::spawn(move || {
        while let Some(process) = process.upgrade() {
            if process.has_ended() {
                break;
            }
            if process.memory().is_some_and(|used| used > memory) {
                process.stop_for_memory();
                break;
            }
            drop(process);
            std::thread::sleep(LOOK_EVERY);
        }
    });
}

#[expect(
    unsafe_code,
    reason = "only a call of the system tells how much memory a process uses"
)]
pub(crate) fn footprint(process: u32) -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    let process = i32::try_from(process).ok()?;
    // SAFETY: the pointer is to memory of exactly the type that this flavor writes.
    let result =
        unsafe { libc::proc_pid_rusage(process, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) };
    // SAFETY: the type holds only integers, for which zeros are valid, and it was zeroed.
    let usage = unsafe { usage.assume_init() };
    (result == 0).then_some(usage.ri_phys_footprint)
}

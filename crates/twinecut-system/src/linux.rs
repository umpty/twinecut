//! Linux: the process takes its own rights away with Landlock and seccomp.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use landlock::{ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr};
use rustix::process::Resource;
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};

use crate::unix::{Process, limit};

/// Room for the program itself, next to what the decoders may take.
const OWN_MEMORY: u64 = 256 << 20;

pub(crate) fn command(program: &Path, argument: &str) -> Command {
    let mut command = Command::new(program);
    command.arg(argument);
    command
}

/// The system keeps the limit by itself.
pub(crate) fn watch(_: &Arc<Process>, _: u64) {}

pub(crate) fn give_up(memory: u64) -> io::Result<()> {
    limit(Resource::As, memory.saturating_add(OWN_MEMORY))?;
    limit(Resource::Nproc, 0)?;
    rustix::thread::set_no_new_privs(true)?;
    // Older kernels lack it. What follows forbids the same, so it is only a second wall.
    let landlock = Ruleset::default()
        .handle_access(AccessFs::from_all(ABI::V5))
        .and_then(|rules| rules.handle_access(AccessNet::from_all(ABI::V5)))
        .and_then(Ruleset::create)
        .and_then(landlock::RulesetCreated::restrict_self);
    drop(landlock);
    filter()
}

/// The calls that reading pipes and using memory take. Every other call fails.
fn filter() -> io::Result<()> {
    let wrong = |error: seccompiler::BackendError| io::Error::other(error.to_string());
    let plain = [
        libc::SYS_read,
        libc::SYS_readv,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_close,
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_sched_yield,
        libc::SYS_getrandom,
        libc::SYS_clock_gettime,
        libc::SYS_sigaltstack,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> =
        plain.into_iter().map(|call| (call, Vec::new())).collect();
    // Memory may not become code.
    let executable = u64::from(libc::PROT_EXEC.unsigned_abs());
    for call in [libc::SYS_mmap, libc::SYS_mprotect] {
        let condition = SeccompCondition::new(
            2,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::MaskedEq(executable),
            0,
        )
        .map_err(wrong)?;
        let rule = SeccompRule::new(vec![condition]).map_err(wrong)?;
        rules.insert(call, vec![rule]);
    }
    let system: TargetArch = std::env::consts::ARCH.try_into().map_err(wrong)?;
    let forbidden = SeccompAction::Errno(libc::EPERM.unsigned_abs());
    let filter =
        SeccompFilter::new(rules, forbidden, SeccompAction::Allow, system).map_err(wrong)?;
    let program: BpfProgram = filter.try_into().map_err(wrong)?;
    seccompiler::apply_filter(&program).map_err(|error| io::Error::other(error.to_string()))
}

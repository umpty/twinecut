//! Windows: an `AppContainer` without any capability, inside a job.
#![expect(
    unsafe_code,
    reason = "the standard library cannot start a process like this"
)]

use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SHARING_VIOLATION, HANDLE,
    HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_FAILED,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    FreeSid, GetTokenInformation, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, TOKEN_QUERY,
    TokenIsAppContainer,
};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, MoveFileExW};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
    WaitForSingleObject,
};

use crate::{Confined, End, not_confined};

const CONTAINER: &str = "umpty.twinecut.reader";
/// `ERROR_ALREADY_EXISTS` as a result of the newer calls.
const KNOWN_ALREADY: i32 = 0x8007_00B7_u32.cast_signed();
const MOST_TRIES: u32 = 100;
const PAUSE: Duration = Duration::from_millis(20);
const PIPE_SIZE: u32 = 1 << 20;
/// What a program returns that Windows could not give any more memory: `STATUS_NO_MEMORY`, and the
/// code with which Rust ends then.
const NO_MEMORY: [u32; 2] = [0xC000_0017, 0xC000_0409];
/// Room for the program itself, next to what the decoders may take.
const OWN_MEMORY: u64 = 256 << 20;

pub(crate) struct Process {
    process: OwnedHandle,
    job: OwnedHandle,
}

impl Process {
    pub(crate) fn stop(&self) {
        // SAFETY: the job is open as long as `self`.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
    }

    pub(crate) fn wait(&self) -> io::Result<End> {
        let process = self.process.as_raw_handle();
        let mut code = 0;
        // SAFETY: the process is open as long as `self`.
        if unsafe { WaitForSingleObject(process, INFINITE) } == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: as above, and `code` lives longer than the call.
        check(unsafe { GetExitCodeProcess(process, &raw mut code) })?;
        Ok(match code {
            0 => End::Success,
            code if NO_MEMORY.contains(&code) => End::Memory,
            _ => End::Other,
        })
    }
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The name of the container, as the system knows it.
struct Container(PSID);

impl Container {
    fn new() -> io::Result<Self> {
        let name = wide(OsStr::new(CONTAINER));
        let mut sid = null_mut();
        // Windows only starts something in a container that it knows, so the first time makes it.
        // SAFETY: the texts end with a zero, no capabilities are allowed, and `sid` lives longer
        // than the call.
        let mut result = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                null(),
                0,
                &raw mut sid,
            )
        };
        if result == KNOWN_ALREADY {
            // SAFETY: the name ends with a zero and `sid` lives longer than the call.
            result =
                unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &raw mut sid) };
        }
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        Ok(Self(sid))
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: it came from the call that says to free it like this, and is freed once.
        unsafe { FreeSid(self.0) };
    }
}

/// A pipe of which the process gets `(theirs)` and we keep the other end.
fn pipe(they_read: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let inherited = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>().try_into().unwrap_or(0),
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: all pointers are to values that live longer than the call.
    check(unsafe {
        CreatePipe(
            &raw mut read,
            &raw mut write,
            &raw const inherited,
            PIPE_SIZE,
        )
    })?;
    // SAFETY: the call succeeded, so both are open handles that nobody else owns.
    let (read, write) = unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    };
    let (theirs, ours) = if they_read {
        (read, write)
    } else {
        (write, read)
    };
    // SAFETY: the handle is open.
    check(unsafe { SetHandleInformation(ours.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) })?;
    Ok((theirs, ours))
}

/// One process, a limit on its memory, and an end when we end.
fn job(memory: u64) -> io::Result<OwnedHandle> {
    // SAFETY: no attributes and no name are allowed.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so this is an open handle that nobody else owns.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.ProcessMemoryLimit =
        usize::try_from(memory.saturating_add(OWN_MEMORY)).unwrap_or(usize::MAX);
    // SAFETY: the pointer and the length are those of a value of the type that this class takes.
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits).try_into().unwrap_or(0),
        )
    })?;
    Ok(job)
}

/// What a process gets besides the usual. The values have to outlive it.
struct Attributes {
    memory: Vec<usize>,
}

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: without a list the call only tells the size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &raw mut size) };
        let mut memory = vec![0_usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: the memory is as large as the call asked for, and aligned for a pointer.
        check(unsafe {
            InitializeProcThreadAttributeList(memory.as_mut_ptr().cast(), count, 0, &raw mut size)
        })?;
        Ok(Self { memory })
    }

    fn add<T: ?Sized>(&mut self, kind: u32, value: &T) -> io::Result<()> {
        // SAFETY: the list was initialized, and the caller keeps the value alive until the process
        // has started.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.memory.as_mut_ptr().cast(),
                0,
                kind as usize,
                std::ptr::from_ref(value).cast::<c_void>(),
                size_of_val(value),
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialized and is freed once.
        unsafe { DeleteProcThreadAttributeList(self.memory.as_mut_ptr().cast()) };
    }
}

pub(crate) fn confined(program: &Path, argument: &str, memory: u64) -> io::Result<Confined> {
    let program = std::path::absolute(program)?;
    let mut tries = 0;
    loop {
        // While another process makes the container for the first time, Windows already says that it
        // exists, but cannot start anything in it yet.
        match start(&program, argument, memory) {
            Err(_) if tries < MOST_TRIES && program.exists() => {
                tries += 1;
                std::thread::sleep(PAUSE);
            }
            result => return result,
        }
    }
}

fn start(program: &Path, argument: &str, memory: u64) -> io::Result<Confined> {
    let container = Container::new()?;
    let rights = SECURITY_CAPABILITIES {
        AppContainerSid: container.0,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let job = job(memory)?;
    let (their_input, input) = pipe(true)?;
    let (their_output, output) = pipe(false)?;
    let handles = [their_input.as_raw_handle(), their_output.as_raw_handle()];
    let jobs = [job.as_raw_handle()];
    let mut attributes = Attributes::new(3)?;
    attributes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &rights)?;
    attributes.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
    attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>().try_into().unwrap_or(0);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.lpAttributeList = attributes.memory.as_mut_ptr().cast();

    let mut line = OsString::from("\"");
    line.push(program);
    line.push("\" ");
    line.push(argument);
    let mut line = wide(&line);
    let program = wide(program.as_os_str());
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    // Windows puts the folder of the container in the place of the first one, which has to be there.
    let mut environment = Vec::new();
    for name in ["LOCALAPPDATA=", "SystemRoot="] {
        let mut variable = OsString::from(name);
        variable.push(&root);
        environment.extend(wide(&variable));
    }
    environment.push(0);
    let folder = wide(&root);

    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: every text ends with a zero, the block of variables with two, and everything that is
    // pointed to lives until the end of this function.
    check(unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            folder.as_ptr(),
            (&raw const startup).cast(),
            &raw mut started,
        )
    })?;
    // SAFETY: the call succeeded, so both are open handles that nobody else owns.
    let process = unsafe {
        drop(OwnedHandle::from_raw_handle(started.hThread));
        OwnedHandle::from_raw_handle(started.hProcess)
    };
    Ok(Confined {
        input: Box::new(File::from(input)),
        output: Box::new(File::from(output)),
        process: crate::Process(Arc::new(Process { process, job })),
    })
}

pub(crate) fn confirm(_: u64) -> io::Result<()> {
    let mut token = null_mut();
    // SAFETY: the handle of the own process is always valid and `token` lives longer than the call.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) })?;
    // SAFETY: the call succeeded, so this is an open handle that nobody else owns.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let (mut contained, mut length) = (0_u32, 0);
    // SAFETY: this class writes one number of 32 bits, for which there is room.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&raw mut contained).cast(),
            4,
            &raw mut length,
        )
    })?;
    if contained == 0 {
        return Err(not_confined("it is in no container"));
    }
    if std::env::var_os("SystemRoot").is_some_and(|root| {
        // Users may write there in some places, a container never.
        File::create(Path::new(&root).join("Temp").join("twinecut")).is_ok()
    }) {
        return Err(not_confined("it can write files"));
    }
    Ok(())
}

pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    let path = wide(path.as_os_str());
    let mut free = 0;
    // SAFETY: the path ends with a zero and `free` lives longer than the call.
    check(unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &raw mut free, null_mut(), null_mut()) })?;
    Ok(free)
}

pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (old, new) = (wide(from.as_os_str()), wide(to.as_os_str()));
    let is = |error: &io::Error, codes: &[u32]| {
        let code = error.raw_os_error();
        codes.iter().any(|known| code == Some(known.cast_signed()))
    };
    let mut tries = 0;
    loop {
        // SAFETY: both paths end with a zero.
        let error = match check(unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0) }) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        if is(&error, &[ERROR_ALREADY_EXISTS]) || to.symlink_metadata().is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        // A program that looks for viruses holds on to new files for a moment.
        if !is(&error, &[ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION]) || tries == MOST_TRIES {
            return Err(error);
        }
        tries += 1;
        std::thread::sleep(PAUSE);
    }
}

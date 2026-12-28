//! Makes archives. What goes in belongs to the user, so this runs with the rights of the user.
//!
//! The archive is written under a hidden name, read back by the process without rights, and only then
//! gets its own name.

mod seven;
mod zip;

use std::cell::RefCell;
use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, BufWriter, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use crate::archive::{Archive, Progress, Settings, Stopper, Watch};
use crate::names::{self, Rules};
use crate::report::Damaged;

/// Files that only say how a window of macOS looked.
const NOISE: &str = ".DS_Store";
const MAX_DEPTH: usize = 200;
const MAX_TRIES: u32 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZip,
}

impl Format {
    pub const ALL: [Self; 2] = [Self::Zip, Self::SevenZip];

    pub fn ending(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZip => "7z",
        }
    }

    /// The format that the name of a file asks for.
    pub fn of(file: &Path) -> Option<Self> {
        let ending = file.extension()?;
        Self::ALL
            .into_iter()
            .find(|format| ending.eq_ignore_ascii_case(format.ending()))
    }
}

/// Why there is no archive.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there is nothing to pack")]
    Nothing,
    #[error("{} cannot be read: {error}", names::shown(path))]
    Read { path: String, error: io::Error },
    #[error("two of them are called {}", names::shown(.0))]
    Twice(String),
    #[error("the name {} cannot be stored in a 7z", names::shown(.0))]
    Name(String),
    #[error("{} is no name for a file", names::shown(.0))]
    BadName(String),
    #[error("{} exists", .0.display())]
    Exists(PathBuf),
    #[error("{} cannot be written: {error}", path.display())]
    Write { path: PathBuf, error: io::Error },
    #[error("the archive did not read back as it should: {0}")]
    Check(String),
    #[error("stopped")]
    Stopped,
}

/// What came of packing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// What an archive cannot hold, such as a socket.
    pub left_out: Vec<String>,
}

/// Where the archive goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Exactly this file, which may not exist yet.
    File(PathBuf),
    /// Into this folder, under the name of what is in it, with a number when that is taken.
    Folder(PathBuf),
    /// Into this folder under this name, to which the ending is added, with a number when that is
    /// taken.
    Named(PathBuf, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Folder,
    Link,
}

/// One thing that goes into the archive.
struct Entry {
    path: PathBuf,
    /// With `/` between its parts, and without one at the end.
    name: Vec<u8>,
    kind: Kind,
    size: u64,
    /// Seconds and nanoseconds since 1970.
    modified: (i64, u32),
    /// The nine permission bits.
    mode: u16,
}

impl Entry {
    fn new(path: PathBuf, name: Vec<u8>, kind: Kind, metadata: &Metadata) -> Self {
        let modified =
            metadata
                .modified()
                .ok()
                .map_or((0, 0), |time| match time.duration_since(UNIX_EPOCH) {
                    Ok(after) => (
                        i64::try_from(after.as_secs()).unwrap_or(0),
                        after.subsec_nanos(),
                    ),
                    Err(before) => (-i64::try_from(before.duration().as_secs()).unwrap_or(0), 0),
                });
        Self {
            path,
            name,
            kind,
            size: metadata.len(),
            modified,
            mode: mode(metadata),
        }
    }

    fn open(&self) -> Result<Box<dyn Read>, Error> {
        if self.kind == Kind::Link {
            let target = fs::read_link(&self.path).map_err(unreadable(&self.path))?;
            return Ok(Box::new(io::Cursor::new(bytes_of(
                target.as_os_str(),
                true,
            ))));
        }
        let file = File::open(&self.path).map_err(unreadable(&self.path))?;
        Ok(Box::new(BufReader::with_capacity(64 << 10, file)))
    }
}

#[cfg(unix)]
fn mode(metadata: &Metadata) -> u16 {
    use std::os::unix::fs::PermissionsExt;
    u16::try_from(metadata.permissions().mode() & 0o777).unwrap_or(0o644)
}

#[cfg(windows)]
fn mode(metadata: &Metadata) -> u16 {
    match (metadata.is_dir(), metadata.permissions().readonly()) {
        (true, _) => 0o755,
        (false, true) => 0o444,
        (false, false) => 0o644,
    }
}

/// The bytes of a name. The separators of a path become `/`.
#[cfg(unix)]
fn bytes_of(name: &std::ffi::OsStr, _is_path: bool) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes().to_vec()
}

#[cfg(windows)]
fn bytes_of(name: &std::ffi::OsStr, is_path: bool) -> Vec<u8> {
    let name = name.to_string_lossy();
    if is_path {
        name.replace('\\', "/").into_bytes()
    } else {
        name.into_owned().into_bytes()
    }
}

fn unreadable(path: &Path) -> impl FnOnce(io::Error) -> Error {
    move |error| Error::Read {
        path: path.display().to_string(),
        error,
    }
}

/// Everything that is packed, folders in front of what is in them.
struct Found {
    entries: Vec<Entry>,
    left_out: Vec<String>,
}

fn find(paths: &[PathBuf]) -> Result<Found, Error> {
    let mut found = Found {
        entries: Vec::new(),
        left_out: Vec::new(),
    };
    let mut names: Vec<Vec<u8>> = Vec::new();
    for path in paths {
        // `.` and `folder/..` have no name of their own.
        let whole = if path.file_name().is_some() {
            path.clone()
        } else {
            path.canonicalize().map_err(unreadable(path))?
        };
        let name = bytes_of(whole.file_name().ok_or(Error::Nothing)?, false);
        let same = |other: &Vec<u8>| other.eq_ignore_ascii_case(&name);
        if names.iter().any(same) {
            return Err(Error::Twice(String::from_utf8_lossy(&name).into_owned()));
        }
        names.push(name.clone());
        add(&mut found, whole, name, 0)?;
    }
    if found.entries.is_empty() {
        return Err(Error::Nothing);
    }
    Ok(found)
}

fn add(found: &mut Found, path: PathBuf, name: Vec<u8>, depth: usize) -> Result<(), Error> {
    let metadata = path.symlink_metadata().map_err(unreadable(&path))?;
    let kind = metadata.file_type();
    let kind = if kind.is_symlink() {
        Kind::Link
    } else if kind.is_dir() {
        Kind::Folder
    } else if kind.is_file() {
        Kind::File
    } else {
        found.left_out.push(path.display().to_string());
        return Ok(());
    };
    if depth > MAX_DEPTH {
        return Err(unreadable(&path)(io::Error::other(
            "it is too deep in folders",
        )));
    }
    let mut inside = Vec::new();
    if kind == Kind::Folder {
        for entry in fs::read_dir(&path).map_err(unreadable(&path))? {
            let entry = entry.map_err(unreadable(&path))?;
            if entry.file_name() != NOISE {
                inside.push((bytes_of(&entry.file_name(), false), entry.path()));
            }
        }
        inside.sort();
    }
    let prefix = name.clone();
    found.entries.push(Entry::new(path, name, kind, &metadata));
    for (part, path) in inside {
        let name = [prefix.as_slice(), b"/", part.as_slice()].concat();
        add(found, path, name, depth + 1)?;
    }
    Ok(())
}

/// Counts what is read, and stops in the middle when that is asked.
#[derive(Clone)]
struct Meter<'a>(Rc<RefCell<Counted<'a>>>);

struct Counted<'a> {
    watch: &'a mut dyn Watch,
    stopper: Stopper,
    progress: Progress,
    /// Why a file could not be read. The libraries only pass on a text.
    trouble: Option<Error>,
}

impl Meter<'_> {
    fn file(&self) {
        self.0.borrow_mut().progress.files += 1;
    }

    fn count(&self, bytes: usize) -> io::Result<()> {
        let mut counted = self.0.borrow_mut();
        counted.progress.bytes += bytes as u64;
        let progress = counted.progress;
        counted.watch.progress(progress);
        if counted.stopper.is_stopped() {
            counted.trouble = Some(Error::Stopped);
            return Err(io::Error::other("stopped"));
        }
        Ok(())
    }

    fn trouble(&self, trouble: Error) -> io::Error {
        let error = io::Error::other(trouble.to_string());
        self.0.borrow_mut().trouble = Some(trouble);
        error
    }
}

/// The content of one entry, which is opened when it is needed and closed at its end.
struct Content<'a> {
    entry: &'a Entry,
    meter: Meter<'a>,
    open: Option<Box<dyn Read>>,
    ended: bool,
    read: u64,
}

impl<'a> Content<'a> {
    fn new(entry: &'a Entry, meter: &Meter<'a>) -> Self {
        Self {
            entry,
            meter: meter.clone(),
            open: None,
            ended: false,
            read: 0,
        }
    }
}

impl Read for Content<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.ended || out.is_empty() {
            return Ok(0);
        }
        if self.open.is_none() {
            let open = self.entry.open();
            self.open = Some(open.map_err(|error| self.meter.trouble(error))?);
            self.meter.file();
        }
        let read = match &mut self.open {
            Some(open) => open
                .read(out)
                .map_err(|error| self.meter.trouble(unreadable(&self.entry.path)(error)))?,
            None => 0,
        };
        if read == 0 {
            self.open = None;
            self.ended = true;
            if self.read < self.entry.size && self.entry.kind == Kind::File {
                let error = io::Error::other("it became shorter while it was packed");
                return Err(self.meter.trouble(unreadable(&self.entry.path)(error)));
            }
        }
        self.read += read as u64;
        // A link has no content that is told when it is read back.
        let counts = self.entry.kind == Kind::File;
        self.meter.count(if counts { read } else { 0 })?;
        Ok(read)
    }
}

/// Removes the unfinished archive, whatever happens.
struct Hidden(Option<PathBuf>);

impl Drop for Hidden {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            // There is nobody to tell any more.
            drop(fs::remove_file(path));
        }
    }
}

/// What to make.
pub struct Order<'a> {
    pub paths: &'a [PathBuf],
    pub target: Target,
    pub format: Format,
    pub password: Option<String>,
    /// The program that reads the archive back.
    pub reader: &'a Path,
}

/// Makes an archive of files and folders. Links are stored as links.
pub fn pack(order: &Order<'_>, watch: &mut dyn Watch, stopper: &Stopper) -> Result<Packed, Error> {
    let found = find(order.paths)?;
    let (folder, name) = place(order)?;
    if let Target::File(file) = &order.target
        && file.symlink_metadata().is_ok()
    {
        return Err(Error::Exists(file.clone()));
    }
    let failed = |error: io::Error| Error::Write {
        path: folder.join(&name),
        error,
    };
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(|error| failed(io::Error::other(error.to_string())))?;
    let hidden = folder.join(format!(".twinecut-{:016x}", u64::from_le_bytes(random)));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&hidden)
        .map_err(failed)?;
    let mut guard = Hidden(Some(hidden.clone()));

    let total = found
        .entries
        .iter()
        .filter(|entry| entry.kind == Kind::File);
    let total = total.map(|entry| entry.size).sum();
    let meter = Meter(Rc::new(RefCell::new(Counted {
        watch: &mut *watch,
        stopper: stopper.clone(),
        progress: Progress {
            total: Some(total),
            ..Progress::default()
        },
        trouble: None,
    })));
    let password = order.password.as_deref();
    let written = match order.format {
        Format::Zip => zip::write(
            BufWriter::with_capacity(256 << 10, file),
            &found.entries,
            password,
            &meter,
        ),
        Format::SevenZip => seven::write(file, &found.entries, password, &meter),
    };
    let progress = {
        let mut counted = meter.0.borrow_mut();
        if let Some(trouble) = counted.trouble.take() {
            return Err(trouble);
        }
        counted.progress
    };
    written.map_err(failed)?.sync_all().map_err(failed)?;
    drop(meter);

    check(&hidden, order, &found.entries, progress.bytes, stopper)?;
    let path = settle(&hidden, &folder, &name, &order.target)?;
    guard.0 = None;
    Ok(Packed {
        path,
        files: progress.files,
        bytes: progress.bytes,
        left_out: found.left_out,
    })
}

/// The folder and the name of the archive.
fn place(order: &Order<'_>) -> Result<(PathBuf, String), Error> {
    let ending = order.format.ending();
    let named = |folder: &Path| {
        if folder == Path::new("") {
            PathBuf::from(".")
        } else {
            folder.to_owned()
        }
    };
    match &order.target {
        Target::File(file) => {
            let name = file
                .file_name()
                .ok_or_else(|| Error::Exists(file.clone()))?;
            let folder = file.parent().map_or_else(|| PathBuf::from("."), named);
            Ok((folder, name.to_string_lossy().into_owned()))
        }
        Target::Named(folder, name) => {
            let inside = names::inside(name, Rules::HERE);
            let same = inside.is_some_and(|inside| inside.parts == [name.as_str()]);
            if !same || name.starts_with('.') {
                return Err(Error::BadName(name.clone()));
            }
            Ok((named(folder), format!("{name}.{ending}")))
        }
        Target::Folder(folder) => {
            let stem = match order.paths {
                [one] => {
                    let whole = one.canonicalize().map_err(unreadable(one))?;
                    let named = if one.file_name().is_some() {
                        one
                    } else {
                        &whole
                    };
                    named
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                }
                _ => None,
            };
            let stem = stem.unwrap_or_else(|| "archive".to_owned());
            Ok((named(folder), format!("{stem}.{ending}")))
        }
    }
}

/// Reads everything back and compares how much it is.
fn check(
    hidden: &Path,
    order: &Order<'_>,
    entries: &[Entry],
    bytes: u64,
    stopper: &Stopper,
) -> Result<(), Error> {
    let settings = Settings {
        password: order.password.clone(),
        large: true,
        ..Settings::default()
    };
    let outcome = Archive::open(hidden, order.reader, stopper.clone())
        .and_then(|mut archive| archive.test(&settings, &mut crate::archive::Silent));
    if stopper.is_stopped() {
        return Err(Error::Stopped);
    }
    let outcome = outcome.map_err(|error| Error::Check(error.to_string()))?;
    if let Some(Damaged { fault, .. }) = outcome.damaged.first() {
        return Err(Error::Check(fault.to_string()));
    }
    let items = entries.iter().filter(|entry| entry.kind != Kind::Folder);
    // What macOS keeps next to a file comes back as attributes, not as content.
    let is_plain = !items.clone().any(|entry| {
        let name = entry.name.rsplit(|byte| *byte == b'/').next();
        name.is_some_and(|name| name.starts_with(b"._"))
    });
    if outcome.files != items.count() as u64 || is_plain && outcome.bytes != bytes {
        return Err(Error::Check("something in it is missing".to_owned()));
    }
    Ok(())
}

/// Gives the archive its name, which never replaces anything.
fn settle(hidden: &Path, folder: &Path, name: &str, target: &Target) -> Result<PathBuf, Error> {
    let mut path = folder.join(name);
    for number in 2..MAX_TRIES {
        match twinecut_system::rename_new(hidden, &path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if matches!(target, Target::File(_)) {
                    return Err(Error::Exists(path));
                }
                path = folder.join(names::numbered(name, number));
            }
            Err(error) => return Err(Error::Write { path, error }),
        }
    }
    Err(Error::Exists(path))
}

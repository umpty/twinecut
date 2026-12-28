//! Writes what comes out of an archive.
//!
//! Everything goes to a hidden folder next to where it will end up, and gets its real name in one step
//! when it is complete. Until then nothing is a link, so no name can lead out of that folder.

use std::collections::HashMap;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::charset::Charset;
use crate::mark::Mark;
use crate::model::{Item, Kind, Moment, RawName};
use crate::names::{self, Inside, Rules, key};
use crate::report::{Left, LeftOut, Renamed};

const PREFIX: &str = ".twinecut-";
const MAX_DEPTH: usize = 200;
/// The longest name, in what the disk counts: UTF-16 units on macOS and Windows, bytes elsewhere.
const MAX_NAME: usize = 255;
const MAX_TRIES: u32 = 10_000;
/// Room that stays free on the disk, as a part of what was free, and at most.
const RESERVE_PART: u64 = 10;
const RESERVE: u64 = 1 << 30;
/// How much is written before the disk is looked at again.
const LOOK_AGAIN: u64 = 32 << 20;

/// Attributes that this system gives itself, and that no archive may set.
#[cfg(unix)]
const OWN_ATTRIBUTES: [&str; 5] = [
    "com.apple.quarantine",
    "com.apple.provenance",
    "com.apple.rootless",
    "com.apple.macl",
    "com.apple.system.Security",
];

/// Why writing had to stop altogether.
#[derive(Debug, thiserror::Error)]
pub enum Trouble {
    #[error("the disk has no room for it")]
    Full,
    #[error("{path} cannot be written: {error}")]
    Write { path: String, error: io::Error },
}

fn trouble(path: &Path) -> impl FnOnce(io::Error) -> Trouble {
    move |error| match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Trouble::Full,
        _ => Trouble::Write {
            path: names::shown(&path.to_string_lossy()),
            error,
        },
    }
}

/// The folder in which an archive is put together. It is removed when it is dropped.
pub struct Place {
    /// Where the result will be.
    into: PathBuf,
    /// The hidden folder.
    hidden: PathBuf,
    mark: Option<Mark>,
    charset: Charset,
    rules: Rules,
    zone: TimeZone,
    /// The permissions that a new file never gets here.
    mask: u32,
    /// Where each name of the archive ended up.
    placed: HashMap<String, PathBuf>,
    folders: Vec<(PathBuf, Option<u16>, Option<SystemTime>)>,
    links: Vec<Link>,
    /// The last number that a name got because it was taken.
    numbers: HashMap<PathBuf, u32>,
    /// Attributes that came in front of what they belong to.
    early: HashMap<String, Vec<(String, Vec<u8>)>>,
    /// Only what is in these is taken, without the folders around it.
    lifted: Vec<String>,
    reserve: u64,
    written: u64,
    looked_at: u64,
    left_out: Vec<LeftOut>,
    renamed: Vec<Renamed>,
    files: u64,
    /// Whether the hidden folder has become the result.
    done: bool,
}

/// A link that is created at the end.
struct Link {
    name: String,
    path: PathBuf,
    target: String,
    modified: Option<SystemTime>,
}

/// What was created, and what was not.
pub struct Finished {
    pub path: Option<PathBuf>,
    pub files: u64,
    pub left_out: Vec<LeftOut>,
    pub renamed: Vec<Renamed>,
}

/// A file that is being written.
pub struct Open {
    file: File,
    path: PathBuf,
    name: String,
    mode: Option<u16>,
    windows: u8,
    modified: Option<SystemTime>,
}

impl Place {
    /// Makes the hidden folder in `into`.
    pub fn new(into: &Path, mark: Option<Mark>, charset: Charset) -> Result<Self, Trouble> {
        let into = into.canonicalize().map_err(trouble(into))?;
        let mut random = [0; 8];
        getrandom::fill(&mut random).map_err(|error| Trouble::Write {
            path: into.display().to_string(),
            error: io::Error::other(error.to_string()),
        })?;
        let hidden = into.join(format!("{PREFIX}{:016x}", u64::from_le_bytes(random)));
        make_private(&hidden).map_err(trouble(&into))?;
        let mut place = Self {
            into,
            hidden,
            mark,
            charset,
            rules: Rules::HERE,
            zone: TimeZone::system(),
            mask: 0,
            placed: HashMap::new(),
            folders: Vec::new(),
            links: Vec::new(),
            numbers: HashMap::new(),
            early: HashMap::new(),
            lifted: Vec::new(),
            reserve: 0,
            written: 0,
            looked_at: 0,
            left_out: Vec::new(),
            renamed: Vec::new(),
            files: 0,
            done: false,
        };
        let free = place.free()?;
        place.reserve = (free / RESERVE_PART).min(RESERVE);
        place.mask = own_mask(&place.hidden).map_err(trouble(&place.into))?;
        Ok(place)
    }

    /// Takes these items out of the folders that they are in.
    pub fn lift(&mut self, names: Vec<String>) {
        self.lifted = names;
    }

    fn free(&self) -> Result<u64, Trouble> {
        twinecut_system::free_space(&self.hidden).map_err(trouble(&self.into))
    }

    /// Fails when so many bytes more would not fit.
    pub fn make_sure_of(&self, bytes: u64) -> Result<(), Trouble> {
        if self.free()?.saturating_sub(self.reserve) < bytes {
            return Err(Trouble::Full);
        }
        Ok(())
    }

    fn leave_out(&mut self, name: &str, why: Left) {
        self.left_out.push(LeftOut {
            name: name.to_owned(),
            why,
        });
    }

    /// The text of a name, and the path for it. `None` when it is left out.
    fn path_for(&mut self, raw: &RawName) -> Result<Option<(String, PathBuf)>, Trouble> {
        let name = names::text(raw, self.charset);
        let shorter = self.without_lifted(&name);
        let Some(Inside { mut parts, changed }) = names::inside(&shorter, self.rules) else {
            self.leave_out(&name, Left::Outside);
            return Ok(None);
        };
        let mut changed = changed;
        if parts.len() > MAX_DEPTH {
            self.leave_out(&name, Left::TooDeep);
            return Ok(None);
        }
        for part in &mut parts {
            changed |= shorten(part, Count::HERE);
        }
        let Some(last) = parts.pop() else {
            return Ok(Some((name, self.hidden.clone())));
        };
        let mut folder = self.hidden.clone();
        for part in &parts {
            folder.push(part);
            let mut made = fs::create_dir(&folder);
            if made.as_ref().is_err_and(is_too_long)
                && let Some(tighter) = tighter(&folder)
            {
                folder = tighter;
                changed = true;
                made = fs::create_dir(&folder);
            }
            match made {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if !folder.symlink_metadata().is_ok_and(|kind| kind.is_dir()) {
                        self.leave_out(&name, Left::Taken);
                        return Ok(None);
                    }
                }
                Err(error) if is_bad_name(&error) => {
                    self.leave_out(&name, Left::BadName);
                    return Ok(None);
                }
                Err(error) => return Err(trouble(&folder)(error)),
                Ok(()) => self.put_mark(&folder.clone()),
            }
        }
        let path = folder.join(last);
        if changed {
            let now = self.shown_path(&path);
            self.renamed.push(Renamed {
                name: name.clone(),
                now,
            });
        }
        Ok(Some((name, path)))
    }

    fn say_renamed(&mut self, name: &str, path: &Path) {
        let now = self.shown_path(path);
        self.renamed.push(Renamed {
            name: name.to_owned(),
            now,
        });
    }

    fn without_lifted(&self, name: &str) -> String {
        let clean = key(name);
        for lifted in &self.lifted {
            if names::is_within(clean, lifted) {
                let around = lifted.rfind('/').map_or(0, |at| at + 1);
                return clean[around..].to_owned();
            }
        }
        name.to_owned()
    }

    fn shown_path(&self, path: &Path) -> String {
        let path = path.strip_prefix(&self.hidden).unwrap_or(path);
        path.to_string_lossy().replace('\\', "/")
    }

    fn put_mark(&mut self, path: &Path) {
        if let Some(mark) = &self.mark
            && mark.put(path).is_err()
        {
            let name = self.shown_path(path);
            self.leave_out(&name, Left::Mark);
        }
    }

    fn moment(&self, moment: Option<Moment>) -> Option<SystemTime> {
        let moment = moment?;
        let mut seconds = moment.seconds;
        if moment.wall {
            // It is what the clock showed there. The same time here is the best guess.
            let wall = Timestamp::from_second(seconds).ok()?;
            let wall = wall.to_zoned_datetime(TimeZone::UTC).datetime();
            seconds = wall
                .to_zoned_datetime(self.zone.clone())
                .ok()?
                .timestamp()
                .as_second();
        }
        let nanoseconds = Duration::from_nanos(moment.nanoseconds.into());
        let whole = Duration::from_secs(seconds.unsigned_abs());
        let epoch = SystemTime::UNIX_EPOCH;
        let whole = if seconds < 0 {
            epoch.checked_sub(whole)
        } else {
            epoch.checked_add(whole)
        };
        whole?.checked_add(nanoseconds)
    }

    /// Makes room for a new item at `path`, or a path next to it when the name is taken.
    fn unused(&mut self, name: &str, path: PathBuf) -> PathBuf {
        if path.symlink_metadata().is_err() {
            return path;
        }
        let own = path.file_name().unwrap_or_default();
        let own = own.to_string_lossy();
        let first = self.numbers.get(&path).map_or(2, |last| last + 1);
        for number in first..MAX_TRIES {
            let other = path.with_file_name(names::numbered(&own, number));
            if other.symlink_metadata().is_err() {
                self.numbers.insert(path.clone(), number);
                let now = self.shown_path(&other);
                self.renamed.push(Renamed {
                    name: name.to_owned(),
                    now,
                });
                return other;
            }
        }
        path
    }

    /// Takes an item that has no content. Returns whether it is a file that has some.
    pub fn take(&mut self, item: &Item) -> Result<Option<Open>, Trouble> {
        if let Kind::Attributes = item.kind {
            self.attributes(item);
            return Ok(None);
        }
        let Some((name, path)) = self.path_for(&item.name)? else {
            return Ok(None);
        };
        if path == self.hidden && item.kind != Kind::Folder {
            self.leave_out(&name, Left::BadName);
            return Ok(None);
        }
        let modified = self.moment(item.modified);
        match &item.kind {
            Kind::Folder => {
                self.folder(item, &name, path, modified)?;
                Ok(None)
            }
            Kind::File => self.file(item, name, path, modified).map(Some),
            Kind::Link(target) => {
                let target = names::text(target, self.charset);
                self.links.push(Link {
                    name,
                    path,
                    target,
                    modified,
                });
                Ok(None)
            }
            Kind::SameFile(target) | Kind::CopyOf(target) => {
                let target = names::text(target, self.charset);
                let copy = matches!(item.kind, Kind::CopyOf(_));
                self.second(&name, path, &target, copy)?;
                Ok(None)
            }
            Kind::Special(what) => {
                self.leave_out(&name, Left::Special(what));
                Ok(None)
            }
            Kind::Attributes => Ok(None),
        }
    }

    fn folder(
        &mut self,
        item: &Item,
        name: &str,
        path: PathBuf,
        modified: Option<SystemTime>,
    ) -> Result<(), Trouble> {
        let mut path = path;
        if path != self.hidden {
            let mut made = fs::create_dir(&path);
            if made.as_ref().is_err_and(is_too_long)
                && let Some(tighter) = tighter(&path)
            {
                self.say_renamed(name, &tighter);
                path = tighter;
                made = fs::create_dir(&path);
            }
            match made {
                Ok(()) => self.put_mark(&path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if !path.symlink_metadata().is_ok_and(|kind| kind.is_dir()) {
                        self.leave_out(name, Left::Taken);
                        return Ok(());
                    }
                }
                Err(error) if is_bad_name(&error) => {
                    self.leave_out(name, Left::BadName);
                    return Ok(());
                }
                Err(error) => return Err(trouble(&path)(error)),
            }
            self.put_attributes(&path, &item.attributes);
        }
        self.folders.push((path.clone(), item.mode, modified));
        self.put_early(name, &path);
        self.placed.insert(key(name).to_owned(), path);
        Ok(())
    }

    fn file(
        &mut self,
        item: &Item,
        name: String,
        path: PathBuf,
        modified: Option<SystemTime>,
    ) -> Result<Open, Trouble> {
        let mut path = self.unused(&name, path);
        let mut made = new_file(&path, item.windows);
        if made.as_ref().is_err_and(is_too_long)
            && let Some(tighter) = tighter(&path)
        {
            path = self.unused(&name, tighter);
            self.say_renamed(&name, &path);
            made = new_file(&path, item.windows);
        }
        let file = match made {
            Err(error) if is_bad_name(&error) => {
                // A name that this disk does not take still has content that somebody wants.
                let plain: String = name
                    .chars()
                    .map(|letter| {
                        if letter.is_ascii_alphanumeric() {
                            letter
                        } else {
                            '_'
                        }
                    })
                    .take(60)
                    .collect();
                let other = path.with_file_name(plain);
                let other = self.unused(&name, other);
                let now = self.shown_path(&other);
                self.renamed.push(Renamed {
                    name: name.clone(),
                    now,
                });
                let file = new_file(&other, item.windows).map_err(trouble(&other))?;
                return Ok(self.opened(file, other, name, item, modified));
            }
            other => other.map_err(trouble(&path))?,
        };
        Ok(self.opened(file, path, name, item, modified))
    }

    fn opened(
        &mut self,
        file: File,
        path: PathBuf,
        name: String,
        item: &Item,
        modified: Option<SystemTime>,
    ) -> Open {
        // The mark goes first: a file without it could be opened while it is still being written.
        self.put_mark(&path);
        self.put_attributes(&path, &item.attributes);
        self.put_early(&name, &path);
        Open {
            file,
            path,
            name,
            mode: item.mode,
            windows: item.windows,
            modified,
        }
    }

    pub fn write(&mut self, open: &mut Open, data: &[u8]) -> Result<(), Trouble> {
        self.written += data.len() as u64;
        if self.written - self.looked_at >= LOOK_AGAIN {
            self.looked_at = self.written;
            if self.free()? < self.reserve {
                return Err(Trouble::Full);
            }
        }
        open.file.write_all(data).map_err(trouble(&open.path))
    }

    /// Finishes a file. One that is damaged says so in its name.
    pub fn close(&mut self, open: Open, whole: bool) -> Result<(), Trouble> {
        let Open {
            file,
            mut path,
            name,
            mode,
            windows,
            modified,
        } = open;
        if let Some(modified) = modified {
            let times = FileTimes::new().set_modified(modified);
            // Some disks cannot keep every time. That is no reason to refuse the file.
            drop(file.set_times(times));
        }
        drop(file);
        if !whole {
            let mut damaged = path.file_name().unwrap_or_default().to_owned();
            damaged.push(".damaged");
            let damaged = self.unused(&name, path.with_file_name(damaged));
            fs::rename(&path, &damaged).map_err(trouble(&path))?;
            path = damaged;
        }
        self.permissions(&path, mode, windows & 1 != 0)
            .map_err(trouble(&path))?;
        self.files += u64::from(whole);
        self.placed.insert(key(&name).to_owned(), path);
        Ok(())
    }

    #[cfg(unix)]
    fn permissions(&self, path: &Path, mode: Option<u16>, read_only: bool) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        // Nobody can do anything with a file or folder that its own owner may not read.
        let least = if path.is_dir() { 0o500 } else { 0o400 };
        let plain = if path.is_dir() { 0o777 } else { 0o666 };
        let mode = match mode {
            Some(mode) => u32::from(mode) | least,
            None if read_only => plain & !0o222,
            None => plain,
        };
        fs::set_permissions(path, fs::Permissions::from_mode(mode & !self.mask))
    }

    #[cfg(windows)]
    #[expect(
        clippy::unused_self,
        reason = "other systems have a mask for new files"
    )]
    fn permissions(&self, path: &Path, mode: Option<u16>, read_only: bool) -> io::Result<()> {
        let locked = read_only || mode.is_some_and(|mode| mode & 0o200 == 0);
        if locked && !path.is_dir() {
            let mut permissions = path.metadata()?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(path, permissions)?;
        }
        Ok(())
    }

    /// Gives a second name to a file that is already here, or copies it.
    fn second(
        &mut self,
        name: &str,
        path: PathBuf,
        target: &str,
        copy: bool,
    ) -> Result<(), Trouble> {
        let found = self.placed.get(key(target)).cloned();
        let Some(from) = found.filter(|path| path.is_file()) else {
            self.leave_out(name, Left::NoTarget);
            return Ok(());
        };
        let path = self.unused(name, path);
        if copy || fs::hard_link(&from, &path).is_err() {
            let size = from.metadata().map_err(trouble(&from))?.len();
            self.make_sure_of(size)?;
            fs::copy(&from, &path).map_err(trouble(&path))?;
            self.put_mark(&path);
        }
        self.files += 1;
        self.placed.insert(key(name).to_owned(), path);
        Ok(())
    }

    fn attributes(&mut self, item: &Item) {
        let name = names::text(&item.name, self.charset);
        if let Some(path) = self.placed.get(key(&name)).cloned() {
            self.put_attributes(&path, &item.attributes);
        } else {
            // In a tar they come in front of what they belong to.
            self.early
                .insert(key(&name).to_owned(), item.attributes.clone());
        }
    }

    fn put_early(&mut self, name: &str, path: &Path) {
        if let Some(attributes) = self.early.remove(key(name)) {
            self.put_attributes(path, &attributes);
        }
    }

    /// Sets the attributes that mean something here.
    #[cfg(unix)]
    fn put_attributes(&mut self, path: &Path, attributes: &[(String, Vec<u8>)]) {
        for (name, value) in attributes {
            let known = if cfg!(target_os = "macos") {
                !OWN_ATTRIBUTES.contains(&name.as_str())
            } else {
                name.starts_with("user.")
            };
            if known && xattr::set(path, name, value).is_err() {
                let shown = self.shown_path(path);
                self.leave_out(&shown, Left::Attribute(name.clone()));
            }
        }
    }

    /// Windows has no place for them.
    #[cfg(windows)]
    #[expect(clippy::unused_self, reason = "other systems use it")]
    fn put_attributes(&mut self, _: &Path, _: &[(String, Vec<u8>)]) {}

    /// Gives the result its place and its name.
    ///
    /// Without `folder` a single item stands by itself. More than one always gets a folder, which is
    /// called `stem`.
    pub fn finish(mut self, stem: &str, folder: Folder) -> Result<Finished, Trouble> {
        let single = self.single_item()?;
        let lifted = single.filter(|_| folder == Folder::WhenNeeded);
        self.create_links(usize::from(lifted.is_some()))?;
        if fs::read_dir(&self.hidden)
            .map_err(trouble(&self.into))?
            .next()
            .is_none()
        {
            return Ok(self.finished(None));
        }
        let mut folders = std::mem::take(&mut self.folders);
        folders.sort_by_key(|(path, ..)| std::cmp::Reverse(path.components().count()));
        let from = lifted.unwrap_or_else(|| self.hidden.clone());
        let mut last = None;
        for (path, mode, modified) in folders {
            if path == from {
                // A folder that may not be written cannot be moved either.
                last = Some((mode, modified));
            } else {
                self.finish_folder(&path, mode, modified)?;
            }
        }
        let name = if from == self.hidden {
            self.put_mark(&from);
            self.safe_stem(stem)
        } else {
            let name = from.file_name().unwrap_or_default();
            name.to_string_lossy().into_owned()
        };
        let path = self.move_to_unused(&from, &name)?;
        if from == self.hidden {
            self.done = true;
        }
        if path.is_dir() && !path.is_symlink() {
            let (mode, modified) = last.unwrap_or_default();
            // The folder that we made ourselves was private until now.
            let mode = mode.filter(|_| !self.done);
            self.finish_folder(&path, mode, modified)?;
        }
        Ok(self.finished(Some(path)))
    }

    fn finished(&mut self, path: Option<PathBuf>) -> Finished {
        Finished {
            path,
            files: self.files,
            left_out: std::mem::take(&mut self.left_out),
            renamed: std::mem::take(&mut self.renamed),
        }
    }

    fn safe_stem(&self, stem: &str) -> String {
        let inside = names::inside(stem, self.rules);
        let part = inside.and_then(|inside| inside.parts.into_iter().next_back());
        part.unwrap_or_else(|| "archive".to_owned())
    }

    fn move_to_unused(&self, from: &Path, name: &str) -> Result<PathBuf, Trouble> {
        let mut path = self.into.join(name);
        for number in 2..MAX_TRIES {
            match twinecut_system::rename_new(from, &path) {
                Ok(()) => return Ok(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    path = self.into.join(names::numbered(name, number));
                }
                Err(error) => return Err(trouble(&path)(error)),
            }
        }
        Err(trouble(&path)(io::ErrorKind::AlreadyExists.into()))
    }

    /// The one thing at the top, unless it has links that only work with a folder around it.
    fn single_item(&self) -> Result<Option<PathBuf>, Trouble> {
        let mut found = None;
        for entry in fs::read_dir(&self.hidden).map_err(trouble(&self.into))? {
            let path = entry.map_err(trouble(&self.into))?.path();
            if found.replace(path).is_some() {
                return Ok(None);
            }
        }
        let fits = self.links.iter().all(|link| {
            let depth = self.depth(&link.path);
            depth > 0 && self.stays(&link.target, depth - 1) || !self.stays(&link.target, depth)
        });
        Ok(found.filter(|_| fits))
    }

    /// How many folders are around something.
    fn depth(&self, path: &Path) -> usize {
        let path = path.strip_prefix(&self.hidden).unwrap_or(path);
        path.components().count().saturating_sub(1)
    }

    fn stays(&self, target: &str, depth: usize) -> bool {
        names::link_stays_inside(target, depth, self.rules)
    }

    /// Links come last, so that nothing was ever written through one.
    fn create_links(&mut self, lifted: usize) -> Result<(), Trouble> {
        for one in std::mem::take(&mut self.links) {
            let Link {
                name,
                path,
                target,
                modified,
            } = one;
            let depth = self.depth(&path).checked_sub(lifted);
            if !depth.is_some_and(|depth| self.stays(&target, depth)) {
                self.leave_out(&name, Left::Outside);
                continue;
            }
            let path = self.unused(&name, path);
            match link(&target, &path) {
                Ok(()) => {
                    self.put_mark_on_link(&path);
                    set_link_time(&path, modified);
                    self.files += 1;
                }
                Err(error) if cfg!(windows) || is_bad_name(&error) => {
                    self.leave_out(&name, Left::NoLinks);
                }
                Err(error) => return Err(trouble(&path)(error)),
            }
        }
        Ok(())
    }

    fn put_mark_on_link(&mut self, path: &Path) {
        if cfg!(target_os = "macos") {
            self.put_mark(path);
        }
    }

    fn finish_folder(
        &self,
        path: &Path,
        mode: Option<u16>,
        modified: Option<SystemTime>,
    ) -> Result<(), Trouble> {
        if let Some(modified) = modified {
            // Some disks cannot keep the time of a folder. That is no reason to refuse it.
            drop(set_folder_time(path, modified));
        }
        self.permissions(path, mode, false).map_err(trouble(path))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if !self.done {
            remove(&self.hidden);
        }
    }
}

/// Whether the result gets a folder of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Folder {
    /// Only when there is more than one thing in the archive.
    #[default]
    WhenNeeded,
    Always,
}

/// What a disk counts a name in.
#[derive(Clone, Copy)]
enum Count {
    Bytes,
    Units,
}

impl Count {
    const HERE: Self = if cfg!(any(windows, target_os = "macos")) {
        Self::Units
    } else {
        Self::Bytes
    };

    fn of(self, letter: char) -> usize {
        match self {
            Self::Bytes => letter.len_utf8(),
            Self::Units => letter.len_utf16(),
        }
    }

    fn all(self, text: &str) -> usize {
        text.chars().map(|letter| self.of(letter)).sum()
    }
}

/// Cuts a name that is too long for a disk, and keeps its ending.
fn shorten(part: &mut String, count: Count) -> bool {
    if count.all(part) <= MAX_NAME {
        return false;
    }
    let ending = match part.rsplit_once('.') {
        Some((_, ending)) if count.all(ending) <= 10 => format!(".{ending}"),
        _ => String::new(),
    };
    let most = MAX_NAME.saturating_sub(count.all(&ending) + 8);
    let mut used = 0;
    let end = part
        .char_indices()
        .find(|(_, letter)| {
            used += count.of(*letter);
            used > most
        })
        .map_or(part.len(), |(at, _)| at);
    part.truncate(end);
    part.push_str(&ending);
    true
}

/// The same path with its last name cut to what every disk takes.
fn tighter(path: &Path) -> Option<PathBuf> {
    let mut name = path.file_name()?.to_string_lossy().into_owned();
    shorten(&mut name, Count::Bytes).then(|| path.with_file_name(name))
}

/// Whether the disk refused the name for being too long.
fn is_too_long(error: &io::Error) -> bool {
    #[cfg(unix)]
    let refused = error
        .raw_os_error()
        .is_some_and(|code| rustix::io::Errno::NAMETOOLONG.raw_os_error() == code);
    #[cfg(not(unix))]
    let refused = matches!(error.raw_os_error(), Some(206));
    refused
}

/// Whether the disk refused the name and not the content.
fn is_bad_name(error: &io::Error) -> bool {
    #[cfg(unix)]
    let refused = error.raw_os_error().is_some_and(|code| {
        [
            rustix::io::Errno::ILSEQ,
            rustix::io::Errno::INVAL,
            rustix::io::Errno::NAMETOOLONG,
        ]
        .iter()
        .any(|errno| errno.raw_os_error() == code)
    });
    #[cfg(not(unix))]
    let refused = matches!(error.raw_os_error(), Some(123 | 206));
    refused || error.kind() == io::ErrorKind::InvalidFilename
}

#[cfg(unix)]
fn make_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(windows)]
fn make_private(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

/// Which permissions the user does not give to new files. Only a new file tells it.
#[cfg(unix)]
fn own_mask(folder: &Path) -> io::Result<u32> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let probe = folder.join("mask");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o777)
        .open(&probe)?;
    let mode = file.metadata()?.permissions().mode();
    fs::remove_file(&probe)?;
    Ok(!mode & 0o777)
}

#[cfg(windows)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "reading it can fail on other systems"
)]
fn own_mask(_: &Path) -> io::Result<u32> {
    Ok(0)
}

fn new_file(path: &Path, attributes: u8) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = attributes;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const HIDDEN: u8 = 2;
        options.attributes(u32::from(attributes & HIDDEN));
    }
    options.open(path)
}

#[cfg(unix)]
fn link(target: &str, path: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

#[cfg(windows)]
fn link(target: &str, path: &Path) -> io::Result<()> {
    let target = target.replace('/', "\\");
    let folder = path.parent().unwrap_or(path);
    if folder.join(&target).is_dir() {
        std::os::windows::fs::symlink_dir(&target, path)
    } else {
        std::os::windows::fs::symlink_file(&target, path)
    }
}

/// Some disks cannot keep the time of a link. That is no reason to refuse it.
#[cfg(unix)]
fn set_link_time(path: &Path, modified: Option<SystemTime>) {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, UTIME_OMIT, utimensat};
    let Some(since) = modified.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
    else {
        return;
    };
    let Ok(tv_sec) = since.as_secs().try_into() else {
        return;
    };
    let times = Timestamps {
        last_access: Timespec {
            tv_sec: 0,
            tv_nsec: UTIME_OMIT,
        },
        last_modification: Timespec {
            tv_sec,
            tv_nsec: since.subsec_nanos().into(),
        },
    };
    let _ = utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW);
}

#[cfg(windows)]
fn set_link_time(_: &Path, _: Option<SystemTime>) {}

fn set_folder_time(path: &Path, modified: SystemTime) -> io::Result<()> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const WRITE_ATTRIBUTES: u32 = 0x100;
        const FOLDERS_TOO: u32 = 0x0200_0000;
        options
            .access_mode(WRITE_ATTRIBUTES)
            .custom_flags(FOLDERS_TOO);
    }
    let times = FileTimes::new().set_modified(modified);
    options.open(path)?.set_times(times)
}

/// Removes our own hidden folder, also when something in it may not be written.
fn remove(folder: &Path) {
    if fs::remove_dir_all(folder).is_ok() {
        return;
    }
    let mut open = vec![folder.to_owned()];
    while let Some(folder) = open.pop() {
        unlock(&folder);
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => open.push(path),
                Ok(kind) if kind.is_file() => unlock(&path),
                _ => {}
            }
        }
    }
    // What is left now is what somebody else holds on to.
    drop(fs::remove_dir_all(folder));
}

fn unlock(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        drop(fs::set_permissions(path, fs::Permissions::from_mode(0o700)));
    }
    #[cfg(windows)]
    if let Ok(data) = path.metadata() {
        let mut permissions = data.permissions();
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "on Windows it only takes the attribute away"
        )]
        permissions.set_readonly(false);
        drop(fs::set_permissions(path, permissions));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_counted_the_way_the_disk_counts_them() {
        let korean = "\u{1100}\u{1161}".repeat(54) + "A.docx";
        assert_eq!(korean.len(), 330);
        let mut units = korean.clone();
        assert!(!shorten(&mut units, Count::Units));
        let mut bytes = korean.clone();
        assert!(shorten(&mut bytes, Count::Bytes));
        assert!(bytes.len() <= MAX_NAME && bytes.ends_with(".docx"));
        let mut long = "\u{10348}".repeat(130) + ".txt";
        assert!(shorten(&mut long, Count::Units));
        assert!(long.encode_utf16().count() <= MAX_NAME && long.ends_with(".txt"));
        let mut huge = "x".repeat(1 << 20);
        assert!(shorten(&mut huge, Count::Units));
        assert!(huge.len() <= MAX_NAME);
    }

    #[test]
    fn some_room_on_the_disk_stays_free() {
        let folder = tempfile::tempdir().unwrap();
        let mut place = Place::new(folder.path(), None, Charset::UTF_8).unwrap();
        assert!(place.reserve > 0);
        assert!(place.make_sure_of(1).is_ok());
        assert!(matches!(place.make_sure_of(u64::MAX), Err(Trouble::Full)));
        let item = Item::new(0, RawName::unicode("a"), Kind::File);
        let mut open = place.take(&item).unwrap().unwrap();
        place.reserve = u64::MAX;
        place.write(&mut open, b"not worth a look").unwrap();
        place.written = LOOK_AGAIN;
        let result = place.write(&mut open, b"the disk is full now");
        assert!(matches!(result, Err(Trouble::Full)));
    }

    #[cfg(unix)]
    #[test]
    fn nobody_else_gets_more_than_the_user_gives() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let mut place = Place::new(folder.path(), None, Charset::UTF_8).unwrap();
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&place.hidden), 0o700);
        place.mask = 0o027;
        for (told, expected) in [(Some(0o777), 0o750), (Some(0), 0o400), (None, 0o640)] {
            let mut item = Item::new(0, RawName::unicode("a"), Kind::File);
            item.mode = told;
            let open = place.take(&item).unwrap().unwrap();
            let path = open.path.clone();
            assert_eq!(mode(&path), 0o600);
            place.close(open, true).unwrap();
            assert_eq!(mode(&path), expected);
        }
    }
}

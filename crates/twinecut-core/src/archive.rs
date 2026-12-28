//! One archive on disk, and what can be done with it.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use twinecut_system::{End, Process};

use crate::charset::{self, Charset, Guess};
use crate::mark::{self, Mark};
use crate::model::{About, Fault, Item, Kind, Order, RawName, Task};
use crate::names;
use crate::parts;
use crate::place::{Folder, Open, Place, Trouble};
use crate::report::{Damaged, Outcome};
use crate::wire::{self, Command, PIECE, Report};

/// The word with which the program is started to be the reading process.
pub const READER: &str = "read-for-twinecut";
/// Most memory for the reading process.
const MEMORY: u64 = 4 << 30;
/// From here on somebody has to agree: so much, and so many times the size of the archive.
const LARGE: u64 = 8 << 30;
const LARGE_RATIO: u64 = 200;
const MANY: u64 = 1_000_000;
/// The formats that keep a list, so that looking inside costs nothing.
const WITH_LIST: [&str; 4] = ["zip", "7z", "rar", "iso"];
const MAX_NOTES: usize = 20;

/// Why nothing came of it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Open(io::Error),
    #[error("{0}")]
    Fault(Fault),
    #[error("{}", damage(.0))]
    Damaged(Vec<Damaged>),
    #[error("{0}")]
    Write(#[from] Trouble),
    #[error("the process that reads it could not be started: {0}")]
    Reader(io::Error),
    #[error("{0} is not in it")]
    NotInside(String),
    #[error("the character set of its names is not clear")]
    Charset(Guess, Vec<RawName>),
    #[error("it would unpack to far more than its own size")]
    Large,
    #[error("stopped")]
    Stopped,
}

fn damage(damaged: &[Damaged]) -> String {
    match damaged {
        [one] => match &one.name {
            Some(name) => format!("{}: {}", names::shown(name), one.fault),
            None => one.fault.to_string(),
        },
        more => format!("{} files in it cannot be read", more.len()),
    }
}

/// Answers the questions that come up, and hears how far it is.
pub trait Watch {
    /// Asks for the password. `None` gives up.
    fn password(&mut self, _wrong: bool) -> Option<String> {
        None
    }

    /// Asks for the character set of names that could be more than one. `None` gives up.
    fn charset(&mut self, _guess: &Guess, _names: &[RawName]) -> Option<Charset> {
        None
    }

    /// Asks whether something may become far larger than it is.
    fn large(&mut self) -> bool {
        false
    }

    fn progress(&mut self, _progress: Progress) {}
}

/// Asks nothing and refuses whatever is not clear.
pub struct Silent;

impl Watch for Silent {}

/// How far it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub files: u64,
    pub bytes: u64,
    /// Everything together, when the archive tells it.
    pub total: Option<u64>,
}

/// Stops the work from another thread.
#[derive(Clone, Default)]
pub struct Stopper(Arc<Mutex<(bool, Option<Process>)>>);

impl Stopper {
    pub fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 = true;
        if let Some(process) = &state.1 {
            process.stop();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).0
    }

    fn running(&self, process: Option<Process>) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let (true, Some(process)) = (state.0, &process) {
            process.stop();
        }
        state.1 = process;
    }
}

/// What to do with an archive.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub password: Option<String>,
    pub charset: Option<Charset>,
    /// The language of the user, such as `ja-JP`. It breaks ties between character sets.
    pub language: Option<String>,
    /// Take only these items, by their names in the archive. Empty takes everything.
    pub only: Vec<String>,
    pub folder: Folder,
    /// Keep what could be read of a damaged archive.
    pub keep_damaged: bool,
    /// Do not ask when it becomes far larger than the archive is.
    pub large: bool,
}

/// What is in an archive.
#[derive(Debug, Clone)]
pub struct Listing {
    pub format: String,
    /// The items with their names as text.
    pub items: Vec<(String, Item)>,
    pub charset: Charset,
    pub notes: Vec<String>,
    /// What was needed to look inside.
    pub password: Option<String>,
}

/// An archive that can be opened.
pub struct Archive {
    files: Vec<File>,
    sizes: Vec<u64>,
    parts: parts::Parts,
    mark: Option<Mark>,
    reader: PathBuf,
    stopper: Stopper,
}

/// The items of an archive, and the fault that ended the list early.
type Found = (Option<(Told, Vec<Item>)>, Option<Fault>);

/// What the reading process told about the archive as a whole.
#[derive(Default)]
struct Told {
    about: Option<About>,
    notes: Vec<String>,
}

/// Decides what happens with a report. `false` ends the reading early.
type Hear<'a> = dyn FnMut(&Told, Report) -> Result<bool, Error> + 'a;

impl Archive {
    /// Finds the archive that `file` is, or is a part of. `reader` is the program that is started to
    /// read it, with [`READER`] as its only argument.
    pub fn open(file: &Path, reader: &Path, stopper: Stopper) -> Result<Self, Error> {
        let parts = parts::find(file).map_err(Error::Open)?;
        let mut files = Vec::with_capacity(parts.files.len());
        let mut sizes = Vec::with_capacity(parts.files.len());
        let mut mark = None;
        for part in &parts.files {
            let file = File::open(part).map_err(Error::Open)?;
            sizes.push(file.metadata().map_err(Error::Open)?.len());
            files.push(file);
            if mark.is_none() {
                mark = mark::read(part).map_err(Error::Open)?;
            }
        }
        Ok(Self {
            files,
            sizes,
            parts,
            mark,
            reader: reader.to_owned(),
            stopper,
        })
    }

    pub fn parts(&self) -> &parts::Parts {
        &self.parts
    }

    fn size(&self) -> u64 {
        self.sizes.iter().sum()
    }

    /// Runs the reading process once.
    fn read(
        &mut self,
        task: Task,
        password: Option<String>,
        hear: &mut Hear<'_>,
    ) -> Result<Told, Error> {
        let confined =
            twinecut_system::confined(&self.reader, READER, MEMORY).map_err(Error::Reader)?;
        self.stopper.running(Some(confined.process.clone()));
        let mut input = BufWriter::new(confined.input);
        let mut output = BufReader::with_capacity(PIECE, confined.output);
        let order = Command::Order(Order {
            task,
            password,
            parts: self.sizes.clone(),
            joint: self.parts.joint,
            memory: MEMORY - (512 << 20),
        });
        let mut told = Told::default();
        let mut send = |command: &Command| -> io::Result<()> {
            wire::send_command(&mut input, command)?;
            input.flush()
        };
        let result = send(&order).map_err(|_| Lost::Pipe).and_then(|()| {
            loop {
                match wire::receive_report(&mut output).map_err(|_| Lost::Pipe)? {
                    None => return Err(Lost::Pipe),
                    Some(Report::Need {
                        part,
                        offset,
                        length,
                    }) => {
                        let bytes = fetch(&mut self.files, part, offset, length);
                        send(&bytes).map_err(|_| Lost::Pipe)?;
                    }
                    Some(Report::Done) => return Ok(()),
                    Some(Report::About(about)) => {
                        told.about = Some(about);
                        // The caller may only want to know this much.
                        if !hear(&told, Report::Note(String::new())).map_err(Lost::Told)? {
                            return Ok(());
                        }
                    }
                    Some(Report::Note(note)) => {
                        if told.notes.len() < MAX_NOTES {
                            told.notes.push(note);
                        }
                    }
                    Some(Report::Failed(fault)) => {
                        return Err(Lost::Told(Error::Fault(fault)));
                    }
                    Some(report) => {
                        if !hear(&told, report).map_err(Lost::Told)? {
                            return Ok(());
                        }
                    }
                }
            }
        });
        self.stopper.running(None);
        // Without its pipes the process ends by itself, unless it is captured or stuck.
        drop(input);
        drop(output);
        if !matches!(result, Err(Lost::Pipe)) {
            confined.process.stop();
        }
        let end = confined.process.wait().map_err(Error::Reader)?;
        if self.stopper.is_stopped() {
            return Err(Error::Stopped);
        }
        match result {
            Ok(()) => Ok(told),
            Err(Lost::Told(error)) => Err(error),
            Err(Lost::Pipe) if end == End::Memory => Err(Error::Fault(Fault::Memory)),
            Err(Lost::Pipe) => Err(Error::Fault(Fault::damaged(
                "the process that reads it ended without a word",
            ))),
        }
    }

    /// Tells the items, and asks for the password when even their names are encrypted. With `cheap`
    /// it gives up when the archive has no list and would have to be read to its end.
    fn items(
        &mut self,
        password: &mut Option<String>,
        watch: &mut dyn Watch,
        cheap: bool,
    ) -> Result<Option<(Told, Vec<Item>)>, Error> {
        match self.items_cut(password, watch, cheap)? {
            (found, None) => Ok(found),
            (_, Some(fault)) => Err(Error::Fault(fault)),
        }
    }

    /// Like `items`, but an archive that is damaged after some of its items gives those items and
    /// the fault.
    fn items_cut(
        &mut self,
        password: &mut Option<String>,
        watch: &mut dyn Watch,
        cheap: bool,
    ) -> Result<Found, Error> {
        loop {
            let mut items = Vec::new();
            let mut costly = false;
            let result = self.read(Task::List, password.clone(), &mut |told, report| {
                if let Report::Item(item) = report {
                    items.push(*item);
                } else if cheap && !has_list(told) {
                    costly = true;
                    return Ok(false);
                }
                Ok(true)
            });
            match result {
                Err(Error::Fault(fault @ (Fault::PasswordNeeded | Fault::PasswordWrong))) => {
                    let wrong = fault == Fault::PasswordWrong;
                    *password = Some(watch.password(wrong).ok_or(Error::Fault(fault))?);
                }
                Err(Error::Fault(fault @ Fault::Damaged(_))) if !items.is_empty() => {
                    return Ok((Some((Told::default(), items)), Some(fault)));
                }
                Err(error) => return Err(error),
                Ok(_) if costly => return Ok((None, None)),
                Ok(told) => return Ok((Some((told, items)), None)),
            }
        }
    }

    /// Looks inside.
    pub fn list(&mut self, settings: &Settings, watch: &mut dyn Watch) -> Result<Listing, Error> {
        let mut password = settings.password.clone();
        let (told, items) = self
            .items(&mut password, watch, false)?
            .ok_or_else(|| Error::Fault(Fault::damaged("nothing could be read")))?;
        // A list that is only looked at may show the likely names without a question.
        let charset = settings.charset.unwrap_or_else(|| {
            guess(&items, settings).map_or(Charset::UTF_8, |guess| guess.best())
        });
        let bare = told.about.as_ref().is_some_and(|about| about.bare);
        let items = items
            .into_iter()
            .map(|mut item| {
                if bare {
                    item.name = RawName::unicode(self.bare_name());
                }
                (names::text(&item.name, charset), item)
            })
            .collect();
        Ok(Listing {
            format: told.about.map_or_else(String::new, |about| about.format),
            items,
            charset,
            notes: told.notes,
            password,
        })
    }

    /// The name for the only file of a `gz` and its like, which does not tell it.
    fn bare_name(&self) -> String {
        self.parts.stem.clone()
    }

    fn choose(
        items: &[Item],
        settings: &Settings,
        watch: &mut dyn Watch,
    ) -> Result<Charset, Error> {
        if let Some(charset) = settings.charset {
            return Ok(charset);
        }
        let Some(guess) = guess(items, settings) else {
            return Ok(Charset::UTF_8);
        };
        if guess.clear {
            return Ok(guess.best());
        }
        let unclear: Vec<RawName> = items
            .iter()
            .map(|item| &item.name)
            .filter(|name| str::from_utf8(&name.bytes).is_err())
            .take(8)
            .cloned()
            .collect();
        match watch.charset(&guess, &unclear) {
            Some(charset) => Ok(charset),
            None => Err(Error::Charset(guess, unclear)),
        }
    }

    /// Unpacks into the folder `into`.
    pub fn unpack(
        &mut self,
        into: &Path,
        settings: &Settings,
        watch: &mut dyn Watch,
    ) -> Result<Outcome, Error> {
        let mut settings = settings.clone();
        // A tar only has to be read twice when a part of it is wanted.
        let cheap = settings.only.is_empty();
        let (mut listed, cut) = self.items_cut(&mut settings.password, watch, cheap)?;
        if let Some(fault) = cut
            && !settings.keep_damaged
        {
            return Err(Error::Damaged(vec![Damaged { name: None, fault }]));
        }
        let mut second_look = false;
        loop {
            let plan = self.plan(listed.as_ref().map(|(_, items)| items), &settings, watch)?;
            let mut work = Work::new(self, into, &settings, plan, watch)?;
            let task = work.task.clone();
            let password = settings.password.clone();
            let result = self.read(task, password, &mut |told, report| work.hear(told, report));
            match result {
                Err(Error::Fault(fault @ (Fault::PasswordNeeded | Fault::PasswordWrong))) => {
                    drop(work);
                    let wrong = fault == Fault::PasswordWrong;
                    let password = watch.password(wrong).ok_or(Error::Fault(fault))?;
                    settings.password = Some(password);
                }
                Err(Error::Charset(..)) if !second_look => {
                    // The first strange name in a stream: read it all to know them all.
                    drop(work);
                    second_look = true;
                    listed = self.items_cut(&mut settings.password, watch, false)?.0;
                }
                other => {
                    let stem = &self.parts.stem;
                    return work.finish(other, stem, &settings);
                }
            }
        }
    }

    /// Decides what to take and how to read the names, and refuses what cannot fit.
    fn plan(
        &self,
        items: Option<&Vec<Item>>,
        settings: &Settings,
        watch: &mut dyn Watch,
    ) -> Result<Plan, Error> {
        let Some(items) = items else {
            return Ok(Plan {
                task: Task::All,
                charset: settings.charset,
                lifted: Vec::new(),
                total: None,
                large: settings.large,
            });
        };
        let charset = Self::choose(items, settings, watch)?;
        let mut lifted = Vec::new();
        let mut wanted: Vec<&Item> = Vec::new();
        if settings.only.is_empty() {
            wanted.extend(items);
        } else {
            for only in &settings.only {
                let only = names::key(only);
                let before = wanted.len();
                wanted.extend(items.iter().filter(|item| {
                    names::is_within(names::key(&names::text(&item.name, charset)), only)
                }));
                if wanted.len() == before {
                    return Err(Error::NotInside(only.to_owned()));
                }
                lifted.push(only.to_owned());
            }
        }
        let total: u64 = wanted
            .iter()
            .filter_map(|item| item.size)
            .fold(0, u64::saturating_add);
        let mut large = settings.large;
        if !large && self.is_large(total, wanted.len() as u64) {
            if !watch.large() {
                return Err(Error::Large);
            }
            large = true;
        }
        let task = if settings.only.is_empty() {
            Task::All
        } else {
            let mut wanted: Vec<u64> = wanted.iter().map(|item| item.index).collect();
            wanted.sort_unstable();
            wanted.dedup();
            Task::Only(wanted)
        };
        Ok(Plan {
            task,
            charset: Some(charset),
            lifted,
            total: Some(total),
            large,
        })
    }

    fn is_large(&self, bytes: u64, files: u64) -> bool {
        bytes > LARGE && bytes / LARGE_RATIO > self.size() || files > MANY
    }

    /// Reads everything and compares every checksum, without writing anything.
    pub fn test(&mut self, settings: &Settings, watch: &mut dyn Watch) -> Result<Outcome, Error> {
        let mut password = settings.password.clone();
        loop {
            let mut outcome = Outcome::default();
            let mut names = Vec::new();
            let mut current: Option<RawName> = None;
            let result = self.read(Task::All, password.clone(), &mut |_, report| {
                match report {
                    Report::Item(item) => {
                        outcome.files += u64::from(item.kind != Kind::Folder);
                        current = Some(item.name);
                    }
                    Report::Data(data) => {
                        outcome.bytes += data.len() as u64;
                        watch.progress(Progress {
                            files: outcome.files,
                            bytes: outcome.bytes,
                            total: None,
                        });
                    }
                    Report::ItemEnd(Some(fault)) => {
                        names.push(current.take().unwrap_or_default());
                        outcome.damaged.push(Damaged { name: None, fault });
                    }
                    _ => {}
                }
                Ok(true)
            });
            let charset = settings.charset.or_else(|| {
                charset::guess(&names, settings.language.as_deref()).map(|guess| guess.best())
            });
            for (damaged, name) in outcome.damaged.iter_mut().zip(&names) {
                damaged.name = Some(names::text(name, charset.unwrap_or(Charset::UTF_8)));
            }
            match result {
                Ok(told) => {
                    outcome.notes = told.notes;
                    return Ok(outcome);
                }
                Err(Error::Fault(fault @ (Fault::PasswordNeeded | Fault::PasswordWrong))) => {
                    let wrong = fault == Fault::PasswordWrong;
                    password = Some(watch.password(wrong).ok_or(Error::Fault(fault))?);
                }
                Err(Error::Fault(fault @ Fault::Damaged(_))) => {
                    // A stream that ends in the middle of a file has told that already.
                    if !outcome.damaged.iter().any(|known| known.fault == fault) {
                        outcome.damaged.push(Damaged { name: None, fault });
                    }
                    return Ok(outcome);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn has_list(told: &Told) -> bool {
    told.about
        .as_ref()
        .is_some_and(|about| WITH_LIST.contains(&about.format.as_str()))
}

fn guess(items: &[Item], settings: &Settings) -> Option<Guess> {
    let targets = items.iter().filter_map(|item| match &item.kind {
        Kind::Link(target) | Kind::SameFile(target) | Kind::CopyOf(target) => Some(target),
        _ => None,
    });
    let names = items.iter().map(|item| &item.name).chain(targets);
    charset::guess(names, settings.language.as_deref())
}

/// Why the talk with the reading process ended before its end.
enum Lost {
    Pipe,
    Told(Error),
}

fn fetch(files: &mut [File], part: u32, offset: u64, length: u32) -> Command {
    let mut read = || -> io::Result<Vec<u8>> {
        let file = usize::try_from(part)
            .ok()
            .and_then(|part| files.get_mut(part))
            .ok_or(io::ErrorKind::InvalidInput)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        file.take(u64::from(length).min(PIECE as u64))
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    match read() {
        Ok(bytes) => Command::Bytes(bytes),
        Err(error) => Command::Unreadable(error.to_string()),
    }
}

struct Plan {
    task: Task,
    /// `None` when the names were not seen yet.
    charset: Option<Charset>,
    lifted: Vec<String>,
    total: Option<u64>,
    large: bool,
}

/// Unpacking while it is going on.
struct Work<'a> {
    place: Place,
    task: Task,
    charset: Option<Charset>,
    open: Option<Open>,
    item: Option<RawName>,
    /// The name for the only item of an archive that does not tell it.
    bare_name: String,
    damaged: Vec<Damaged>,
    notes: Vec<String>,
    progress: Progress,
    archive_size: u64,
    large: bool,
    watch: &'a mut dyn Watch,
}

impl<'a> Work<'a> {
    fn new(
        archive: &Archive,
        into: &Path,
        settings: &Settings,
        plan: Plan,
        watch: &'a mut dyn Watch,
    ) -> Result<Self, Error> {
        let charset = plan.charset.unwrap_or(Charset::UTF_8);
        let mut place = Place::new(into, archive.mark.clone(), charset)?;
        place.lift(plan.lifted);
        if let Some(total) = plan.total {
            place.make_sure_of(total)?;
        }
        Ok(Self {
            place,
            task: plan.task,
            charset: plan.charset,
            open: None,
            item: None,
            bare_name: archive.bare_name(),
            damaged: Vec::new(),
            notes: Vec::new(),
            progress: Progress {
                total: plan.total,
                ..Progress::default()
            },
            archive_size: archive.size(),
            large: plan.large || settings.large,
            watch,
        })
    }

    fn hear(&mut self, told: &Told, report: Report) -> Result<bool, Error> {
        match report {
            Report::Item(mut item) => {
                if told.about.as_ref().is_some_and(|about| about.bare) {
                    item.name = RawName::unicode(self.bare_name.as_str());
                }
                if self.charset.is_none() && str::from_utf8(&item.name.bytes).is_err() {
                    let guess = Guess {
                        candidates: Vec::new(),
                        clear: false,
                    };
                    return Err(Error::Charset(guess, Vec::new()));
                }
                self.close(false)?;
                self.progress.files += 1;
                self.check_size()?;
                self.open = self.place.take(&item)?;
                self.item = Some(item.name);
            }
            Report::Data(data) => {
                self.progress.bytes += data.len() as u64;
                self.check_size()?;
                if let Some(open) = &mut self.open {
                    self.place.write(open, &data)?;
                }
                self.watch.progress(self.progress);
            }
            Report::ItemEnd(fault) => {
                self.close(fault.is_none())?;
                if let Some(fault) = fault {
                    let charset = self.charset.unwrap_or(Charset::UTF_8);
                    let name = self.item.take().map(|name| names::text(&name, charset));
                    self.damaged.push(Damaged { name, fault });
                }
            }
            _ => {}
        }
        Ok(true)
    }

    fn close(&mut self, whole: bool) -> Result<(), Error> {
        if let Some(open) = self.open.take() {
            self.place.close(open, whole)?;
        }
        Ok(())
    }

    /// The list of an archive may lie, and a stream has none.
    fn check_size(&mut self) -> Result<(), Error> {
        let Progress { files, bytes, .. } = self.progress;
        let large = bytes > LARGE && bytes / LARGE_RATIO > self.archive_size || files > MANY;
        if large && !self.large {
            if !self.watch.large() {
                return Err(Error::Large);
            }
            self.large = true;
        }
        Ok(())
    }

    fn finish(
        mut self,
        result: Result<Told, Error>,
        stem: &str,
        settings: &Settings,
    ) -> Result<Outcome, Error> {
        match result {
            Ok(told) => self.notes = told.notes,
            Err(Error::Fault(fault)) => {
                self.close(false)?;
                if !self.damaged.iter().any(|known| known.fault == fault) {
                    self.damaged.push(Damaged { name: None, fault });
                }
            }
            Err(error) => return Err(error),
        }
        if !self.damaged.is_empty() && !settings.keep_damaged {
            return Err(Error::Damaged(self.damaged));
        }
        let stem = if self.damaged.is_empty() {
            stem.to_owned()
        } else {
            format!("{stem} (damaged)")
        };
        let folder = if self.damaged.is_empty() {
            settings.folder
        } else {
            Folder::Always
        };
        let finished = self.place.finish(&stem, folder)?;
        Ok(Outcome {
            path: finished.path,
            files: finished.files,
            bytes: self.progress.bytes,
            left_out: finished.left_out,
            renamed: finished.renamed,
            damaged: self.damaged,
            notes: self.notes,
        })
    }
}

/// Serves as the reading process. Called by the program that was started with [`READER`].
pub fn serve() -> io::Result<()> {
    twinecut_system::confirm(MEMORY)?;
    let output = BufWriter::with_capacity(PIECE, io::stdout().lock());
    crate::read::serve(io::stdin().lock(), output)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Says(bool, u32);

    impl Watch for Says {
        fn large(&mut self) -> bool {
            self.1 += 1;
            self.0
        }
    }

    fn work<'a>(folder: &Path, progress: Progress, watch: &'a mut Says) -> Result<Work<'a>, Error> {
        Ok(Work {
            place: Place::new(folder, None, Charset::UTF_8)?,
            task: Task::All,
            charset: None,
            open: None,
            item: None,
            bare_name: String::new(),
            damaged: Vec::new(),
            notes: Vec::new(),
            progress,
            archive_size: 1000,
            large: false,
            watch,
        })
    }

    /// Writes one more byte after `progress`, and tells how often somebody was asked.
    fn go_on(progress: Progress, watch: &mut Says) -> Result<bool, Error> {
        let folder = tempfile::tempdir().map_err(Error::Open)?;
        let mut work = work(folder.path(), progress, watch)?;
        let told = Told::default();
        work.hear(&told, Report::Data(vec![0]))?;
        work.hear(&told, Report::Data(vec![0]))
    }

    #[test]
    fn a_stream_that_becomes_huge_stops_until_somebody_agrees() {
        let bytes = |bytes| Progress {
            bytes,
            ..Progress::default()
        };
        let files = Progress {
            files: MANY + 1,
            ..Progress::default()
        };
        for progress in [bytes(LARGE), files] {
            let mut no = Says(false, 0);
            assert!(matches!(go_on(progress, &mut no), Err(Error::Large)));
            let mut yes = Says(true, 0);
            assert!(go_on(progress, &mut yes).unwrap());
            assert_eq!((no.1, yes.1), (1, 1));
        }
        let mut nobody = Says(false, 0);
        assert!(go_on(bytes(LARGE - 2), &mut nobody).unwrap());
        assert_eq!(nobody.1, 0);
    }

    #[test]
    fn a_file_that_the_reader_never_finished_is_damaged() {
        let folder = tempfile::tempdir().unwrap();
        let mut nobody = Says(false, 0);
        let mut work = work(folder.path(), Progress::default(), &mut nobody).unwrap();
        let told = Told::default();
        let item = Item::new(0, RawName::unicode("a"), Kind::File);
        work.hear(&told, Report::Item(Box::new(item))).unwrap();
        work.hear(&told, Report::Data(vec![0])).unwrap();
        let settings = Settings {
            keep_damaged: true,
            ..Settings::default()
        };
        let fault = Error::Fault(Fault::damaged("the reader is gone"));
        let outcome = work.finish(Err(fault), "box", &settings).unwrap();
        assert_eq!((outcome.files, outcome.damaged.len()), (0, 1));
        assert!(folder.path().join("box (damaged)/a.damaged").is_file());
    }
}

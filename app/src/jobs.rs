//! Every archive that is being worked on, and the questions that are open. No window in here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use twinecut_core::archive::{Archive, Error, Progress, Settings, Stopper, Watch};
use twinecut_core::charset::{Charset, Guess};
use twinecut_core::model::{Fault, RawName};
use twinecut_core::names;
use twinecut_core::pack::{self, Format, Order, Target};
use twinecut_core::place::Folder;
use twinecut_core::report::Outcome;

/// So many archives are unpacked at the same time. The others wait.
const AT_ONCE: usize = 3;
const TELL_EVERY: Duration = Duration::from_millis(80);
const MOST_LINES: usize = 200;
const MOST_CHOICES: usize = 9;
/// So many archives that came out well stay on the list. Older ones make room.
const MOST_DONE: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub(crate) enum State {
    Waiting,
    Running {
        files: u64,
        bytes: u64,
        total: Option<u64>,
    },
    Password {
        wrong: bool,
    },
    Charset {
        choices: Vec<Choice>,
    },
    Large,
    Done {
        path: Option<PathBuf>,
        name: String,
        files: u64,
        /// What did not come out as it is in the archive, by name.
        problems: Vec<Line>,
        trashed: bool,
    },
    Damaged {
        problems: Vec<Line>,
    },
    Failed {
        why: String,
    },
}

impl State {
    pub(crate) fn is_over(&self) -> bool {
        matches!(
            self,
            Self::Done { .. } | Self::Damaged { .. } | Self::Failed { .. }
        )
    }

    /// Whether somebody has to see this.
    pub(crate) fn needs_attention(&self) -> bool {
        match self {
            Self::Waiting | Self::Running { .. } => false,
            Self::Done { path, problems, .. } => path.is_none() || !problems.is_empty(),
            _ => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Choice {
    pub(crate) charset: String,
    pub(crate) label: String,
    pub(crate) example: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Line {
    pub(crate) name: String,
    pub(crate) why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Job {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) state: State,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "value")]
pub(crate) enum Answer {
    Password(String),
    Charset(String),
    Large,
    /// Keep what can be read of a damaged archive.
    Keep,
    Stop,
}

/// What the user chose once for all archives.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch in the settings"
)]
pub(crate) struct Choices {
    /// A double click shows what is inside instead of unpacking it.
    pub(crate) look_first: bool,
    pub(crate) trash: bool,
    pub(crate) always_folder: bool,
    pub(crate) show_result: bool,
}

/// What to unpack.
#[derive(Debug, Clone)]
pub(crate) struct Wish {
    pub(crate) file: PathBuf,
    pub(crate) into: Option<PathBuf>,
    pub(crate) only: Vec<String>,
    pub(crate) password: Option<String>,
    pub(crate) charset: Option<Charset>,
}

impl Wish {
    pub(crate) fn all_of(file: PathBuf) -> Self {
        Self {
            file,
            into: None,
            only: Vec::new(),
            password: None,
            charset: None,
        }
    }
}

/// What to pack, and where to.
#[derive(Debug, Clone)]
pub(crate) struct Bundle {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) folder: PathBuf,
    /// Without the ending.
    pub(crate) name: String,
    pub(crate) format: Format,
    pub(crate) password: Option<String>,
}

#[derive(Debug, Clone)]
enum Work {
    Unpack(Wish),
    Pack(Bundle),
}

impl Work {
    fn name(&self) -> String {
        match self {
            Self::Unpack(wish) => {
                let name = wish.file.file_name().unwrap_or_default();
                names::shown(&name.to_string_lossy())
            }
            Self::Pack(bundle) => {
                names::shown(&format!("{}.{}", bundle.name, bundle.format.ending()))
            }
        }
    }
}

struct Entry {
    job: Job,
    work: Work,
    stopper: Stopper,
    answers: Sender<Answer>,
}

/// What happened to a job.
pub(crate) enum Change<'a> {
    Now(&'a Job),
    /// It was stopped, and nothing is left of it.
    Gone(u32),
}

type Listener = dyn Fn(Change<'_>) + Send + Sync;

#[derive(Clone)]
pub(crate) struct Jobs(Arc<Shared>);

struct Shared {
    entries: Mutex<(u32, BTreeMap<u32, Entry>)>,
    places: (Mutex<usize>, Condvar),
    reader: PathBuf,
    listener: Box<Listener>,
}

impl Jobs {
    /// `reader` is the program that reads archives. `listener` hears about every change.
    pub(crate) fn new(
        reader: PathBuf,
        listener: impl Fn(Change<'_>) + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            entries: Mutex::default(),
            places: (Mutex::new(AT_ONCE), Condvar::new()),
            reader,
            listener: Box::new(listener),
        }))
    }

    fn entries(&self) -> MutexGuard<'_, (u32, BTreeMap<u32, Entry>)> {
        self.0
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn all(&self) -> Vec<Job> {
        let entries = self.entries();
        entries.1.values().map(|entry| entry.job.clone()).collect()
    }

    pub(crate) fn reader(&self) -> &Path {
        &self.0.reader
    }

    /// The place of the result, when there is one.
    pub(crate) fn result(&self, id: u32) -> Option<PathBuf> {
        match &self.entries().1.get(&id)?.job.state {
            State::Done { path, .. } => path.clone(),
            _ => None,
        }
    }

    pub(crate) fn start(&self, wish: Wish, choices: &Choices) -> u32 {
        self.begin(Work::Unpack(wish), choices.clone(), false)
    }

    pub(crate) fn pack(&self, bundle: Bundle, choices: &Choices) -> u32 {
        self.begin(Work::Pack(bundle), choices.clone(), false)
    }

    fn begin(&self, work: Work, choices: Choices, keep: bool) -> u32 {
        let (answers, receiver) = mpsc::channel();
        let stopper = Stopper::default();
        let name = work.name();
        let id = {
            let mut entries = self.entries();
            entries.0 += 1;
            let id = entries.0;
            let job = Job {
                id,
                name,
                state: State::Waiting,
            };
            let entry = Entry {
                job: job.clone(),
                work: work.clone(),
                stopper: stopper.clone(),
                answers,
            };
            entries.1.insert(id, entry);
            drop(entries);
            (self.0.listener)(Change::Now(&job));
            id
        };
        let jobs = self.clone();
        std::thread::spawn(move || {
            let place = Place::take(&jobs.0);
            let state = match &work {
                Work::Unpack(wish) => jobs.unpack(id, wish, &choices, keep, stopper, receiver),
                Work::Pack(bundle) => jobs.make(id, bundle, &stopper, receiver),
            };
            drop(place);
            if let Some(state) = state {
                jobs.set(id, state);
            } else {
                jobs.forget(id);
            }
        });
        id
    }

    fn set(&self, id: u32, state: State) {
        let mut old = Vec::new();
        let job = {
            let mut entries = self.entries();
            let Some(entry) = entries.1.get_mut(&id) else {
                return;
            };
            entry.job.state = state;
            let job = entry.job.clone();
            if job.state.is_over() {
                let fine = |job: &Job| job.state.is_over() && !job.state.needs_attention();
                let done = entries.1.values().filter(|entry| fine(&entry.job));
                old.extend(done.map(|entry| entry.job.id));
                old.truncate(old.len().saturating_sub(MOST_DONE));
            }
            job
        };
        (self.0.listener)(Change::Now(&job));
        for id in old {
            self.forget(id);
        }
    }

    /// Takes a job off the list.
    pub(crate) fn forget(&self, id: u32) {
        self.entries().1.remove(&id);
        (self.0.listener)(Change::Gone(id));
    }

    pub(crate) fn answer(&self, id: u32, answer: Answer, choices: &Choices) {
        let mut entries = self.entries();
        let Some(entry) = entries.1.get(&id) else {
            return;
        };
        let over = entry.job.state.is_over();
        match answer {
            Answer::Keep if over => {
                let work = entry.work.clone();
                entries.1.remove(&id);
                drop(entries);
                self.begin(work, choices.clone(), true);
            }
            Answer::Stop => {
                entry.stopper.stop();
                // Whoever waits for an answer gets this one.
                drop(entry.answers.send(Answer::Stop));
                if over {
                    entries.1.remove(&id);
                }
            }
            answer => drop(entry.answers.send(answer)),
        }
    }

    pub(crate) fn stop_all(&self) {
        for entry in self.entries().1.values() {
            entry.stopper.stop();
            drop(entry.answers.send(Answer::Stop));
        }
    }

    /// Stops everything and waits until it has cleaned up, but never longer than `limit`.
    pub(crate) fn stop_and_wait(&self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        loop {
            self.stop_all();
            if self.all().iter().all(|job| job.state.is_over()) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Makes an archive and returns how it ended. `None` when it was stopped.
    fn make(
        &self,
        id: u32,
        bundle: &Bundle,
        stopper: &Stopper,
        answers: Receiver<Answer>,
    ) -> Option<State> {
        let mut asker = Asker {
            jobs: self,
            id,
            answers,
            told: Instant::now(),
            stopped: false,
        };
        let order = Order {
            paths: &bundle.paths,
            target: Target::Named(bundle.folder.clone(), bundle.name.clone()),
            format: bundle.format,
            password: bundle.password.clone(),
            reader: &self.0.reader,
        };
        match pack::pack(&order, &mut asker, stopper) {
            Ok(packed) => {
                let name = packed.path.file_name().unwrap_or_default();
                let left = packed.left_out.iter().take(MOST_LINES);
                Some(State::Done {
                    name: names::shown(&name.to_string_lossy()),
                    files: packed.files,
                    problems: left
                        .map(|left| Line {
                            name: names::shown(left),
                            why: "an archive cannot hold it".to_owned(),
                        })
                        .collect(),
                    trashed: false,
                    path: Some(packed.path),
                })
            }
            Err(pack::Error::Stopped) => None,
            Err(error) => Some(State::Failed {
                why: names::shown(&error.to_string()),
            }),
        }
    }

    /// Unpacks and returns how it ended. `None` when it was stopped.
    fn unpack(
        &self,
        id: u32,
        wish: &Wish,
        choices: &Choices,
        keep: bool,
        stopper: Stopper,
        answers: Receiver<Answer>,
    ) -> Option<State> {
        let settings = Settings {
            password: wish.password.clone(),
            charset: wish.charset,
            language: sys_locale::get_locale(),
            only: wish.only.clone(),
            folder: if choices.always_folder && wish.only.is_empty() {
                Folder::Always
            } else {
                Folder::WhenNeeded
            },
            keep_damaged: keep,
            large: false,
        };
        let folder = wish.file.parent().unwrap_or(Path::new("."));
        let into = wish.into.as_deref().unwrap_or(folder);
        let mut asker = Asker {
            jobs: self,
            id,
            answers,
            told: Instant::now(),
            stopped: false,
        };
        let mut parts = Vec::new();
        let result = Archive::open(&wish.file, &self.0.reader, stopper).and_then(|mut archive| {
            parts.clone_from(&archive.parts().files);
            archive.unpack(into, &settings, &mut asker)
        });
        match result {
            Ok(outcome) => {
                let trash = choices.trash && wish.only.is_empty() && outcome.path.is_some();
                Some(done(&outcome, trash.then_some(parts.as_slice())))
            }
            Err(Error::Stopped) => None,
            Err(_) if asker.stopped => None,
            Err(Error::Damaged(damaged)) => Some(State::Damaged {
                problems: damaged
                    .iter()
                    .take(MOST_LINES)
                    .map(|damaged| Line {
                        name: names::shown(damaged.name.as_deref().unwrap_or_default()),
                        why: names::shown(&damaged.fault.to_string()),
                    })
                    .collect(),
            }),
            Err(error) => Some(State::Failed {
                why: names::shown(&error.to_string()),
            }),
        }
    }
}

fn done(outcome: &Outcome, trash: Option<&[PathBuf]>) -> State {
    let mut problems: Vec<Line> = Vec::new();
    for left in &outcome.left_out {
        problems.push(Line {
            name: names::shown(&left.name),
            why: left.why.to_string(),
        });
    }
    for renamed in &outcome.renamed {
        problems.push(Line {
            name: names::shown(&renamed.name),
            why: format!("is now {}", names::shown(&renamed.now)),
        });
    }
    for damaged in &outcome.damaged {
        problems.push(Line {
            name: names::shown(damaged.name.as_deref().unwrap_or_default()),
            why: names::shown(&damaged.fault.to_string()),
        });
    }
    problems.truncate(MOST_LINES);
    let mut trashed = false;
    if let Some(parts) = trash.filter(|_| outcome.is_exact()) {
        match trash::delete_all(parts) {
            Ok(()) => trashed = true,
            Err(error) => problems.push(Line {
                name: String::new(),
                why: format!("the archive could not go to the trash: {error}"),
            }),
        }
    }
    let name = outcome.path.as_ref().and_then(|path| path.file_name());
    State::Done {
        name: name.map_or_else(String::new, |name| names::shown(&name.to_string_lossy())),
        path: outcome.path.clone(),
        files: outcome.files,
        problems,
        trashed,
    }
}

/// One of the few places at which work is done. It is free again when this is dropped.
struct Place<'a>(&'a Shared);

impl<'a> Place<'a> {
    fn take(shared: &'a Shared) -> Self {
        let (free, freed) = &shared.places;
        let mut free = free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free == 0 {
            free = freed.wait(free).unwrap_or_else(PoisonError::into_inner);
        }
        *free -= 1;
        Self(shared)
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let (free, freed) = &self.0.places;
        *free.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        freed.notify_one();
    }
}

/// Turns the questions of the core into states, and waits for the answer.
struct Asker<'a> {
    jobs: &'a Jobs,
    id: u32,
    answers: Receiver<Answer>,
    told: Instant,
    stopped: bool,
}

impl Asker<'_> {
    fn ask(&mut self, state: State) -> Option<Answer> {
        self.jobs.set(self.id, state);
        let answer = self.answers.recv().ok();
        if let None | Some(Answer::Stop) = answer {
            self.stopped = true;
            return None;
        }
        self.jobs.set(self.id, State::Waiting);
        answer
    }
}

impl Watch for Asker<'_> {
    fn password(&mut self, wrong: bool) -> Option<String> {
        match self.ask(State::Password { wrong })? {
            Answer::Password(password) => Some(password),
            _ => None,
        }
    }

    fn charset(&mut self, guess: &Guess, unclear: &[RawName]) -> Option<Charset> {
        match self.ask(State::Charset {
            choices: choices(guess, unclear),
        })? {
            Answer::Charset(name) => Charset::named(&name),
            _ => None,
        }
    }

    fn large(&mut self) -> bool {
        matches!(self.ask(State::Large), Some(Answer::Large))
    }

    fn progress(&mut self, progress: Progress) {
        if self.told.elapsed() < TELL_EVERY {
            return;
        }
        self.told = Instant::now();
        let Progress {
            files,
            bytes,
            total,
        } = progress;
        self.jobs.set(
            self.id,
            State::Running {
                files,
                bytes,
                total,
            },
        );
    }
}

/// The readings that differ, each with a name from the archive.
fn choices(guess: &Guess, unclear: &[RawName]) -> Vec<Choice> {
    let Some(name) = unclear.first() else {
        return Vec::new();
    };
    let mut choices: Vec<Choice> = Vec::new();
    for charset in &guess.candidates {
        let example = names::shown(&names::text(name, *charset));
        if choices.iter().all(|choice| choice.example != example) {
            choices.push(Choice {
                charset: charset.name.to_owned(),
                label: charset.label.to_owned(),
                example,
            });
        }
    }
    choices.truncate(MOST_CHOICES);
    choices
}

/// Looks inside. The password is asked for by an error that says so.
pub(crate) fn look(
    file: &Path,
    reader: &Path,
    password: Option<&str>,
) -> Result<twinecut_core::archive::Listing, LookError> {
    let settings = Settings {
        password: password.map(str::to_owned),
        language: sys_locale::get_locale(),
        ..Settings::default()
    };
    let mut archive = Archive::open(file, reader, Stopper::default()).map_err(LookError::from)?;
    archive
        .list(&settings, &mut twinecut_core::archive::Silent)
        .map_err(LookError::from)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub(crate) enum LookError {
    Password { wrong: bool },
    Failed { why: String },
}

impl From<Error> for LookError {
    fn from(error: Error) -> Self {
        match error {
            Error::Fault(Fault::PasswordNeeded) => Self::Password { wrong: false },
            Error::Fault(Fault::PasswordWrong) => Self::Password { wrong: true },
            other => Self::Failed {
                why: names::shown(&other.to_string()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::look as look_into;
    use super::*;
    use std::fs;
    use std::sync::mpsc::Receiver;

    /// A folder with an archive of the tests of the command.
    struct Desk {
        folder: tempfile::TempDir,
        jobs: Jobs,
        heard: Receiver<Heard>,
    }

    #[derive(Debug)]
    enum Heard {
        Now(Job),
        Gone(u32),
    }

    impl Desk {
        fn new() -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let name = format!("twinecut{}", std::env::consts::EXE_SUFFIX);
            let reader = root.join("../target/release").join(name);
            assert!(reader.exists(), "make ready builds it");
            let (say, heard) = mpsc::channel();
            Self {
                folder: tempfile::tempdir().expect("a folder can be made"),
                jobs: Jobs::new(reader, move |change| {
                    drop(say.send(match change {
                        Change::Now(job) => Heard::Now(job.clone()),
                        Change::Gone(id) => Heard::Gone(id),
                    }));
                }),
                heard,
            }
        }

        fn real(&self, name: &str) -> PathBuf {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let from = root.join("../crates/twinecut/tests/archives").join(name);
            let to = self.folder.path().join(name);
            fs::copy(from, &to).expect("the archive is in the repository");
            to
        }

        fn start(&self, file: PathBuf) -> u32 {
            self.jobs.start(Wish::all_of(file), &Choices::default())
        }

        /// Waits for a state that is more than being busy.
        fn next(&self) -> State {
            loop {
                match self.heard.recv_timeout(Duration::from_secs(300)) {
                    Ok(Heard::Now(job)) => match job.state {
                        State::Waiting | State::Running { .. } => {}
                        state => return state,
                    },
                    other => panic!("{other:?} came instead of a state"),
                }
            }
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.folder.path())
                .expect("the folder is there")
                .map(|entry| entry.expect("it can be read").file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn unpacks_and_tells_where() {
        let desk = Desk::new();
        let id = desk.start(desk.real("deflate.zip"));
        let state = desk.next();
        let State::Done { path, name, .. } = &state else {
            panic!("{state:?}");
        };
        assert_eq!(name, "tree");
        assert!(path.as_ref().is_some_and(|path| path.is_dir()));
        assert_eq!(desk.jobs.result(id), *path);
        assert!(state.is_over());
        assert_eq!(desk.names(), ["deflate.zip", "tree"]);
        assert_eq!(desk.jobs.all().len(), 1);
        desk.jobs.forget(id);
        assert_eq!(desk.jobs.all().len(), 0);
        assert_eq!(desk.jobs.result(id), None);
    }

    #[test]
    fn asks_for_the_password_until_it_is_right() {
        let desk = Desk::new();
        let id = desk.start(desk.real("names.7z"));
        let choices = Choices::default();
        assert_eq!(desk.next(), State::Password { wrong: false });
        let answer = |text: &str| Answer::Password(text.to_owned());
        desk.jobs.answer(id, answer("not it"), &choices);
        assert_eq!(desk.next(), State::Password { wrong: true });
        desk.jobs.answer(id, answer("secret"), &choices);
        assert!(matches!(desk.next(), State::Done { .. }));
        // An answer to nobody does nothing.
        desk.jobs.answer(99, Answer::Large, &choices);
    }

    #[test]
    fn stopping_a_question_takes_the_job_away() {
        let desk = Desk::new();
        let id = desk.start(desk.real("aes256.zip"));
        assert_eq!(desk.next(), State::Password { wrong: false });
        desk.jobs.answer(id, Answer::Stop, &Choices::default());
        let last = desk.heard.recv_timeout(Duration::from_secs(300));
        assert!(
            matches!(last, Ok(Heard::Gone(gone)) if gone == id),
            "{last:?}"
        );
        assert_eq!(desk.names(), ["aes256.zip"]);
    }

    #[test]
    fn keeps_a_damaged_archive_only_when_asked() {
        let desk = Desk::new();
        let file = desk.real("pax.tar.gz");
        let whole = fs::read(&file).unwrap();
        fs::write(&file, &whole[..whole.len() / 2]).unwrap();
        let id = desk.start(file);
        let state = desk.next();
        assert!(matches!(&state, State::Damaged { problems } if !problems.is_empty()));
        assert!(state.needs_attention());
        assert_eq!(desk.names(), ["pax.tar.gz"]);
        desk.jobs.answer(id, Answer::Keep, &Choices::default());
        let State::Done { name, problems, .. } = desk.next() else {
            panic!("it was asked to keep it");
        };
        assert_eq!(name, "pax (damaged)");
        assert_ne!(problems.len(), 0);
    }

    #[test]
    fn a_cut_rar_offers_to_keep_what_is_whole() {
        let desk = Desk::new();
        let file = desk.real("rar4.rar");
        let whole = fs::read(&file).unwrap();
        fs::write(&file, &whole[..whole.len() * 85 / 100]).unwrap();
        let id = desk.start(file);
        let state = desk.next();
        assert!(
            matches!(&state, State::Damaged { problems } if !problems.is_empty()),
            "{state:?}"
        );
        desk.jobs.answer(id, Answer::Keep, &Choices::default());
        let State::Done { name, files, .. } = desk.next() else {
            panic!("it was asked to keep it");
        };
        assert_eq!(name, "rar4 (damaged)");
        assert_ne!(files, 0);
    }

    fn changed_name(trash: bool) -> (bool, Vec<Line>, bool) {
        let desk = Desk::new();
        let file = desk.real("long-name.zip");
        let choices = Choices {
            trash,
            ..Choices::default()
        };
        desk.jobs.start(Wish::all_of(file.clone()), &choices);
        let State::Done {
            problems, trashed, ..
        } = desk.next()
        else {
            panic!("it can be unpacked");
        };
        (trashed, problems, file.exists())
    }

    #[test]
    fn a_changed_name_is_shown() {
        let (_, problems, _) = changed_name(false);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].why.starts_with("is now "), "{problems:?}");
    }

    #[test]
    fn an_archive_with_a_changed_name_is_not_trashed() {
        let (trashed, _, stays) = changed_name(true);
        assert!(!trashed && stays);
    }

    #[test]
    fn a_file_that_is_no_archive_fails_with_a_reason() {
        let desk = Desk::new();
        let file = desk.folder.path().join("a.zip");
        fs::write(&file, "only text").unwrap();
        desk.start(file);
        let State::Failed { why } = desk.next() else {
            panic!("it is no archive");
        };
        assert!(why.contains("not an archive"), "{why}");
        desk.start(desk.folder.path().join("missing"));
        assert!(matches!(desk.next(), State::Failed { .. }));
    }

    #[test]
    fn stopping_for_a_quit_waits_until_the_jobs_are_gone() {
        let desk = Desk::new();
        let file = desk.real("aes256.zip");
        for _ in 0..4 {
            desk.start(file.clone());
        }
        assert_eq!(desk.next(), State::Password { wrong: false });
        assert!(desk.jobs.stop_and_wait(Duration::from_secs(60)));
        assert_eq!(desk.jobs.all(), [] as [Job; 0]);
        assert!(desk.jobs.stop_and_wait(Duration::ZERO));
    }

    #[test]
    fn the_others_wait_while_three_are_busy() {
        let desk = Desk::new();
        let file = desk.real("aes256.zip");
        for _ in 0..4 {
            desk.start(file.clone());
        }
        for _ in 0..3 {
            assert_eq!(desk.next(), State::Password { wrong: false });
        }
        let waiting = |jobs: &[Job]| {
            let waits = |job: &&Job| job.state == State::Waiting;
            jobs.iter().filter(waits).count()
        };
        assert_eq!(waiting(&desk.jobs.all()), 1);
        desk.jobs.stop_all();
        for _ in 0..4 {
            while !matches!(
                desk.heard.recv_timeout(Duration::from_secs(300)),
                Ok(Heard::Gone(_))
            ) {}
        }
        assert_eq!(desk.names(), ["aes256.zip"]);
    }

    #[test]
    fn packs_and_unpacks_again() {
        let desk = Desk::new();
        let folder = desk.folder.path().join("letters");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        let bundle = |name: &str, format, password: Option<&str>| Bundle {
            paths: vec![folder.clone()],
            folder: desk.folder.path().to_owned(),
            name: name.to_owned(),
            format,
            password: password.map(str::to_owned),
        };
        let choices = Choices::default();
        desk.jobs.pack(bundle("mine", Format::Zip, None), &choices);
        let State::Done { name, files, .. } = desk.next() else {
            panic!("it can be packed");
        };
        assert_eq!((name.as_str(), files), ("mine.zip", 1));
        desk.jobs.pack(bundle("mine", Format::Zip, None), &choices);
        assert!(matches!(desk.next(), State::Done { name, .. } if name == "mine 2.zip"));
        let id = desk
            .jobs
            .pack(bundle("locked", Format::SevenZip, Some("x")), &choices);
        assert!(matches!(desk.next(), State::Done { .. }));
        desk.start(desk.jobs.result(id).unwrap());
        assert_eq!(desk.next(), State::Password { wrong: false });
        desk.jobs.stop_all();
        for name in ["a/b", "", "..", ".hidden"] {
            let id = desk.jobs.pack(bundle(name, Format::Zip, None), &choices);
            loop {
                match desk.heard.recv_timeout(Duration::from_secs(300)) {
                    Ok(Heard::Now(job)) if job.id == id && job.state.is_over() => {
                        assert!(matches!(job.state, State::Failed { .. }), "{name}");
                        break;
                    }
                    Ok(_) => {}
                    Err(error) => panic!("{error}"),
                }
            }
        }
        let names = ["letters", "locked.7z", "mine 2.zip", "mine.zip"];
        assert_eq!(desk.names(), names);
    }

    #[test]
    fn only_the_last_of_what_went_well_stays_on_the_list() {
        let desk = Desk::new();
        let broken = desk.folder.path().join("a.zip");
        fs::write(&broken, "only text").unwrap();
        let failed = desk.start(broken);
        assert!(matches!(desk.next(), State::Failed { .. }));
        let file = desk.real("deflate.zip");
        for _ in 0..MOST_DONE + 3 {
            desk.start(file.clone());
            while !matches!(
                desk.heard.recv_timeout(Duration::from_secs(300)),
                Ok(Heard::Now(Job {
                    state: State::Done { .. },
                    ..
                }))
            ) {}
        }
        // The listener hears of the last ones a moment later.
        let mut patience = 100;
        while desk.jobs.all().len() > MOST_DONE + 1 && patience > 0 {
            std::thread::sleep(Duration::from_millis(20));
            patience -= 1;
        }
        let jobs = desk.jobs.all();
        assert_eq!(jobs.len(), MOST_DONE + 1);
        assert_eq!(jobs[0].id, failed);
    }

    #[test]
    fn offers_the_readings_that_differ() {
        let name = RawName::unknown(*b"\xc4\xe3.txt");
        let guess = twinecut_core::charset::guess([&name], None).unwrap();
        let offered = choices(&guess, &[name]);
        assert!(offered.len() > 1 && offered.len() <= MOST_CHOICES);
        let mut examples: Vec<_> = offered.iter().map(|choice| &choice.example).collect();
        examples.dedup();
        assert_eq!(examples.len(), offered.len());
        assert_eq!(choices(&guess, &[]), []);
    }

    #[test]
    fn looks_inside_and_says_when_it_needs_a_password() {
        let desk = Desk::new();
        let look = |name: &str, password: Option<&str>| {
            look_into(&desk.real(name), desk.jobs.reader(), password)
        };
        assert_eq!(look("deflate.zip", None).unwrap().items.len(), 11);
        let wrong = |result: Result<_, LookError>| result.map(drop).unwrap_err();
        let need = LookError::Password { wrong: false };
        assert_eq!(wrong(look("names.7z", None)), need);
        let need = LookError::Password { wrong: true };
        assert_eq!(wrong(look("names.7z", Some("x"))), need);
        assert!(look("names.7z", Some("secret")).is_ok());
    }
}

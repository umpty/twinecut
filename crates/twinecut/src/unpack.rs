//! `twinecut unpack` and `twinecut test`

use std::path::{Path, PathBuf};

use serde::Serialize;
use twinecut_core::archive::{Archive, Error, Settings, Stopper};
use twinecut_core::model::Fault;
use twinecut_core::place::Folder;
use twinecut_core::report::Outcome;

use crate::ask::{Terminal, given_password, language};
use crate::cli::{Common, FAILED, UNFINISHED, Unpack};
use crate::output::{Failure, Output};

/// What all commands need to open archives.
pub(crate) struct Session<'a> {
    common: &'a Common,
    password: Option<String>,
    program: PathBuf,
    stopper: Stopper,
}

impl<'a> Session<'a> {
    /// `None` when something is missing, which has been said then.
    pub(crate) fn new(common: &'a Common, output: &mut Output) -> Option<Self> {
        let password = match given_password(common.password_file.as_deref()) {
            Ok(password) => password,
            Err(error) => {
                output.error(&format!("the password could not be read: {error}"));
                return None;
            }
        };
        let program = match std::env::current_exe() {
            Ok(program) => program,
            Err(error) => {
                output.error(&format!("this program could not be found: {error}"));
                return None;
            }
        };
        let stopper = Stopper::default();
        let handle = stopper.clone();
        if let Err(error) = ctrlc::set_handler(move || handle.stop()) {
            output.error(&format!(
                "Ctrl-C will leave a hidden folder behind: {error}"
            ));
        }
        Some(Self {
            common,
            password,
            program,
            stopper,
        })
    }

    pub(crate) fn open(&self, file: &Path) -> Result<Archive, Error> {
        Archive::open(file, &self.program, self.stopper.clone())
    }

    pub(crate) fn settings(&self) -> Settings {
        Settings {
            password: self.password.clone(),
            charset: self.common.charset,
            language: language(),
            ..Settings::default()
        }
    }

    pub(crate) fn watch<'o>(&self, output: &'o mut Output, file: &Path) -> Terminal<'o> {
        let stdin_is_taken = self.common.password_file.as_deref() == Some(Path::new("-"));
        Terminal {
            output,
            archive: file.display().to_string(),
            may_ask: !stdin_is_taken && Terminal::can_ask(),
            quiet: self.common.quiet,
        }
    }

    pub(crate) fn check_stopped(&self) -> Result<(), Failure> {
        if self.stopper.is_stopped() {
            return Err(Failure::Stopped);
        }
        Ok(())
    }
}

/// The reason with what can be done about it.
pub(crate) fn why(error: &Error) -> String {
    let hint = match error {
        Error::Fault(Fault::PasswordNeeded) => ". Give it with --password-file",
        Error::Damaged(_) => ". --keep-damaged keeps what can be read",
        Error::Large => ". --large does it anyway",
        Error::Charset(guess, names) => {
            let name = names.first().cloned().unwrap_or_default();
            let mut seen = Vec::new();
            let choices: Vec<String> = guess
                .candidates
                .iter()
                .filter_map(|charset| {
                    let text = twinecut_core::names::text(&name, *charset);
                    (!seen.contains(&text)).then(|| {
                        seen.push(text.clone());
                        format!("{} for {text}", charset.name)
                    })
                })
                .take(4)
                .collect();
            return format!("{error}. Choose one with --charset: {}", choices.join(", "));
        }
        _ => "",
    };
    format!("{error}{hint}")
}

#[derive(Serialize)]
struct Pair {
    name: Option<String>,
    why: String,
}

#[derive(Serialize)]
struct Other {
    name: String,
    path: String,
}

#[derive(Serialize)]
struct Line {
    archive: String,
    path: Option<String>,
    files: u64,
    bytes: u64,
    left_out: Vec<Pair>,
    renamed: Vec<Other>,
    damaged: Vec<Pair>,
    notes: Vec<String>,
    error: Option<String>,
}

impl Line {
    fn new(archive: &str, outcome: &Outcome, error: Option<String>) -> Self {
        Self {
            archive: archive.to_owned(),
            path: outcome.path.as_ref().map(|path| path.display().to_string()),
            files: outcome.files,
            bytes: outcome.bytes,
            left_out: outcome
                .left_out
                .iter()
                .map(|left| Pair {
                    name: Some(left.name.clone()),
                    why: left.why.to_string(),
                })
                .collect(),
            renamed: outcome
                .renamed
                .iter()
                .map(|renamed| Other {
                    name: renamed.name.clone(),
                    path: renamed.now.clone(),
                })
                .collect(),
            damaged: outcome
                .damaged
                .iter()
                .map(|damaged| Pair {
                    name: damaged.name.clone(),
                    why: damaged.fault.to_string(),
                })
                .collect(),
            notes: outcome.notes.clone(),
            error,
        }
    }
}

pub(crate) fn unpack(arguments: &Unpack, output: &mut Output) -> Result<u8, Failure> {
    let common = &arguments.common;
    let Some(session) = Session::new(common, output) else {
        return Ok(FAILED);
    };
    let settings = Settings {
        only: arguments.only.clone(),
        folder: if arguments.folder {
            Folder::Always
        } else {
            Folder::WhenNeeded
        },
        keep_damaged: arguments.keep_damaged,
        large: arguments.large,
        ..session.settings()
    };
    let mut code = 0;
    for file in &common.archives {
        let shown = file.display().to_string();
        let into = arguments.to.clone().unwrap_or_else(|| folder_of(file));
        let mut parts = Vec::new();
        let result = session.open(file).and_then(|mut archive| {
            parts.clone_from(&archive.parts().files);
            archive.unpack(&into, &settings, &mut session.watch(output, file))
        });
        session.check_stopped()?;
        let (outcome, error) = match result {
            Ok(mut outcome) => {
                if outcome.path.is_none() {
                    outcome
                        .notes
                        .push("there is nothing to unpack in it".to_owned());
                }
                (outcome, None)
            }
            Err(Error::Damaged(damaged)) => {
                let outcome = Outcome {
                    damaged,
                    ..Outcome::default()
                };
                let is_damaged = outcome
                    .damaged
                    .iter()
                    .any(|damaged| matches!(damaged.fault, Fault::Damaged(_)));
                let what = if is_damaged {
                    "it is damaged"
                } else {
                    "not everything in it can be read"
                };
                let error = format!("{what}. --keep-damaged keeps what can be read");
                (outcome, Some(error))
            }
            Err(error) => (Outcome::default(), Some(why(&error))),
        };
        if error.is_some() || !outcome.is_complete() {
            code = FAILED;
        }
        tell(common, &shown, &outcome, error, output)?;
        if arguments.trash
            && outcome.path.is_some()
            && outcome.is_complete()
            && let Err(error) = trash::delete_all(&parts)
        {
            code = FAILED;
            output.error(&format!("{shown}: it could not go to the trash: {error}"));
        }
    }
    Ok(code)
}

fn folder_of(file: &Path) -> PathBuf {
    match file.parent() {
        Some(parent) if parent != Path::new("") => parent.to_owned(),
        _ => PathBuf::from("."),
    }
}

/// Everything that did not go as the archive has it, by name.
fn tell(
    common: &Common,
    shown: &str,
    outcome: &Outcome,
    error: Option<String>,
    output: &mut Output,
) -> Result<(), Failure> {
    for left in &outcome.left_out {
        output.error(&format!("{shown}: left out {}: {}", left.name, left.why));
    }
    for damaged in &outcome.damaged {
        match &damaged.name {
            Some(name) => output.error(&format!("{shown}: {name}: {}", damaged.fault)),
            None => output.error(&format!("{shown}: {}", damaged.fault)),
        }
    }
    if let Some(error) = &error {
        output.error(&format!("{shown}: nothing was unpacked: {error}"));
    }
    if !common.quiet {
        for renamed in &outcome.renamed {
            output.note(&format!("{shown}: {} is now {}", renamed.name, renamed.now));
        }
        for note in &outcome.notes {
            output.note(&format!("{shown}: {note}"));
        }
    }
    if common.json {
        output.json(&Line::new(shown, outcome, error))?;
    } else if let Some(path) = outcome.path.as_ref().filter(|_| !common.quiet) {
        output.line(&path.display().to_string())?;
    }
    Ok(())
}

pub(crate) fn test(common: &Common, output: &mut Output) -> Result<u8, Failure> {
    let Some(session) = Session::new(common, output) else {
        return Ok(UNFINISHED);
    };
    let mut code = 0;
    for file in &common.archives {
        let shown = file.display().to_string();
        let result = session.open(file).and_then(|mut archive| {
            let settings = session.settings();
            archive.test(&settings, &mut session.watch(output, file))
        });
        session.check_stopped()?;
        match result {
            Ok(outcome) => {
                let unread = outcome
                    .damaged
                    .iter()
                    .any(|damaged| !matches!(damaged.fault, Fault::Damaged(_)));
                if unread {
                    code = UNFINISHED;
                } else if !outcome.damaged.is_empty() {
                    code = code.max(FAILED);
                }
                let whole = outcome.damaged.is_empty();
                tell(common, &shown, &outcome, None, output)?;
                if whole && !common.json && !common.quiet {
                    output.line(&format!("{shown}: whole"))?;
                }
            }
            Err(error) => {
                code = UNFINISHED;
                output.error(&format!("{shown}: {}", why(&error)));
                if common.json {
                    let line = Line::new(&shown, &Outcome::default(), Some(why(&error)));
                    output.json(&line)?;
                }
            }
        }
    }
    Ok(code)
}

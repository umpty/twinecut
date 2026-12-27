//! Questions to the person at the terminal, and the answers that were given beforehand.

use std::fs::File;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::path::Path;

use twinecut_core::archive::{Progress, Watch};
use twinecut_core::charset::{Charset, Guess};
use twinecut_core::model::RawName;
use twinecut_core::names;

use crate::output::Output;

const VARIABLE: &str = "TWINECUT_PASSWORD";
const LONGEST: u64 = 64 << 10;
const CHOICES: usize = 9;

/// The password that was given with the command, before anybody is asked.
pub(crate) fn given_password(file: Option<&Path>) -> io::Result<Option<String>> {
    let Some(path) = file else {
        return match std::env::var(VARIABLE) {
            Ok(password) => Ok(Some(password)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => Err(io::Error::other(format!(
                "the password in {VARIABLE} is not UTF-8"
            ))),
        };
    };
    let mut line = String::new();
    if path == Path::new("-") {
        BufReader::new(io::stdin().take(LONGEST)).read_line(&mut line)?;
    } else {
        BufReader::new(File::open(path)?.take(LONGEST)).read_line(&mut line)?;
    }
    let password = line.trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        return Err(io::Error::other("the password file is empty"));
    }
    Ok(Some(password.to_owned()))
}

/// The language of the user: that of the terminal, and otherwise that of the system.
pub(crate) fn language() -> Option<String> {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .or_else(sys_locale::get_locale)
}

/// Asks on the terminal, when there is one.
pub(crate) struct Terminal<'a> {
    pub(crate) output: &'a mut Output,
    pub(crate) archive: String,
    pub(crate) may_ask: bool,
    pub(crate) quiet: bool,
}

impl Terminal<'_> {
    pub(crate) fn can_ask() -> bool {
        io::stdin().is_terminal() && io::stderr().is_terminal()
    }
}

impl Watch for Terminal<'_> {
    fn password(&mut self, wrong: bool) -> Option<String> {
        if !self.may_ask {
            return None;
        }
        self.output.erase();
        if wrong {
            self.output.note("This password is wrong.");
        }
        let question = format!("Password for {}: ", names::shown(&self.archive));
        rpassword::prompt_password(question)
            .ok()
            .filter(|password| !password.is_empty())
    }

    fn charset(&mut self, guess: &Guess, unclear: &[RawName]) -> Option<Charset> {
        if !self.may_ask {
            return None;
        }
        let name = unclear.first()?;
        self.output
            .note("The archive does not tell its character set. Which name is right?");
        let mut choices: Vec<Charset> = Vec::new();
        let mut seen = Vec::new();
        for charset in &guess.candidates {
            let text = names::text(name, *charset);
            if !seen.contains(&text) && choices.len() < CHOICES {
                self.output.note(&format!(
                    "  {}  {text}  ({}, {})",
                    choices.len() + 1,
                    charset.label,
                    charset.name
                ));
                choices.push(*charset);
                seen.push(text);
            }
        }
        write!(io::stderr(), "Number: ").ok()?;
        let mut answer = String::new();
        io::stdin().lock().read_line(&mut answer).ok()?;
        let number: usize = answer.trim().parse().ok()?;
        choices.get(number.checked_sub(1)?).copied()
    }

    fn progress(&mut self, progress: Progress) {
        if !self.quiet {
            self.output.progress(progress);
        }
    }
}

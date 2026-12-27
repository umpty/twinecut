//! The only place that writes to the terminal. Names of strangers cannot move the cursor here.

use std::io::{self, BufWriter, IsTerminal, StdoutLock, Write};
use std::time::{Duration, Instant};

use serde::Serialize;
use twinecut_core::archive::Progress;
use twinecut_core::names::shown;

use crate::size;

const FIRST: Duration = Duration::from_millis(500);
const EVERY: Duration = Duration::from_millis(100);

/// Why the program cannot go on.
pub(crate) enum Failure {
    /// Nobody reads the output any more.
    Closed,
    Output(io::Error),
    Stopped,
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::BrokenPipe {
            Self::Closed
        } else {
            Self::Output(error)
        }
    }
}

pub(crate) struct Output {
    out: BufWriter<StdoutLock<'static>>,
    /// Whether the line that shows the progress may be used.
    live: bool,
    drawn: bool,
    next: Instant,
}

impl Output {
    pub(crate) fn new() -> Self {
        let dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
        Self {
            out: BufWriter::new(io::stdout().lock()),
            live: io::stderr().is_terminal() && !dumb,
            drawn: false,
            next: Instant::now() + FIRST,
        }
    }

    /// One line of a result.
    pub(crate) fn line(&mut self, text: &str) -> Result<(), Failure> {
        self.erase();
        Ok(writeln!(self.out, "{}", shown(text))?)
    }

    pub(crate) fn json(&mut self, value: &impl Serialize) -> Result<(), Failure> {
        self.erase();
        let line = serde_json::to_string(value).map_err(|error| Failure::Output(error.into()))?;
        Ok(writeln!(self.out, "{line}")?)
    }

    pub(crate) fn bytes(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        Ok(self.out.write_all(bytes)?)
    }

    pub(crate) fn finish(&mut self) -> Result<(), Failure> {
        self.erase();
        Ok(self.out.flush()?)
    }

    /// One line about the work.
    pub(crate) fn note(&mut self, text: &str) {
        self.erase();
        // Without a working standard error output there is nowhere to say so.
        drop(self.out.flush());
        drop(writeln!(io::stderr(), "{}", shown(text)));
    }

    pub(crate) fn error(&mut self, text: &str) {
        self.note(&format!("twinecut: {text}"));
    }

    pub(crate) fn progress(&mut self, progress: Progress) {
        if !self.live || Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + EVERY;
        let Progress {
            files,
            bytes,
            total,
        } = progress;
        let percent = total.filter(|total| *total > 0).map(|total| {
            format!(
                "{}%, ",
                (bytes.min(total) * 100).checked_div(total).unwrap_or(0)
            )
        });
        let line = format!(
            "\r\x1b[K{}{}, {}",
            percent.unwrap_or_default(),
            size::count(files, "file"),
            size::bytes(bytes)
        );
        self.drawn = io::stderr().write_all(line.as_bytes()).is_ok();
    }

    pub(crate) fn erase(&mut self) {
        if std::mem::take(&mut self.drawn) {
            drop(io::stderr().write_all(b"\r\x1b[K"));
        }
    }
}

//! The command line: arguments in, output and exit code out.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use twinecut_core::charset::{self, Charset};
use twinecut_core::pack::Format;

use crate::output::{Failure, Output};
use crate::{list, pack, unpack};

pub(crate) const FAILED: u8 = 1;
pub(crate) const WRONG_USAGE: u8 = 2;
pub(crate) const UNFINISHED: u8 = 3;
const STOPPED: u8 = 130;

const HELP: &str = "\
Examples:
  twinecut unpack photos.zip
  twinecut list photos.zip
  twinecut pack photos

Exit codes:
  0    everything was done
  1    something was not unpacked or packed, or test found damage
  2    wrong usage
  3    test could not read an archive
  130  stopped by Ctrl-C or a termination signal";

const UNPACK_HELP: &str = "\
A single file or folder in an archive is put next to the archive under its own
name. More than one gets a folder with the name of the archive. Nothing that
exists is ever replaced: the new one gets a number.

The path of what was created goes to the standard output. What was left out,
renamed or damaged goes to the standard error output, and anything left out or
damaged makes the exit code 1. A damaged archive leaves nothing behind, unless
--keep-damaged is given.

A password is taken from --password-file, then from the environment variable
TWINECUT_PASSWORD, and is asked for on a terminal.

With --json every line is one archive:
  archive   the file as it was given
  path      what was created, or null
  files     how many files are in it
  bytes     how large they are together
  left_out  name and reason of what was not created or is not complete
  renamed   name in the archive and path here, where they differ
  damaged   name, or null for the archive itself, and what is wrong
  notes     what else is unusual about the archive
  error     why nothing was created, or null

Examples:
  twinecut unpack --to ~/Desktop photos.zip
  twinecut unpack --only docs/manual.pdf release.tar.gz
  twinecut unpack --password-file secret.txt backup.7z";

const LIST_HELP: &str = "\
With --json every line is one item:
  archive    the file as it was given
  name       the name in the archive
  kind       file, folder, link, same file, copy, attributes or special
  size       bytes after unpacking, or null
  modified   seconds since 1970, or null
  mode       permissions of Unix as a number, or null
  encrypted  whether the content has a password
  target     where a link points, or null

Example:
  twinecut list --json photos.zip";

const TEST_HELP: &str = "\
Reads everything in the archives and compares every size and checksum, without
writing anything. Some formats have none: a plain tar only shows that it is
complete.

Example:
  twinecut test photos.zip";

const PACK_HELP: &str = "\
The archive goes next to the first thing in it, under its name, or under the
name archive when there are more. Nothing that exists is ever replaced: the new
one gets a number. A file given with --output has to be new.

The archive is read back and compared before it gets its name. Links are stored
as links. The files .DS_Store of macOS stay out, and so do extended attributes
and owners.

A password makes a zip with AES of 256 bits, in which the names can still be
read, or a 7z in which they cannot. It is taken from --password-file or from the
environment variable TWINECUT_PASSWORD, or asked for with --password.

With --json the output is one object:
  path      the archive, or null
  files     how many files are in it
  bytes     how large they are together
  left_out  what an archive cannot hold
  error     why there is none, or null

Examples:
  twinecut pack photos
  twinecut pack --output backup.7z --password notes letters";

/// Unpacks and makes archives, and reads them in a process without rights
#[derive(Debug, Parser)]
#[command(name = "twinecut", version, after_help = HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Unpack archives
    #[command(after_help = UNPACK_HELP)]
    Unpack(Unpack),
    /// Show what is in archives
    #[command(after_help = LIST_HELP)]
    List(Common),
    /// Check whether archives are whole
    #[command(after_help = TEST_HELP)]
    Test(Common),
    /// Make a zip or a 7z
    #[command(after_help = PACK_HELP)]
    Pack(Pack),
    /// Print the completion script for a shell
    Completions { shell: clap_complete::Shell },
    /// Print the manual page of the program or of one command
    Man { command: Option<Page> },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Page {
    Unpack,
    List,
    Test,
    Pack,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Kind {
    Zip,
    #[value(name = "7z")]
    SevenZip,
}

impl From<Kind> for Format {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Zip => Self::Zip,
            Kind::SevenZip => Self::SevenZip,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct Pack {
    /// Files and folders
    #[arg(required = true, value_name = "PATH")]
    pub(crate) paths: Vec<PathBuf>,
    /// The archive to make, ending in .zip or .7z
    #[arg(long, short, value_name = "FILE")]
    pub(crate) output: Option<PathBuf>,
    /// The kind of archive. Without it the name decides, and otherwise zip
    #[arg(long)]
    pub(crate) format: Option<Kind>,
    /// Ask for a password on the terminal
    #[arg(long, conflicts_with = "password_file")]
    pub(crate) password: bool,
    /// Read the password from the first line of this file, or from the standard
    /// input with -
    #[arg(long, value_name = "FILE")]
    pub(crate) password_file: Option<PathBuf>,
    /// Print one JSON object
    #[arg(long)]
    pub(crate) json: bool,
    /// Print only errors
    #[arg(long, short)]
    pub(crate) quiet: bool,
}

#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch on the command line"
)]
pub(crate) struct Unpack {
    #[command(flatten)]
    pub(crate) common: Common,
    /// Unpack into this folder instead of next to the archive
    #[arg(long, value_name = "FOLDER")]
    pub(crate) to: Option<PathBuf>,
    /// Take only this file or folder, by its name in the list. Can be repeated
    #[arg(long, value_name = "NAME")]
    pub(crate) only: Vec<String>,
    /// Make a folder for the archive, also for a single file
    #[arg(long)]
    pub(crate) folder: bool,
    /// Keep the files that could be read from a damaged archive
    #[arg(long)]
    pub(crate) keep_damaged: bool,
    /// Unpack also what becomes more than 8 GiB and 200 times its size
    #[arg(long)]
    pub(crate) large: bool,
    /// Move the archive to the trash when everything in it was unpacked
    #[arg(long)]
    pub(crate) trash: bool,
}

#[derive(Debug, Args)]
pub(crate) struct Common {
    /// Archives. Of an archive in parts any part will do
    #[arg(required = true, value_name = "ARCHIVE")]
    pub(crate) archives: Vec<PathBuf>,
    /// Read the password from the first line of this file, or from the standard
    /// input with -
    #[arg(long, value_name = "FILE")]
    pub(crate) password_file: Option<PathBuf>,
    /// The character set of old names, such as `shift_jis`. It is found out
    /// without this option
    #[arg(long, value_name = "NAME", value_parser = parse_charset)]
    pub(crate) charset: Option<Charset>,
    /// Print one JSON object on every line
    #[arg(long)]
    pub(crate) json: bool,
    /// Print only errors
    #[arg(long, short)]
    pub(crate) quiet: bool,
}

fn parse_charset(name: &str) -> Result<Charset, String> {
    Charset::named(name).ok_or_else(|| {
        let known: Vec<_> = charset::ALL.iter().map(|charset| charset.name).collect();
        format!("known are {}", known.join(", "))
    })
}

pub(crate) fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = if error.use_stderr() { WRONG_USAGE } else { 0 };
            // There is nowhere left to report that the help could not be printed.
            drop(error.print());
            return ExitCode::from(code);
        }
    };
    let mut output = Output::new();
    let result = match cli.command {
        Command::Unpack(arguments) => unpack::unpack(&arguments, &mut output),
        Command::List(arguments) => list::list(&arguments, &mut output),
        Command::Test(arguments) => unpack::test(&arguments, &mut output),
        Command::Pack(arguments) => pack::pack(&arguments, &mut output),
        Command::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "twinecut", &mut script);
            output.bytes(&script).map(|()| 0)
        }
        Command::Man { command } => man(command).and_then(|page| output.bytes(&page).map(|()| 0)),
    };
    match result.and_then(|code| output.finish().map(|()| code)) {
        Ok(code) => ExitCode::from(code),
        Err(Failure::Closed) => ExitCode::SUCCESS,
        Err(Failure::Stopped) => ExitCode::from(STOPPED),
        Err(Failure::Output(error)) => {
            output.error(&format!("the output could not be written: {error}"));
            ExitCode::from(FAILED)
        }
    }
}

fn man(page: Option<Page>) -> Result<Vec<u8>, Failure> {
    let mut command = Cli::command();
    command.build();
    if let Some(page) = page {
        let (name, title) = match page {
            Page::Unpack => ("unpack", "twinecut-unpack"),
            Page::List => ("list", "twinecut-list"),
            Page::Test => ("test", "twinecut-test"),
            Page::Pack => ("pack", "twinecut-pack"),
        };
        if let Some(found) = command.find_subcommand(name) {
            command = found.clone().name(title);
        }
    }
    let mut text = Vec::new();
    clap_mangen::Man::new(command)
        .render(&mut text)
        .map_err(Failure::Output)?;
    Ok(text)
}

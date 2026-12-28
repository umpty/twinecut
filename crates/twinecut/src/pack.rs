//! `twinecut pack`

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use twinecut_core::archive::Stopper;
use twinecut_core::pack::{self, Error, Format, Order, Packed, Target};

use crate::ask::{Terminal, given_password};
use crate::cli::{FAILED, Pack, WRONG_USAGE};
use crate::output::{Failure, Output};

#[derive(Serialize)]
struct Line {
    path: Option<String>,
    files: u64,
    bytes: u64,
    left_out: Vec<String>,
    error: Option<String>,
}

/// The password that is given with the command, or typed twice.
fn password(arguments: &Pack) -> io::Result<Option<String>> {
    if !arguments.password {
        return given_password(arguments.password_file.as_deref());
    }
    if !Terminal::can_ask() {
        return Err(io::Error::other(
            "there is no terminal to ask for it. Use --password-file",
        ));
    }
    let first = rpassword::prompt_password("Password: ")?;
    if first.is_empty() {
        return Err(io::Error::other("it is empty"));
    }
    if rpassword::prompt_password("Once more: ")? != first {
        return Err(io::Error::other("the two are not the same"));
    }
    writeln!(io::stderr())?;
    Ok(Some(first))
}

/// Where the archive goes, and what kind it is.
fn target(arguments: &Pack) -> Result<(Target, Format), String> {
    let Some(file) = &arguments.output else {
        let first = arguments.paths.first().map(PathBuf::as_path);
        let folder = first.and_then(Path::parent).unwrap_or(Path::new("."));
        let format = arguments.format.unwrap_or(crate::cli::Kind::Zip);
        return Ok((Target::Folder(folder.to_owned()), format.into()));
    };
    let told = Format::of(file);
    let wanted = arguments.format.map(Format::from);
    match (told, wanted) {
        (Some(told), Some(wanted)) if told != wanted => Err(format!(
            "{} is no name for a {}",
            file.display(),
            wanted.ending()
        )),
        (None, None) => Err(format!(
            "{} does not end in .zip or .7z. Choose one with --format",
            file.display()
        )),
        (_, Some(format)) | (Some(format), None) => Ok((Target::File(file.clone()), format)),
    }
}

pub(crate) fn pack(arguments: &Pack, output: &mut Output) -> Result<u8, Failure> {
    let (target, format) = match target(arguments) {
        Ok(target) => target,
        Err(why) => {
            output.error(&why);
            return Ok(WRONG_USAGE);
        }
    };
    let prepared = password(arguments)
        .map_err(|error| format!("the password could not be read: {error}"))
        .and_then(|password| {
            let program = std::env::current_exe();
            let program =
                program.map_err(|error| format!("this program could not be found: {error}"))?;
            Ok((password, program))
        });
    let (password, program) = match prepared {
        Ok(prepared) => prepared,
        Err(why) => {
            output.error(&why);
            return Ok(FAILED);
        }
    };
    let stopper = Stopper::default();
    let handle = stopper.clone();
    if let Err(error) = ctrlc::set_handler(move || handle.stop()) {
        output.error(&format!("Ctrl-C will leave a hidden file behind: {error}"));
    }
    let order = Order {
        paths: &arguments.paths,
        target,
        format,
        password,
        reader: &program,
    };
    let mut watch = Terminal {
        output,
        archive: String::new(),
        may_ask: false,
        quiet: arguments.quiet,
    };
    let result = pack::pack(&order, &mut watch, &stopper);
    if matches!(result, Err(Error::Stopped)) {
        return Err(Failure::Stopped);
    }
    let error = result.as_ref().err().map(ToString::to_string);
    if let Some(error) = &error {
        output.error(&format!("nothing was packed: {error}"));
    }
    let packed = result.unwrap_or_else(|_| Packed {
        path: PathBuf::new(),
        files: 0,
        bytes: 0,
        left_out: Vec::new(),
    });
    for left in &packed.left_out {
        output.error(&format!("left out {left}: an archive cannot hold it"));
    }
    let code = if error.is_some() || !packed.left_out.is_empty() {
        FAILED
    } else {
        0
    };
    let path = packed.path.display().to_string();
    if arguments.json {
        output.json(&Line {
            path: error.is_none().then_some(path),
            files: packed.files,
            bytes: packed.bytes,
            left_out: packed.left_out,
            error,
        })?;
    } else if error.is_none() && !arguments.quiet {
        output.line(&path)?;
    }
    Ok(code)
}

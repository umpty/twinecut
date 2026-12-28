#![forbid(unsafe_code)]
//! The command, and the process without rights that it starts to read archives.

mod ask;
mod cli;
mod list;
mod output;
mod pack;
mod size;
mod unpack;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    if arguments
        .next()
        .is_some_and(|first| first == twinecut_core::archive::READER)
    {
        // Nobody reads what this process could say, and the other side notices its end.
        return ExitCode::from(u8::from(twinecut_core::archive::serve().is_err()));
    }
    cli::main()
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]
//! The application: opens archives that are double clicked, and shows a window only when there is
//! something to see.

mod bundle;
mod inside;
mod jobs;
mod memory;
mod menu;
mod reveal;
mod shell;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        use std::io::Write;
        // A program with a window has nowhere to say that this failed.
        drop(writeln!(
            std::io::stdout(),
            "twinecut-window {}",
            env!("CARGO_PKG_VERSION")
        ));
        return;
    }
    shell::run();
}

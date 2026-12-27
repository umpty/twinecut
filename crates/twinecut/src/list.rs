//! `twinecut list`

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;
use twinecut_core::archive::Listing;
use twinecut_core::model::{Item, Kind};
use twinecut_core::names;

use crate::cli::{Common, FAILED};
use crate::output::{Failure, Output};
use crate::size;
use crate::unpack::{Session, why};

#[derive(Serialize)]
struct Line<'a> {
    archive: String,
    name: &'a str,
    kind: &'static str,
    size: Option<u64>,
    modified: Option<i64>,
    mode: Option<u16>,
    encrypted: bool,
    target: Option<String>,
}

pub(crate) fn list(arguments: &Common, output: &mut Output) -> Result<u8, Failure> {
    let Some(session) = Session::new(arguments, output) else {
        return Ok(FAILED);
    };
    let mut code = 0;
    let many = arguments.archives.len() > 1;
    for file in &arguments.archives {
        let shown = file.display().to_string();
        let result = session.open(file).and_then(|mut archive| {
            let settings = session.settings();
            archive.list(&settings, &mut session.watch(output, file))
        });
        session.check_stopped()?;
        match result {
            Ok(listing) => {
                for note in &listing.notes {
                    output.note(&format!("{shown}: {note}"));
                }
                if many && !arguments.json {
                    output.line(&format!("{shown}:"))?;
                }
                for (name, item) in &listing.items {
                    if item.kind == Kind::Attributes && !arguments.json {
                        // They belong to a file that is in the list itself.
                        continue;
                    }
                    if arguments.json {
                        output.json(&line(&shown, name, item, &listing))?;
                    } else {
                        output.line(&row(name, item, &listing))?;
                    }
                }
            }
            Err(error) => {
                code = FAILED;
                output.error(&format!("{shown}: {}", why(&error)));
            }
        }
    }
    Ok(code)
}

fn target(item: &Item, listing: &Listing) -> Option<String> {
    match &item.kind {
        Kind::Link(target) | Kind::SameFile(target) | Kind::CopyOf(target) => {
            // In a 7z only unpacking tells it.
            (!target.bytes.is_empty()).then(|| names::text(target, listing.charset))
        }
        _ => None,
    }
}

fn line<'a>(archive: &str, name: &'a str, item: &Item, listing: &Listing) -> Line<'a> {
    Line {
        archive: archive.to_owned(),
        name,
        kind: match item.kind {
            Kind::File => "file",
            Kind::Folder => "folder",
            Kind::Link(_) => "link",
            Kind::SameFile(_) => "same file",
            Kind::CopyOf(_) => "copy",
            Kind::Attributes => "attributes",
            Kind::Special(_) => "special",
        },
        size: item.size,
        modified: item.modified.map(|moment| moment.seconds),
        mode: item.mode,
        encrypted: item.encrypted,
        target: target(item, listing),
    }
}

/// Size, moment and name, in columns.
fn row(name: &str, item: &Item, listing: &Listing) -> String {
    let size = item.size.map_or_else(String::new, size::bytes);
    let moment = item.modified.and_then(|moment| {
        let zone = if moment.wall {
            TimeZone::UTC
        } else {
            TimeZone::system()
        };
        let moment = Timestamp::from_second(moment.seconds).ok()?;
        let moment = moment.to_zoned_datetime(zone);
        Some(moment.strftime("%Y-%m-%d %H:%M").to_string())
    });
    let name = names::shown(name);
    let after = match &item.kind {
        Kind::Folder if !name.ends_with('/') => "/".to_owned(),
        Kind::Special(what) => format!("  ({what})"),
        _ => target(item, listing).map_or_else(String::new, |target| {
            format!(" -> {}", names::shown(&target))
        }),
    };
    let lock = if item.encrypted { "  (password)" } else { "" };
    format!(
        "{size:>10}  {:16}  {name}{after}{lock}",
        moment.unwrap_or_default()
    )
}

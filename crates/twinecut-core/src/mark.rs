//! The mark that a file came from the internet.
//!
//! macOS keeps it in an extended attribute and Windows in a second stream of the file. Both look at it
//! before they start a program, so it has to follow whatever comes out of a marked archive.

use std::io;
use std::path::Path;

#[cfg(any(target_os = "macos", windows))]
const MOST: usize = 16 << 10;

/// The mark of an archive, to be passed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark(Vec<u8>);

#[cfg(target_os = "macos")]
const NAME: &str = "com.apple.quarantine";

/// Reads the mark of a file. `None` when it has none, or when this system has no such thing.
#[cfg(target_os = "macos")]
pub fn read(file: &Path) -> io::Result<Option<Mark>> {
    let mark = xattr::get(file, NAME)?;
    Ok(mark.filter(|mark| mark.len() <= MOST).map(Mark))
}

#[cfg(windows)]
pub fn read(file: &Path) -> io::Result<Option<Mark>> {
    match std::fs::read(stream(file)) {
        Ok(mark) if mark.len() <= MOST => Ok(Some(Mark(mark))),
        // One that is too long was not made by Windows, but it says that there is a mark.
        Ok(_) => Ok(Some(Mark(b"[ZoneTransfer]\r\nZoneId=3\r\n".to_vec()))),
        // Disks without streams answer that the name is wrong.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename
            ) || error.raw_os_error() == Some(123) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "reading can fail on other systems"
)]
pub fn read(_: &Path) -> io::Result<Option<Mark>> {
    Ok(None)
}

#[cfg(windows)]
fn stream(file: &Path) -> std::path::PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

impl Mark {
    /// Gives a file the mark.
    #[cfg(target_os = "macos")]
    pub fn put(&self, file: &Path) -> io::Result<()> {
        xattr::set(file, NAME, &self.0)
    }

    #[cfg(windows)]
    pub fn put(&self, file: &Path) -> io::Result<()> {
        // Windows looks at the mark of files only.
        if file.symlink_metadata()?.is_file() {
            let mut options = std::fs::OpenOptions::new();
            // Asking for an empty file is refused when the file is hidden.
            let mut stream = options
                .write(true)
                .create(true)
                .truncate(false)
                .open(stream(file))?;
            io::Write::write_all(&mut stream, &self.0)?;
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[expect(
        clippy::unnecessary_wraps,
        clippy::unused_self,
        reason = "other systems write it, which can fail"
    )]
    pub fn put(&self, _: &Path) -> io::Result<()> {
        Ok(())
    }
}

//! Reading archives. Everything here runs in the process without rights.
//!
//! It gets its bytes by asking for them and gives back items and content. It never sees a path, opens
//! a file or decides where something is written.

mod apple;
mod bytes;
mod bzip2;
mod filter;
mod input;
mod iso;
mod pax;
mod rar;
mod seven;
mod tar;
mod time;
mod zip;

use std::cell::RefCell;
use std::io::{self, Read, Seek, Write};
use std::rc::Rc;

pub use input::Input;

use crate::model::{About, Fault, Item, Joint, Order, Task};
use crate::wire::{self, Command, PIECE, Report};

/// Where the bytes of the archive come from and where the reports go.
pub trait Host {
    /// Reads at most `length` bytes of a part. Fewer means that the part ends there.
    fn fetch(&mut self, part: u32, offset: u64, length: u32) -> io::Result<Vec<u8>>;
    fn tell(&mut self, report: &Report) -> io::Result<()>;
    fn content(&mut self, data: &[u8]) -> io::Result<()>;
    /// Makes sure that everything told so far arrives.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The host on the other side of two pipes.
struct Pipes<R, W> {
    from: R,
    to: W,
}

impl<R: Read, W: Write> Host for Pipes<R, W> {
    fn fetch(&mut self, part: u32, offset: u64, length: u32) -> io::Result<Vec<u8>> {
        let need = Report::Need {
            part,
            offset,
            length,
        };
        wire::send_report(&mut self.to, &need)?;
        self.to.flush()?;
        match wire::receive_command(&mut self.from)? {
            Command::Bytes(bytes) if bytes.len() <= length as usize => Ok(bytes),
            Command::Unreadable(why) => Err(fault_error(Fault::Input(why))),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    fn tell(&mut self, report: &Report) -> io::Result<()> {
        wire::send_report(&mut self.to, report)
    }

    fn content(&mut self, data: &[u8]) -> io::Result<()> {
        wire::send_data(&mut self.to, data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// Why reading stopped before the end.
#[derive(Debug)]
pub(crate) enum Stop {
    Fault(Fault),
    /// Nobody listens any more.
    Gone(io::Error),
}

impl From<Fault> for Stop {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

/// An error of reading is a fault of the archive. An error of telling is [`Stop::Gone`].
impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Fault(fault_of(error))
    }
}

pub(crate) type Result<T> = std::result::Result<T, Stop>;

/// Carries a fault through a reader of somebody else.
pub(crate) fn fault_error(fault: Fault) -> io::Error {
    io::Error::other(fault)
}

/// The fault that an error of reading stands for.
#[expect(
    clippy::needless_pass_by_value,
    reason = "it stands where an error is turned into something else"
)]
pub(crate) fn fault_of(error: io::Error) -> Fault {
    if let Some(fault) = error.get_ref().and_then(|inner| inner.downcast_ref()) {
        return Fault::clone(fault);
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => Fault::damaged("it ends early"),
        io::ErrorKind::OutOfMemory => Fault::Memory,
        _ => Fault::damaged(error.to_string()),
    }
}

/// What a format needs to tell its items.
pub(crate) struct Session {
    host: Rc<RefCell<dyn Host>>,
    task: Task,
    pub(crate) password: Option<String>,
    pub(crate) memory: u64,
}

impl Session {
    pub(crate) fn listing(&self) -> bool {
        self.task == Task::List
    }

    pub(crate) fn wants(&self, index: u64) -> bool {
        match &self.task {
            Task::List | Task::All => true,
            Task::Only(items) => items.binary_search(&index).is_ok(),
        }
    }

    fn tell(&self, report: &Report) -> Result<()> {
        self.host.borrow_mut().tell(report).map_err(Stop::Gone)
    }

    pub(crate) fn about(&self, format: impl Into<String>, bare: bool) -> Result<()> {
        self.tell(&Report::About(About {
            format: format.into(),
            bare,
        }))
    }

    pub(crate) fn note(&self, note: impl Into<String>) -> Result<()> {
        self.tell(&Report::Note(note.into()))
    }

    /// Tells an item that has no content.
    pub(crate) fn item(&self, item: Item) -> Result<()> {
        if self.wants(item.index) {
            self.tell(&Report::Item(Box::new(item)))?;
            self.tell(&Report::ItemEnd(None))?;
        }
        Ok(())
    }

    /// Tells an item of which the content cannot be read.
    pub(crate) fn unreadable(&self, item: Item, fault: Fault) -> Result<()> {
        if self.wants(item.index) {
            self.tell(&Report::Item(Box::new(item)))?;
            let fault = (!self.listing()).then_some(fault);
            self.tell(&Report::ItemEnd(fault))?;
        }
        Ok(())
    }

    /// Tells a file and its content, and returns the fault that the content has.
    pub(crate) fn file(&self, item: Item, content: &mut dyn Read) -> Result<Option<Fault>> {
        let size = item.size;
        self.tell(&Report::Item(Box::new(item)))?;
        if self.listing() {
            self.tell(&Report::ItemEnd(None))?;
            return Ok(None);
        }
        let mut writer = self.writer();
        let fault = match copy(content, &mut writer) {
            Ok(()) => size
                .filter(|size| *size != writer.written)
                .map(|_| Fault::damaged("it has another size than it says")),
            Err(Stop::Fault(fault)) => Some(fault),
            Err(gone) => return Err(gone),
        };
        self.tell(&Report::ItemEnd(fault.clone()))?;
        Ok(fault)
    }

    /// Tells a file of which `write` writes the content, for readers that push instead of pull.
    pub(crate) fn pushed(
        &self,
        item: Item,
        write: impl FnOnce(&mut dyn Write) -> std::result::Result<(), Fault>,
    ) -> Result<()> {
        self.tell(&Report::Item(Box::new(item)))?;
        let mut writer = self.writer();
        let result = write(&mut writer);
        if let Some(gone) = writer.gone {
            return Err(Stop::Gone(gone));
        }
        self.tell(&Report::ItemEnd(result.err()))
    }

    fn writer(&self) -> Content {
        Content {
            host: Rc::clone(&self.host),
            written: 0,
            gone: None,
        }
    }
}

struct Content {
    host: Rc<RefCell<dyn Host>>,
    written: u64,
    gone: Option<io::Error>,
}

impl Write for Content {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if let Err(error) = self.host.borrow_mut().content(data) {
            self.gone = Some(error);
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.written += data.len() as u64;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn copy(from: &mut dyn Read, to: &mut Content) -> Result<()> {
    let mut buffer = vec![0; PIECE / 4];
    loop {
        let read = match from.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if read == 0 {
            return Ok(());
        }
        if to.write_all(&buffer[..read]).is_err() {
            let error = to.gone.take();
            return Err(Stop::Gone(
                error.unwrap_or_else(|| io::ErrorKind::BrokenPipe.into()),
            ));
        }
    }
}

/// Reads up to the end of `buffer` and returns how much there was.
pub(crate) fn fill(from: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match from.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// Reads one archive for the process at the other end of two pipes.
///
/// An error means that the other end is gone.
pub fn serve(mut from: impl Read + 'static, to: impl Write + 'static) -> io::Result<()> {
    let Command::Order(order) = wire::receive_command(&mut from)? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let host: Rc<RefCell<dyn Host>> = Rc::new(RefCell::new(Pipes { from, to }));
    read(&host, order)?;
    host.borrow_mut().flush()
}

/// Reads one archive for `host`. An error means that the host does not listen any more.
pub fn read(host: &Rc<RefCell<dyn Host>>, order: Order) -> io::Result<()> {
    let Order {
        mut task,
        password,
        parts,
        joint,
        memory,
    } = order;
    if let Task::Only(items) = &mut task {
        items.sort_unstable();
    }
    let session = Session {
        host: Rc::clone(host),
        task,
        password,
        memory,
    };
    let end = match open(&session, host, &parts, joint) {
        Ok(()) => Report::Done,
        Err(Stop::Fault(fault)) => Report::Failed(fault),
        Err(Stop::Gone(error)) => return Err(error),
    };
    host.borrow_mut().tell(&end)
}

fn open(
    session: &Session,
    host: &Rc<RefCell<dyn Host>>,
    parts: &[u64],
    joint: Joint,
) -> Result<()> {
    if joint == Joint::Volumes {
        return rar::read(session, Input::volumes(host, parts));
    }
    let mut input = Input::joined(host, parts);
    if input.size() == 0 {
        return Err(Fault::damaged("it is empty").into());
    }
    if input.starts_with(b"7z\xbc\xaf\x27\x1c")? {
        return seven::read(session, input);
    }
    if input.starts_with(b"Rar!\x1a\x07")? {
        return rar::read(session, vec![input]);
    }
    if zip::is_zip(&mut input)? {
        return zip::read(session, input);
    }
    if input.starts_with(b"MZ")? || input.starts_with(b"\x7fELF")? {
        // A program that unpacks itself. The archive in it is read, and the program is never run.
        return rar::read(session, vec![input]);
    }
    if iso::is_iso(&mut input)? {
        return iso::read(session, input);
    }
    let head = input.at(0, filter::HEAD)?;
    input.rewind()?;
    if tar::is_tar(&head) {
        return tar::read_plain(session, input);
    }
    let (input, filters) = filter::unwrap(Box::new(input), &head, session.memory)?;
    let (head, input) = filter::peek(input)?;
    let ending = |last: &str| {
        let mut names: Vec<_> = std::iter::once(last)
            .chain(filters.iter().rev().copied())
            .filter(|name| !name.is_empty())
            .collect();
        names.dedup();
        names.join(".")
    };
    if tar::is_tar(&head) {
        return tar::read_wrapped(session, input, &ending("tar"));
    }
    if filters.is_empty() {
        // A program in front of an archive: a self extracting one.
        return Err(Fault::unsupported("this is not an archive that twinecut knows").into());
    }
    session.about(ending(""), true)?;
    bare(session, input)
}

/// Tells the one file in a stream that is only compressed.
fn bare(session: &Session, mut input: Box<dyn Read>) -> Result<()> {
    use crate::model::{Kind, RawName};
    let item = Item::new(0, RawName::default(), Kind::File);
    match session.file(item, &mut input)? {
        Some(fault) => Err(fault.into()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, RawName};

    struct Nobody;

    impl Host for Nobody {
        fn fetch(&mut self, _: u32, _: u64, _: u32) -> io::Result<Vec<u8>> {
            Ok(Vec::new())
        }

        fn tell(&mut self, _: &Report) -> io::Result<()> {
            Ok(())
        }

        fn content(&mut self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_file_of_another_size_than_it_says_is_damaged() {
        let session = Session {
            host: Rc::new(RefCell::new(Nobody)),
            task: Task::All,
            password: None,
            memory: 0,
        };
        for (told, whole) in [
            (None, true),
            (Some(4), true),
            (Some(3), false),
            (Some(5), false),
        ] {
            let mut item = Item::new(0, RawName::unicode("a"), Kind::File);
            item.size = told;
            let fault = session.file(item, &mut b"four".as_slice()).unwrap();
            assert_eq!(fault.is_none(), whole, "{told:?}");
        }
    }
}

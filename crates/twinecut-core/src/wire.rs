//! The messages between twinecut and its reading process.
//!
//! Neither side trusts the length or the content of a message. The reading process works on bytes of
//! strangers, so what it says may be a lie as well.

use std::io::{self, Read, Write};

use crate::model::{About, Fault, Item, Joint, Kind, Moment, Order, RawName, Task};

/// The largest piece of data in one message.
pub const PIECE: usize = 1 << 20;
const MAX_MESSAGE: usize = 64 << 20;
const MAX_NAME: usize = 1 << 20;
const MAX_ATTRIBUTES: usize = 256;

/// A message to the reading process.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Order(Order),
    /// The bytes it asked for. Fewer than asked for means that the part ends there.
    Bytes(Vec<u8>),
    /// The bytes could not be read.
    Unreadable(String),
}

/// A message from the reading process.
#[derive(Debug, PartialEq, Eq)]
pub enum Report {
    /// It wants bytes of the archive.
    Need {
        part: u32,
        offset: u64,
        length: u32,
    },
    About(About),
    Item(Box<Item>),
    Data(Vec<u8>),
    /// The item is complete, or what is wrong with it.
    ItemEnd(Option<Fault>),
    /// Something about the archive that is not a fault but should be known.
    Note(String),
    /// The whole archive was read.
    Done,
    /// Reading stopped.
    Failed(Fault),
}

fn bad(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

#[derive(Default)]
struct Packer(Vec<u8>);

impl Packer {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn bytes(&mut self, value: &[u8]) {
        self.u64(value.len() as u64);
        self.0.extend_from_slice(value);
    }

    fn option<T>(&mut self, value: Option<T>, pack: impl FnOnce(&mut Self, T)) {
        match value {
            None => self.u8(0),
            Some(value) => {
                self.u8(1);
                pack(self, value);
            }
        }
    }

    fn name(&mut self, name: &RawName) {
        self.u8(u8::from(name.unicode) | u8::from(name.backslash) << 1);
        self.bytes(&name.bytes);
    }
}

struct Unpacker<'a>(&'a [u8]);

impl<'a> Unpacker<'a> {
    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(count)
            .ok_or_else(|| bad("a message ends early"))?;
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.take(N)?
            .try_into()
            .map_err(|_| bad("a message ends early"))
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn length(&mut self, most: usize) -> io::Result<usize> {
        usize::try_from(self.u64()?)
            .ok()
            .filter(|length| *length <= most)
            .ok_or_else(|| bad("a message holds something too long"))
    }

    fn bytes(&mut self, most: usize) -> io::Result<Vec<u8>> {
        let length = self.length(most)?;
        Ok(self.take(length)?.to_vec())
    }

    fn text(&mut self) -> io::Result<String> {
        String::from_utf8(self.bytes(MAX_NAME)?).map_err(|_| bad("a message holds bad text"))
    }

    fn option<T>(
        &mut self,
        unpack: impl FnOnce(&mut Self) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(unpack(self)?)),
            _ => Err(bad("a message holds a bad option")),
        }
    }

    fn name(&mut self) -> io::Result<RawName> {
        let flags = self.u8()?;
        let (unicode, backslash) = (flags & 1 != 0, flags & 2 != 0);
        let bytes = self.bytes(MAX_NAME)?;
        if unicode && str::from_utf8(&bytes).is_err() {
            return Err(bad("a message holds a bad name"));
        }
        Ok(RawName {
            bytes,
            unicode,
            backslash,
        })
    }

    fn end<T>(self, value: T) -> io::Result<T> {
        if self.0.is_empty() {
            Ok(value)
        } else {
            Err(bad("a message is too long"))
        }
    }
}

const SPECIAL: [&str; 5] = ["device", "pipe", "socket", "junction", "unknown item"];

/// The words for an item that is never created.
pub mod special {
    pub const DEVICE: &str = super::SPECIAL[0];
    pub const PIPE: &str = super::SPECIAL[1];
    pub const SOCKET: &str = super::SPECIAL[2];
    pub const JUNCTION: &str = super::SPECIAL[3];
    pub const UNKNOWN: &str = super::SPECIAL[4];
}

fn pack_fault(out: &mut Packer, fault: &Fault) {
    match fault {
        Fault::Damaged(what) => {
            out.u8(1);
            out.bytes(what.as_bytes());
        }
        Fault::Unsupported(what) => {
            out.u8(2);
            out.bytes(what.as_bytes());
        }
        Fault::PasswordNeeded => out.u8(3),
        Fault::PasswordWrong => out.u8(4),
        Fault::Memory => out.u8(5),
        Fault::PartMissing(part) => {
            out.u8(6);
            out.u32(*part);
        }
        Fault::Input(what) => {
            out.u8(7);
            out.bytes(what.as_bytes());
        }
    }
}

fn unpack_fault(from: &mut Unpacker) -> io::Result<Fault> {
    Ok(match from.u8()? {
        1 => Fault::Damaged(from.text()?),
        2 => Fault::Unsupported(from.text()?),
        3 => Fault::PasswordNeeded,
        4 => Fault::PasswordWrong,
        5 => Fault::Memory,
        6 => Fault::PartMissing(from.u32()?),
        7 => Fault::Input(from.text()?),
        _ => return Err(bad("an unknown fault")),
    })
}

fn pack_item(out: &mut Packer, item: &Item) {
    out.u64(item.index);
    out.name(&item.name);
    match &item.kind {
        Kind::File => out.u8(0),
        Kind::Folder => out.u8(1),
        Kind::Link(target) => {
            out.u8(2);
            out.name(target);
        }
        Kind::SameFile(target) => {
            out.u8(3);
            out.name(target);
        }
        Kind::CopyOf(target) => {
            out.u8(4);
            out.name(target);
        }
        Kind::Attributes => out.u8(5),
        Kind::Special(what) => {
            out.u8(6);
            let known = SPECIAL.iter().position(|word| word == what);
            out.u8(known.map_or(4, |at| u8::try_from(at).unwrap_or(4)));
        }
    }
    out.option(item.size, Packer::u64);
    out.option(item.modified, |out, moment| {
        out.0.extend_from_slice(&moment.seconds.to_le_bytes());
        out.u32(moment.nanoseconds);
        out.u8(u8::from(moment.wall));
    });
    out.option(item.mode, |out, mode| out.u32(u32::from(mode)));
    out.u8(item.windows);
    out.u8(u8::from(item.encrypted));
    out.u64(item.attributes.len() as u64);
    for (name, value) in &item.attributes {
        out.bytes(name.as_bytes());
        out.bytes(value);
    }
}

fn unpack_item(from: &mut Unpacker) -> io::Result<Item> {
    let index = from.u64()?;
    let name = from.name()?;
    let kind = match from.u8()? {
        0 => Kind::File,
        1 => Kind::Folder,
        2 => Kind::Link(from.name()?),
        3 => Kind::SameFile(from.name()?),
        4 => Kind::CopyOf(from.name()?),
        5 => Kind::Attributes,
        6 => Kind::Special(
            SPECIAL
                .get(usize::from(from.u8()?))
                .ok_or_else(|| bad("an unknown kind of item"))?,
        ),
        _ => return Err(bad("an unknown kind of item")),
    };
    let size = from.option(Unpacker::u64)?;
    let modified = from.option(|from| {
        let seconds = i64::from_le_bytes(from.array()?);
        let nanoseconds = from.u32()?;
        if nanoseconds >= 1_000_000_000 {
            return Err(bad("a bad moment"));
        }
        Ok(Moment {
            seconds,
            nanoseconds,
            wall: from.u8()? != 0,
        })
    })?;
    let mode = from.option(|from| {
        u16::try_from(from.u32()?)
            .ok()
            .filter(|mode| mode & !0o777 == 0)
            .ok_or_else(|| bad("bad permissions"))
    })?;
    let windows = from.u8()?;
    let encrypted = from.u8()? != 0;
    let mut attributes = Vec::new();
    for _ in 0..from.length(MAX_ATTRIBUTES)? {
        attributes.push((from.text()?, from.bytes(MAX_MESSAGE)?));
    }
    Ok(Item {
        index,
        name,
        kind,
        size,
        modified,
        mode,
        windows,
        encrypted,
        attributes,
    })
}

fn send(to: &mut impl Write, kind: u8, parts: &[&[u8]]) -> io::Result<()> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    if length > MAX_MESSAGE {
        return Err(bad("a message is too long"));
    }
    let mut head = [0; 5];
    head[0] = kind;
    let length = u32::try_from(length).map_err(|_| bad("a message is too long"))?;
    head[1..].copy_from_slice(&length.to_le_bytes());
    to.write_all(&head)?;
    parts.iter().try_for_each(|part| to.write_all(part))
}

/// Reads one message. `None` is the end of the stream between two messages.
fn receive(from: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0; 5];
    let first = loop {
        match from.read(&mut head[..1]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            other => break other?,
        }
    };
    if first == 0 {
        return Ok(None);
    }
    from.read_exact(&mut head[1..])?;
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
    if length as usize > MAX_MESSAGE {
        return Err(bad("a message is too long"));
    }
    // The buffer grows with what arrives, so a length that is a lie costs nothing.
    let mut body = Vec::with_capacity((length as usize).min(PIECE));
    from.take(u64::from(length)).read_to_end(&mut body)?;
    if body.len() != length as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some((head[0], body)))
}

/// Sends a message to the reading process.
pub fn send_command(to: &mut impl Write, command: &Command) -> io::Result<()> {
    match command {
        Command::Order(order) => {
            let mut out = Packer::default();
            match &order.task {
                Task::List => out.u8(0),
                Task::All => out.u8(1),
                Task::Only(items) => {
                    out.u8(2);
                    out.u64(items.len() as u64);
                    for item in items {
                        out.u64(*item);
                    }
                }
            }
            out.option(order.password.as_deref(), |out, password| {
                out.bytes(password.as_bytes());
            });
            out.u64(order.parts.len() as u64);
            for size in &order.parts {
                out.u64(*size);
            }
            out.u8(match order.joint {
                Joint::Cut => 0,
                Joint::Volumes => 1,
            });
            out.u64(order.memory);
            send(to, 0, &[&out.0])
        }
        Command::Bytes(bytes) => send(to, 1, &[bytes]),
        Command::Unreadable(why) => send(to, 2, &[why.as_bytes()]),
    }
}

/// Reads a message from twinecut.
pub fn receive_command(from: &mut impl Read) -> io::Result<Command> {
    let (kind, body) = receive(from)?.ok_or(io::ErrorKind::UnexpectedEof)?;
    let mut from = Unpacker(&body);
    match kind {
        0 => {
            let task = match from.u8()? {
                0 => Task::List,
                1 => Task::All,
                2 => {
                    let count = from.length(MAX_MESSAGE / 8)?;
                    Task::Only((0..count).map(|_| from.u64()).collect::<io::Result<_>>()?)
                }
                _ => return Err(bad("an unknown task")),
            };
            let password = from.option(Unpacker::text)?;
            let count = from.length(MAX_MESSAGE / 8)?;
            let parts = (0..count).map(|_| from.u64()).collect::<io::Result<_>>()?;
            let joint = match from.u8()? {
                0 => Joint::Cut,
                1 => Joint::Volumes,
                _ => return Err(bad("an unknown joint")),
            };
            let memory = from.u64()?;
            from.end(Command::Order(Order {
                task,
                password,
                parts,
                joint,
                memory,
            }))
        }
        1 => Ok(Command::Bytes(body)),
        2 => Ok(Command::Unreadable(
            String::from_utf8_lossy(&body).into_owned(),
        )),
        _ => Err(bad("an unknown message")),
    }
}

/// Sends a piece of content without copying it first.
pub fn send_data(to: &mut impl Write, data: &[u8]) -> io::Result<()> {
    data.chunks(PIECE)
        .try_for_each(|piece| send(to, 3, &[piece]))
}

/// Sends a message to twinecut.
pub fn send_report(to: &mut impl Write, report: &Report) -> io::Result<()> {
    let mut out = Packer::default();
    let kind = match report {
        Report::Need {
            part,
            offset,
            length,
        } => {
            out.u32(*part);
            out.u64(*offset);
            out.u32(*length);
            0
        }
        Report::About(about) => {
            out.bytes(about.format.as_bytes());
            out.u8(u8::from(about.bare));
            1
        }
        Report::Item(item) => {
            pack_item(&mut out, item);
            2
        }
        Report::Data(data) => return send_data(to, data),
        Report::ItemEnd(fault) => {
            out.option(fault.as_ref(), pack_fault);
            4
        }
        Report::Note(note) => {
            out.bytes(note.as_bytes());
            5
        }
        Report::Done => 6,
        Report::Failed(fault) => {
            pack_fault(&mut out, fault);
            7
        }
    };
    send(to, kind, &[&out.0])
}

/// Reads a message from the reading process. `None` means that it ended.
pub fn receive_report(from: &mut impl Read) -> io::Result<Option<Report>> {
    let Some((kind, body)) = receive(from)? else {
        return Ok(None);
    };
    let mut from = Unpacker(&body);
    let report = match kind {
        0 => Report::Need {
            part: from.u32()?,
            offset: from.u64()?,
            length: from.u32()?,
        },
        1 => Report::About(About {
            format: from.text()?,
            bare: from.u8()? != 0,
        }),
        2 => Report::Item(Box::new(unpack_item(&mut from)?)),
        3 => return Ok(Some(Report::Data(body))),
        4 => Report::ItemEnd(from.option(unpack_fault)?),
        5 => Report::Note(from.text()?),
        6 => Report::Done,
        7 => Report::Failed(unpack_fault(&mut from)?),
        _ => return Err(bad("an unknown message")),
    };
    from.end(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Item {
        Item {
            index: 7,
            name: RawName::unknown(b"\x82t\x82".to_vec()),
            kind: Kind::Link(RawName::unicode("../x")),
            size: Some(9),
            modified: Some(Moment {
                seconds: -5,
                nanoseconds: 999_999_999,
                wall: true,
            }),
            mode: Some(0o755),
            windows: 3,
            encrypted: true,
            attributes: vec![("user.note".into(), b"x".to_vec())],
        }
    }

    fn there_and_back(report: &Report) {
        let mut bytes = Vec::new();
        send_report(&mut bytes, report).unwrap();
        assert_eq!(
            receive_report(&mut bytes.as_slice())
                .unwrap()
                .as_ref()
                .unwrap(),
            report
        );
        for end in 1..bytes.len() {
            assert!(receive_report(&mut &bytes[..end]).is_err(), "cut at {end}");
        }
    }

    #[test]
    fn every_report_survives_the_pipe_and_no_part_of_one_is_accepted() {
        let faults = [
            Fault::damaged("x"),
            Fault::unsupported("y"),
            Fault::PasswordNeeded,
            Fault::PasswordWrong,
            Fault::Memory,
            Fault::PartMissing(3),
            Fault::Input("z".into()),
        ];
        for fault in faults {
            there_and_back(&Report::Failed(fault.clone()));
            there_and_back(&Report::ItemEnd(Some(fault)));
        }
        for kind in [
            Kind::File,
            Kind::Folder,
            Kind::SameFile(RawName::unicode("a")),
            Kind::CopyOf(RawName::unicode("a")),
            Kind::Attributes,
            Kind::Special(special::DEVICE),
        ] {
            there_and_back(&Report::Item(Box::new(Item { kind, ..item() })));
        }
        there_and_back(&Report::Item(Box::new(item())));
        there_and_back(&Report::Need {
            part: 1,
            offset: 2,
            length: 3,
        });
        there_and_back(&Report::About(About {
            format: "zip".into(),
            bare: true,
        }));
        there_and_back(&Report::Data(b"content".to_vec()));
        there_and_back(&Report::Note("n".into()));
        there_and_back(&Report::Done);
    }

    #[test]
    fn every_command_survives_the_pipe() {
        for task in [Task::List, Task::All, Task::Only(vec![1, 5])] {
            for joint in [Joint::Cut, Joint::Volumes] {
                let command = Command::Order(Order {
                    task: task.clone(),
                    password: Some("geheim".into()),
                    parts: vec![1, 2],
                    joint,
                    memory: 5,
                });
                let mut bytes = Vec::new();
                send_command(&mut bytes, &command).unwrap();
                assert_eq!(receive_command(&mut bytes.as_slice()).unwrap(), command);
            }
        }
        for command in [
            Command::Bytes(vec![1, 2]),
            Command::Unreadable("gone".into()),
        ] {
            let mut bytes = Vec::new();
            send_command(&mut bytes, &command).unwrap();
            assert_eq!(receive_command(&mut bytes.as_slice()).unwrap(), command);
        }
    }

    #[test]
    fn refuses_what_a_captured_reader_could_send() {
        let huge = [3, 0xff, 0xff, 0xff, 0xff];
        assert!(receive_report(&mut huge.as_slice()).is_err());
        let unknown = [9, 0, 0, 0, 0];
        assert!(receive_report(&mut unknown.as_slice()).is_err());
        let mut mode = item();
        mode.mode = Some(0o4755);
        let mut bytes = Vec::new();
        send_report(&mut bytes, &Report::Item(Box::new(mode))).unwrap();
        assert!(receive_report(&mut bytes.as_slice()).is_err());
        let mut lie = item();
        lie.name = RawName {
            bytes: vec![0xff],
            unicode: true,
            backslash: true,
        };
        let mut bytes = Vec::new();
        send_report(&mut bytes, &Report::Item(Box::new(lie))).unwrap();
        assert!(receive_report(&mut bytes.as_slice()).is_err());
        assert!(receive_report(&mut [].as_slice()).unwrap().is_none());
    }
}

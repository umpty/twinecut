//! What an archive holds, as the reading process tells it and before any of it is believed.

/// A name as the archive stores it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawName {
    /// The bytes of the name, with `/` between its parts.
    pub bytes: Vec<u8>,
    /// Whether the archive says that the bytes are UTF-8. Otherwise the character set is not recorded.
    pub unicode: bool,
    /// Whether `\\` separates the parts as well, because the archive was made on Windows. It is only
    /// certain after decoding: in some character sets it is the second half of a character.
    pub backslash: bool,
}

impl RawName {
    pub fn unicode(name: impl Into<String>) -> Self {
        Self {
            bytes: name.into().into_bytes(),
            unicode: true,
            backslash: false,
        }
    }

    /// A name that ought to be UTF-8. When it is not, its character set counts as unknown.
    pub fn meant_as_unicode(bytes: impl Into<Vec<u8>>) -> Self {
        let bytes = bytes.into();
        Self {
            unicode: str::from_utf8(&bytes).is_ok(),
            backslash: false,
            bytes,
        }
    }

    pub fn unknown(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
            unicode: false,
            backslash: false,
        }
    }
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    /// A symbolic link and where it points.
    Link(RawName),
    /// A second name of a file that came earlier in the archive.
    SameFile(RawName),
    /// A copy of a file that came earlier in the archive.
    CopyOf(RawName),
    /// Attributes that macOS stored next to a file, for the item with this name.
    Attributes,
    /// Something a normal user cannot or should not create, such as a device.
    Special(&'static str),
}

/// A moment in seconds since 1970, and nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub seconds: i64,
    pub nanoseconds: u32,
    /// Whether it is what the clock on the wall showed, counted as if that were UTC. Some formats do
    /// not record the time zone.
    pub wall: bool,
}

/// One item of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Position in the archive. It is the same for every reading of the same archive.
    pub index: u64,
    pub name: RawName,
    pub kind: Kind,
    /// Size after unpacking, when the archive records it.
    pub size: Option<u64>,
    pub modified: Option<Moment>,
    /// The nine permission bits of Unix, when the archive records them.
    pub mode: Option<u16>,
    /// The attributes of Windows: 1 is read only, 2 is hidden.
    pub windows: u8,
    pub encrypted: bool,
    /// Extended attributes by name.
    pub attributes: Vec<(String, Vec<u8>)>,
}

impl Item {
    pub fn new(index: u64, name: RawName, kind: Kind) -> Self {
        Self {
            index,
            name,
            kind,
            size: None,
            modified: None,
            mode: None,
            windows: 0,
            encrypted: false,
            attributes: Vec::new(),
        }
    }
}

/// Why an archive or an item of it cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    #[error("it is damaged: {0}")]
    Damaged(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("it has a password")]
    PasswordNeeded,
    #[error("the password is wrong")]
    PasswordWrong,
    #[error("it needs more memory than twinecut allows")]
    Memory,
    #[error("part {0} is missing")]
    PartMissing(u32),
    #[error("the archive could not be read: {0}")]
    Input(String),
}

impl Fault {
    pub fn damaged(what: impl Into<String>) -> Self {
        Self::Damaged(what.into())
    }

    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Unsupported(what.into())
    }
}

/// What the reading process is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    /// Tell the items without their content.
    List,
    /// Tell the items and their content.
    All,
    /// Tell only these items, by their position, and their content.
    Only(Vec<u64>),
}

/// The first message to the reading process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub task: Task,
    pub password: Option<String>,
    /// The size of every part of the archive, in order.
    pub parts: Vec<u64>,
    /// How the parts belong together.
    pub joint: Joint,
    /// Most memory a decoder may ask for, in bytes.
    pub memory: u64,
}

/// How the parts of an archive belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joint {
    /// The archive was cut into pieces: put end to end they are the archive.
    Cut,
    /// Each part has headers of its own, as RAR does it.
    Volumes,
}

/// What the reading process tells about the archive as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    /// The name of the format, such as `zip` or `tar.gz`.
    pub format: String,
    /// It holds a single file without a name of its own, as `gz` does.
    pub bare: bool,
}

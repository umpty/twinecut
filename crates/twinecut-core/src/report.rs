//! What there is to tell after the work.

use std::path::PathBuf;

use crate::model::Fault;

/// Why an item of an archive was not created, although it could be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Left {
    #[error("it points outside of the folder")]
    Outside,
    #[error("it is too deep in folders")]
    TooDeep,
    #[error("this system does not take its name")]
    BadName,
    #[error("a file is where its folder should be")]
    Taken,
    #[error("it is a {0}")]
    Special(&'static str),
    #[error("the file that it is another name of is not there")]
    NoTarget,
    #[error("this system does not let you create links")]
    NoLinks,
    #[error("it is here without the mark that it was downloaded")]
    Mark,
    #[error("it is here without its attribute {0}")]
    Attribute(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub name: String,
    pub why: Left,
}

/// An item that got another name than it has in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub name: String,
    pub now: String,
}

/// An item that could not be read to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damaged {
    /// `None` for the archive itself.
    pub name: Option<String>,
    pub fault: Fault,
}

/// What came of unpacking.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// The file or folder that was created. `None` when there was nothing to create.
    pub path: Option<PathBuf>,
    pub files: u64,
    pub bytes: u64,
    pub left_out: Vec<LeftOut>,
    pub renamed: Vec<Renamed>,
    pub damaged: Vec<Damaged>,
    pub notes: Vec<String>,
}

impl Outcome {
    /// Whether everything that is in the archive is here.
    pub fn is_complete(&self) -> bool {
        self.left_out.is_empty() && self.damaged.is_empty()
    }

    /// Whether everything that is in the archive is here under the name that it has there.
    pub fn is_exact(&self) -> bool {
        self.is_complete() && self.renamed.is_empty()
    }
}

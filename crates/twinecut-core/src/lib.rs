#![forbid(unsafe_code)]
//! Unpacks archives, and makes them.
//!
//! What reads an archive is apart from what writes files. [`read`] runs in a process without rights and
//! tells what it finds over a pipe, see [`wire`]. [`archive`] starts that process, believes nothing of
//! what it says, and lets [`place`] write.

pub mod archive;
pub mod charset;
pub mod mark;
pub mod model;
pub mod names;
pub mod pack;
pub mod parts;
pub mod place;
pub mod read;
pub mod report;
pub mod wire;

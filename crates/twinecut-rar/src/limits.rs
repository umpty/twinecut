//! Caller-set bounds on everything an archive can ask for.

/// Bounds on what an archive may make the reader allocate, write or search. Every value has a safe
/// default for untrusted archives; raise or lower single fields from [`Limits::default`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Most memory the decoders may hold at once, in bytes: the dictionary (window) and the
    /// filter buffers, or the PPMd model. RAR 4 needs at most 4 MiB for LZSS and up to 256 MiB for
    /// PPMd; RAR 5 states its dictionary in each file header and may ask for up to 4 GiB.
    /// Default: 320 MiB.
    pub max_memory: u64,
    /// Largest unpacked size of one entry that will be extracted. Default: 8 GiB.
    pub max_entry_size: u64,
    /// Most bytes all extractions from one [`Archive`](crate::Archive) may write together.
    /// Default: 64 GiB.
    pub max_total_size: u64,
    /// Largest unpacked size divided by packed size, checked for entries larger than
    /// `ratio_floor`. Default: 4,096.
    pub max_ratio: u64,
    /// Entries at or below this unpacked size are not checked against `max_ratio`.
    /// Default: 16 MiB.
    pub ratio_floor: u64,
    /// Most headers (files, directories, links and service headers) an archive may list.
    /// Default: 200,000.
    pub max_entries: u32,
    /// Most volumes a multi-volume set may have. Default: 1,000.
    pub max_volumes: u32,
    /// How many bytes after the start of an executable stub to search for the archive.
    /// Default: 4 MiB.
    pub sfx_search: u32,
    /// List what can be read of an archive that ends in the middle, and let the entries that are
    /// cut fail when they are extracted. [`Archive::is_cut`](crate::Archive::is_cut) tells that it
    /// happened. Default: false, which refuses such an archive.
    pub partial: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_memory: 320 << 20,
            max_entry_size: 8 << 30,
            max_total_size: 64 << 30,
            max_ratio: 4096,
            ratio_floor: 16 << 20,
            max_entries: 200_000,
            max_volumes: 1000,
            sfx_search: 4 << 20,
            partial: false,
        }
    }
}

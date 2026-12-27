//! Numbers out of headers. Nothing here can go past the end of what was read.

/// Reads little endian numbers from a slice. Past its end everything is zero, and `short` tells.
pub(crate) struct Fields<'a> {
    bytes: &'a [u8],
    pub(crate) short: bool,
}

impl<'a> Fields<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            short: false,
        }
    }

    pub(crate) fn take(&mut self, count: usize) -> &'a [u8] {
        if let Some((head, rest)) = self.bytes.split_at_checked(count) {
            self.bytes = rest;
            head
        } else {
            self.short = true;
            self.bytes = &[];
            &[]
        }
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    fn array<const N: usize>(&mut self) -> [u8; N] {
        self.take(N).try_into().unwrap_or([0; N])
    }

    pub(crate) fn u8(&mut self) -> u8 {
        self.array::<1>()[0]
    }

    pub(crate) fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.array())
    }

    pub(crate) fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.array())
    }

    pub(crate) fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.array())
    }
}

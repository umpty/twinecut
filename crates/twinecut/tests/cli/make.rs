//! Archives that no honest program makes.

pub(crate) struct Tar(Vec<u8>);

impl Tar {
    pub(crate) fn new() -> Self {
        Self(Vec::new())
    }

    pub(crate) fn entry(mut self, kind: u8, name: &[u8], target: &[u8], data: &[u8]) -> Self {
        let mut head = [0; 512];
        head[..name.len()].copy_from_slice(name);
        head[100..107].copy_from_slice(b"0000644");
        head[108..115].copy_from_slice(b"0000000");
        head[116..123].copy_from_slice(b"0000000");
        head[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        head[136..147].copy_from_slice(b"14020064140");
        head[148..156].copy_from_slice(b"        ");
        head[156] = kind;
        head[157..157 + target.len()].copy_from_slice(target);
        head[257..265].copy_from_slice(b"ustar\x0000");
        let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
        head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        self.0.extend_from_slice(&head);
        self.0.extend_from_slice(data);
        self.0.resize(self.0.len().next_multiple_of(512), 0);
        self
    }

    pub(crate) fn file(self, name: &str, data: &[u8]) -> Self {
        self.entry(b'0', name.as_bytes(), b"", data)
    }

    pub(crate) fn link(self, name: &str, target: &str) -> Self {
        self.entry(b'2', name.as_bytes(), target.as_bytes(), b"")
    }

    pub(crate) fn hard_link(self, name: &str, target: &str) -> Self {
        self.entry(b'1', name.as_bytes(), target.as_bytes(), b"")
    }

    /// A folder that nobody may write into.
    pub(crate) fn locked_folder(self, name: &str) -> Self {
        let start = self.0.len();
        let mut tar = self.entry(b'5', name.as_bytes(), b"", b"");
        let head = &mut tar.0[start..start + 512];
        head[100..107].copy_from_slice(b"0000555");
        head[148..156].copy_from_slice(b"        ");
        let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
        head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        tar
    }

    pub(crate) fn done(mut self) -> Vec<u8> {
        self.0.resize(self.0.len() + 1024, 0);
        self.0
    }
}

struct File {
    name: Vec<u8>,
    data: Vec<u8>,
    start: usize,
    /// What the list says, which can be a lie.
    size: u32,
    mode: u32,
    system: u16,
}

pub(crate) struct Zip {
    bytes: Vec<u8>,
    files: Vec<File>,
}

impl Zip {
    pub(crate) fn new() -> Self {
        Self {
            bytes: Vec::new(),
            files: Vec::new(),
        }
    }

    pub(crate) fn file(self, name: impl AsRef<[u8]>, data: &[u8]) -> Self {
        self.made_on(3, name, data, 0o100_644)
    }

    pub(crate) fn link(self, name: &str, target: &str) -> Self {
        self.made_on(3, name, target.as_bytes(), 0o120_777)
    }

    pub(crate) fn made_on(
        mut self,
        system: u16,
        name: impl AsRef<[u8]>,
        data: &[u8],
        mode: u32,
    ) -> Self {
        let file = File {
            name: name.as_ref().to_vec(),
            data: data.to_vec(),
            start: self.bytes.len(),
            size: u32::try_from(data.len()).expect("the desk works"),
            mode,
            system,
        };
        self.bytes.extend_from_slice(b"PK\x03\x04");
        self.bytes.extend_from_slice(&common(&file));
        self.bytes.extend_from_slice(&file.name);
        self.bytes.extend_from_slice(&file.data);
        self.files.push(file);
        self
    }

    /// Lets the list say another size of the last file than it has.
    pub(crate) fn that_says(mut self, size: u32) -> Self {
        self.files.last_mut().expect("the desk works").size = size;
        self
    }

    /// Adds the last file once more to the list, under another name, without storing it again.
    pub(crate) fn once_more_as(mut self, name: &str) -> Self {
        let last = self.files.last().expect("the desk works");
        let again = File {
            name: name.as_bytes().to_vec(),
            data: last.data.clone(),
            ..*last
        };
        self.files.push(again);
        self
    }

    pub(crate) fn done(mut self) -> Vec<u8> {
        let start = self.bytes.len();
        for file in &self.files {
            self.bytes.extend_from_slice(b"PK\x01\x02");
            self.bytes
                .extend_from_slice(&(file.system << 8 | 0x14).to_le_bytes());
            self.bytes.extend_from_slice(&common(file));
            self.bytes.extend_from_slice(&[0; 6]);
            let attributes = if file.system == 3 {
                file.mode << 16
            } else {
                file.mode
            };
            self.bytes.extend_from_slice(&attributes.to_le_bytes());
            self.bytes.extend_from_slice(
                &u32::try_from(file.start)
                    .expect("the desk works")
                    .to_le_bytes(),
            );
            self.bytes.extend_from_slice(&file.name);
        }
        let size = u32::try_from(self.bytes.len() - start).expect("the desk works");
        let count = u16::try_from(self.files.len())
            .expect("the desk works")
            .to_le_bytes();
        self.bytes.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        self.bytes.extend_from_slice(&count);
        self.bytes.extend_from_slice(&count);
        self.bytes.extend_from_slice(&size.to_le_bytes());
        self.bytes
            .extend_from_slice(&u32::try_from(start).expect("the desk works").to_le_bytes());
        self.bytes.extend_from_slice(&[0; 2]);
        self.bytes
    }
}

/// What the header of a file and its line in the list share.
fn common(file: &File) -> Vec<u8> {
    let mut bytes = vec![20, 0, 0, 0, 0, 0];
    // 2021-03-04 05:06:08
    bytes.extend_from_slice(&0x28c4_u16.to_le_bytes());
    bytes.extend_from_slice(&0x5264_u16.to_le_bytes());
    bytes.extend_from_slice(&crc32fast::hash(&file.data).to_le_bytes());
    bytes.extend_from_slice(
        &u32::try_from(file.data.len())
            .expect("the desk works")
            .to_le_bytes(),
    );
    bytes.extend_from_slice(&file.size.to_le_bytes());
    bytes.extend_from_slice(
        &u16::try_from(file.name.len())
            .expect("the desk works")
            .to_le_bytes(),
    );
    bytes.extend_from_slice(&[0; 2]);
    bytes
}

pub(crate) fn gzip(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).expect("the desk works");
    encoder.finish().expect("the desk works")
}

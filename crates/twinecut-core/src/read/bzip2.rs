//! Decompresses bzip2.
//!
//! A block is what the Burrows-Wheeler transform made of at most 900 kB, as positions in a list of
//! recently used bytes, as Huffman codes. In front of all that runs of equal bytes were shortened.

use std::io::{self, BufRead, Read};

use super::fault_error;
use crate::model::Fault;

const BLOCK: u64 = 0x3141_5926_5359;
const END: u64 = 0x1772_4538_5090;
/// So many symbols use the same table.
const GROUP: usize = 50;
const LONGEST_CODE: usize = 20;
/// Codes up to this length are found at once.
const QUICK: usize = 10;
const MAX_SYMBOLS: usize = 258;
const CRC: [u32; 256] = crc_table();

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        #[expect(clippy::cast_possible_truncation, reason = "it is below 256")]
        let mut value = (byte as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            value = (value << 1) ^ (if value >> 31 == 1 { 0x04c1_1db7 } else { 0 });
            bit += 1;
        }
        table[byte] = value;
        byte += 1;
    }
    table
}

fn damaged(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Reads bits, the highest first.
struct Bits<R> {
    input: R,
    held: u64,
    count: u32,
}

impl<R: BufRead> Bits<R> {
    /// Makes sure that `need` bits are there, and takes whole bytes until there are `wanted`. More
    /// than needed is only right within a block, because behind every block come 80 bits.
    fn fill(&mut self, need: u32, wanted: u32) -> io::Result<()> {
        while self.count < need {
            let buffer = self.input.fill_buf()?;
            if buffer.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let mut used = 0;
            for byte in buffer {
                if self.count >= wanted {
                    break;
                }
                self.held = self.held << 8 | u64::from(*byte);
                self.count += 8;
                used += 1;
            }
            self.input.consume(used);
        }
        Ok(())
    }

    fn take(&mut self, count: u32) -> io::Result<u32> {
        self.fill(count, count)?;
        self.count -= count;
        let value = self.held >> self.count & ((1 << count) - 1);
        Ok(u32::try_from(value).unwrap_or(u32::MAX))
    }

    fn flag(&mut self) -> io::Result<bool> {
        Ok(self.take(1)? == 1)
    }

    fn mark(&mut self) -> io::Result<u64> {
        Ok(u64::from(self.take(24)?) << 24 | u64::from(self.take(24)?))
    }
}

/// The codes of one table.
struct Codes {
    /// The symbol and the length of what starts with these bits, or zero for a longer code.
    quick: Vec<u16>,
    /// For every length one more than the last code, moved to the longest length.
    limits: [u32; LONGEST_CODE + 2],
    /// What to add to a code of a length to find its symbol.
    starts: [i32; LONGEST_CODE + 2],
    symbols: Vec<u16>,
}

impl Codes {
    fn new(lengths: &[u8]) -> io::Result<Self> {
        let mut codes = Self {
            quick: vec![0; 1 << QUICK],
            limits: [0; LONGEST_CODE + 2],
            starts: [0; LONGEST_CODE + 2],
            symbols: Vec::with_capacity(lengths.len()),
        };
        let mut code = 0_u32;
        for length in 1..=LONGEST_CODE {
            codes.starts[length] =
                i32::try_from(codes.symbols.len()).unwrap_or(0) - code.cast_signed();
            for (symbol, _) in lengths
                .iter()
                .enumerate()
                .filter(|(_, other)| usize::from(**other) == length)
            {
                let symbol = u16::try_from(symbol).unwrap_or(0);
                if code >> length != 0 {
                    return Err(damaged("a table of codes is wrong"));
                }
                if let Some(free) = QUICK.checked_sub(length) {
                    let start = (code as usize) << free;
                    let entry = symbol << 5 | u16::try_from(length).unwrap_or(0);
                    codes.quick[start..start + (1 << free)].fill(entry);
                }
                codes.symbols.push(symbol);
                code += 1;
            }
            codes.limits[length] = code << (LONGEST_CODE - length);
            code <<= 1;
        }
        Ok(codes)
    }

    fn next<R: BufRead>(&self, bits: &mut Bits<R>) -> io::Result<u16> {
        if bits.count < 20 {
            bits.fill(20, 49)?;
        }
        let ahead = usize::try_from(bits.held >> (bits.count - 20) & 0xf_ffff).unwrap_or(0);
        let entry = self.quick[ahead >> (LONGEST_CODE - QUICK)];
        if entry != 0 {
            bits.count -= u32::from(entry & 31);
            return Ok(entry >> 5);
        }
        let ahead = u32::try_from(ahead).unwrap_or(0);
        for length in QUICK + 1..=LONGEST_CODE {
            if ahead < self.limits[length] {
                let code = (ahead >> (LONGEST_CODE - length)).cast_signed();
                let at = usize::try_from(code + self.starts[length]).ok();
                let symbol = at.and_then(|at| self.symbols.get(at));
                bits.count -= u32::try_from(length).unwrap_or(0);
                return symbol.copied().ok_or_else(|| damaged("a code is wrong"));
            }
        }
        Err(damaged("a code is wrong"))
    }
}

/// The bytes that were used last, with the latest in front.
struct Recent(Vec<u8>);

impl Recent {
    fn take(&mut self, at: usize) -> io::Result<u8> {
        let byte = *self.0.get(at).ok_or_else(|| damaged("a code is wrong"))?;
        self.0.copy_within(..at, 1);
        self.0[0] = byte;
        Ok(byte)
    }
}

pub(crate) struct Decoder<R> {
    bits: Bits<R>,
    /// The most bytes in a block. Zero before the header was read.
    most: usize,
    /// The block: in the lowest byte what stands there, above it where to go from there.
    block: Vec<u32>,
    /// What is left of the block, and the entry that led here.
    left: usize,
    entry: u32,
    last: u8,
    same: u8,
    repeat: u8,
    crc: u32,
    told_crc: u32,
    whole_crc: u32,
    in_block: bool,
    ended: bool,
}

impl<R: BufRead> Decoder<R> {
    pub(crate) fn new(input: R) -> Self {
        Self {
            bits: Bits {
                input,
                held: 0,
                count: 0,
            },
            most: 0,
            block: Vec::new(),
            left: 0,
            entry: 0,
            last: 0,
            same: 0,
            repeat: 0,
            crc: 0,
            told_crc: 0,
            whole_crc: 0,
            in_block: false,
            ended: false,
        }
    }

    /// What follows the end.
    pub(crate) fn into_inner(self) -> R {
        self.bits.input
    }

    fn close_block(&mut self) -> io::Result<()> {
        if !self.crc != self.told_crc {
            return Err(damaged("a checksum does not match"));
        }
        self.whole_crc = self.whole_crc.rotate_left(1) ^ self.told_crc;
        self.in_block = false;
        Ok(())
    }

    /// Reads the next block, or the end.
    fn next_block(&mut self) -> io::Result<()> {
        if self.most == 0 {
            let head = self.bits.take(24)?;
            let level = self.bits.take(8)?.wrapping_sub(u32::from(b'0'));
            if head != 0x42_5a68 || !(1..=9).contains(&level) {
                return Err(damaged("its header is wrong"));
            }
            self.most = level as usize * 100_000;
        }
        match self.bits.mark()? {
            BLOCK => {}
            END => {
                let told = self.bits.take(16)? << 16 | self.bits.take(16)?;
                if told != self.whole_crc {
                    return Err(damaged("a checksum does not match"));
                }
                self.ended = true;
                return Ok(());
            }
            _ => return Err(damaged("a block does not start where it should")),
        }
        self.told_crc = self.bits.take(16)? << 16 | self.bits.take(16)?;
        if self.bits.flag()? {
            return Err(fault_error(Fault::unsupported(
                "it was made by bzip2 0.9, in a form that twinecut does not read",
            )));
        }
        let first = self.bits.take(24)? as usize;
        self.read_block()?;
        self.entry = *self
            .block
            .get(first)
            .ok_or_else(|| damaged("a block starts outside of itself"))?;
        self.left = self.block.len();
        (self.last, self.same, self.repeat) = (0, 0, 0);
        self.crc = u32::MAX;
        self.in_block = true;
        Ok(())
    }

    /// The tables of a block, and which of them every group of symbols uses.
    fn tables(&mut self, symbols: usize) -> io::Result<(Vec<Codes>, Vec<u8>)> {
        let count = self.bits.take(3)? as usize;
        let groups = self.bits.take(15)? as usize;
        if !(2..=6).contains(&count) || groups == 0 {
            return Err(damaged("a block has no tables"));
        }
        let mut recent = Recent((0..6).collect());
        let mut choices = Vec::with_capacity(groups);
        for _ in 0..groups {
            let mut at = 0;
            while self.bits.flag()? {
                at += 1;
                if at == count {
                    return Err(damaged("a table does not exist"));
                }
            }
            choices.push(recent.take(at)?);
        }
        let mut tables = Vec::with_capacity(count);
        for _ in 0..count {
            let mut lengths = [0; MAX_SYMBOLS];
            let mut length = self.bits.take(5)?;
            for told in &mut lengths[..symbols] {
                loop {
                    if !(1..=20).contains(&length) {
                        return Err(damaged("a table of codes is wrong"));
                    }
                    if !self.bits.flag()? {
                        break;
                    }
                    length = if self.bits.flag()? {
                        length - 1
                    } else {
                        length + 1
                    };
                }
                *told = u8::try_from(length).unwrap_or(0);
            }
            tables.push(Codes::new(&lengths[..symbols])?);
        }
        Ok((tables, choices))
    }

    fn read_block(&mut self) -> io::Result<()> {
        let ranges = self.bits.take(16)?;
        let mut used = Vec::new();
        for range in 0..16_u8 {
            if ranges >> (15 - range) & 1 == 0 {
                continue;
            }
            let bytes = self.bits.take(16)?;
            used.extend(
                (0..16)
                    .filter(|low| bytes >> (15 - low) & 1 == 1)
                    .map(|low| range << 4 | low),
            );
        }
        if used.is_empty() {
            return Err(damaged("a block is empty"));
        }
        // Two symbols for the length of a run, one for every byte but the first, and the end.
        let symbols = used.len() + 2;
        let end = used.len() + 1;
        let (tables, choices) = self.tables(symbols)?;
        let mut recent = Recent(used);
        let mut counts = [0_usize; 256];
        let (mut run, mut weight) = (0_usize, 1_usize);
        self.block.clear();
        for choice in choices {
            let table = tables
                .get(usize::from(choice))
                .ok_or_else(|| damaged("a table does not exist"))?;
            for _ in 0..GROUP {
                let symbol = usize::from(table.next(&mut self.bits)?);
                if symbol < 2 {
                    run += weight << symbol;
                    weight <<= 1;
                    if run > self.most {
                        return Err(damaged("a block is larger than it can be"));
                    }
                    continue;
                }
                if run > 0 {
                    let byte = recent.0[0];
                    counts[usize::from(byte)] += run;
                    self.block.resize(self.block.len() + run, byte.into());
                    (run, weight) = (0, 1);
                }
                if self.block.len() > self.most {
                    return Err(damaged("a block is larger than it can be"));
                }
                if symbol == end {
                    return self.connect(&counts);
                }
                let byte = recent.take(symbol - 1)?;
                counts[usize::from(byte)] += 1;
                self.block.push(byte.into());
            }
        }
        Err(damaged("a block has no end"))
    }

    /// Writes into every place where the byte behind it stands, which turns the transform back.
    fn connect(&mut self, counts: &[usize; 256]) -> io::Result<()> {
        if self.block.is_empty() || self.block.len() > self.most {
            return Err(damaged("a block has a wrong size"));
        }
        let mut places = [0; 256];
        let mut sum = 0;
        for (place, count) in places.iter_mut().zip(counts) {
            *place = sum;
            sum += count;
        }
        for at in 0..self.block.len() {
            let place = &mut places[(self.block[at] & 0xff) as usize];
            self.block[*place] |= u32::try_from(at).unwrap_or(0) << 8;
            *place += 1;
        }
        Ok(())
    }

    fn put(&mut self, byte: u8) -> u8 {
        self.crc = self.crc << 8 ^ CRC[usize::from(self.crc.to_be_bytes()[0] ^ byte)];
        byte
    }
}

impl<R: BufRead> Read for Decoder<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut written = 0;
        while written < out.len() && !self.ended {
            if self.repeat > 0 {
                self.repeat -= 1;
                out[written] = self.put(self.last);
                written += 1;
            } else if self.left > 0 {
                // The entry points at the place of the next byte.
                self.entry = self.block[(self.entry >> 8) as usize];
                self.left -= 1;
                let byte = self.entry.to_le_bytes()[0];
                if self.same == 4 {
                    self.repeat = byte;
                    self.same = 0;
                    continue;
                }
                self.same = if byte == self.last && self.same > 0 {
                    self.same + 1
                } else {
                    1
                };
                self.last = byte;
                out[written] = self.put(byte);
                written += 1;
            } else if written > 0 {
                // What is there goes out before anything can go wrong with the rest.
                break;
            } else {
                if self.in_block {
                    self.close_block()?;
                }
                self.next_block()?;
            }
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hello` with a line end, by bzip2 1.0.8.
    const HELLO: &[u8] = b"BZh91AY&SY\xc1\xc0\x80\xe2\x00\x00\x01\x41\x00\x00\x10\x02\x44\xa0\x00\x30\xcd\x00\xc3\x46\x29\x97\x17\x72\x45\x38\x50\x90\xc1\xc0\x80\xe2";

    fn decode(bytes: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        Decoder::new(bytes).read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn stops_exactly_at_the_end() {
        let bytes = [HELLO, b"more"].concat();
        let mut decoder = Decoder::new(bytes.as_slice());
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"hello\n");
        assert_eq!(decoder.into_inner(), b"more");
    }

    #[test]
    fn every_changed_bit_and_every_cut_is_noticed() {
        for cut in 0..HELLO.len() {
            assert!(decode(&HELLO[..cut]).is_err(), "{cut}");
        }
        for bit in 0..HELLO.len() * 8 {
            // The level only says how large a block may be.
            if bit / 8 == 3 {
                continue;
            }
            let mut bytes = HELLO.to_vec();
            bytes[bit / 8] ^= 1 << (bit % 8);
            // Some bits fill up tables that are never used.
            if let Ok(out) = decode(&bytes) {
                assert_eq!(out, b"hello\n", "{bit}");
            }
        }
    }
}

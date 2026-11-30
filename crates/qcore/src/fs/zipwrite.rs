//! Writing zips: entries copied as they are stored in another zip (no
//! recompression) or added from bytes, with Zip64 past 4 GB.

use super::RawEntry;
use std::io::{self, Seek, Write};

struct Central {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    csize: u64,
    size: u64,
    offset: u64,
}

/// A zip being written to `W`; call [`Self::finish`] at the end.
pub struct ZipWriter<W: Write + Seek> {
    out: W,
    entries: Vec<Central>,
}

const BIG: u64 = 0xFFFF_FFFF;

/// Feeds an entry's bytes to the sink it is given; false when they couldn't
/// all be read.
pub type Source<'a> = dyn FnMut(&mut dyn FnMut(&[u8]) -> bool) -> bool + 'a;
/// 1980-01-01 00:00 in DOS time.
const DOS_DATE: u16 = 0x21;

impl<W: Write + Seek> ZipWriter<W> {
    pub fn new(out: W) -> Self {
        Self { out, entries: Vec::new() }
    }

    /// Adds an entry exactly as stored elsewhere ([`super::Pack::raw`]).
    pub fn add_raw(&mut self, name: &str, e: &RawEntry) -> io::Result<()> {
        self.add(name, e.method, e.crc, e.size, &e.data)
    }

    /// Adds `data`, deflated when `compress` and that makes it smaller.
    pub fn add_bytes(&mut self, name: &str, data: &[u8], compress: bool) -> io::Result<()> {
        let crc = super::crc32(0, data);
        if compress {
            let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
            if packed.len() < data.len() {
                return self.add(name, 8, crc, data.len() as u64, &packed);
            }
        }
        self.add(name, 0, crc, data.len() as u64, data)
    }

    /// Adds an entry stored uncompressed whose bytes come from `src` in
    /// chunks (so a big pak never has to sit in memory). `size` and `crc`
    /// must be right; the local header is written first.
    pub fn add_stored_stream(&mut self, name: &str, size: u64, crc: u32, src: &mut Source<'_>) -> io::Result<()> {
        let offset = self.out.stream_position()?;
        self.local_header(name.as_bytes(), 0, crc, size, size)?;
        let mut written = 0u64;
        let mut err = None;
        let ok = src(&mut |chunk| match self.out.write_all(chunk) {
            Ok(()) => {
                written += chunk.len() as u64;
                true
            }
            Err(e) => {
                err = Some(e);
                false
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
        if !ok || written != size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{name}: couldn't read it")));
        }
        self.entries.push(Central { name: name.as_bytes().to_vec(), method: 0, crc, csize: size, size, offset });
        Ok(())
    }

    fn add(&mut self, name: &str, method: u16, crc: u32, size: u64, data: &[u8]) -> io::Result<()> {
        let offset = self.out.stream_position()?;
        let csize = data.len() as u64;
        self.local_header(name.as_bytes(), method, crc, csize, size)?;
        self.out.write_all(data)?;
        self.entries.push(Central { name: name.as_bytes().to_vec(), method, crc, csize, size, offset });
        Ok(())
    }

    fn local_header(&mut self, name: &[u8], method: u16, crc: u32, csize: u64, size: u64) -> io::Result<()> {
        let big = csize >= BIG || size >= BIG;
        let mut h = Vec::with_capacity(30 + name.len() + 20);
        h.extend(0x0403_4b50u32.to_le_bytes());
        for v in [if big { 45 } else { 20 }, 0x0800, method, 0, DOS_DATE] {
            h.extend(u16::to_le_bytes(v));
        }
        h.extend(crc.to_le_bytes());
        for v in [csize, size] {
            h.extend((if big { BIG } else { v } as u32).to_le_bytes());
        }
        h.extend((name.len() as u16).to_le_bytes());
        h.extend((if big { 20u16 } else { 0 }).to_le_bytes());
        h.extend_from_slice(name);
        if big {
            h.extend(1u16.to_le_bytes());
            h.extend(16u16.to_le_bytes());
            h.extend(size.to_le_bytes());
            h.extend(csize.to_le_bytes());
        }
        self.out.write_all(&h)
    }

    /// Writes the central directory and returns the output.
    pub fn finish(mut self) -> io::Result<W> {
        let cd_start = self.out.stream_position()?;
        let mut cd = Vec::new();
        for e in &self.entries {
            let mut z64 = Vec::new();
            for v in [e.size, e.csize, e.offset] {
                if v >= BIG {
                    z64.extend(v.to_le_bytes());
                }
            }
            cd.extend(0x0201_4b50u32.to_le_bytes());
            let ver = if z64.is_empty() { 20 } else { 45 };
            for v in [ver, ver, 0x0800, e.method, 0, DOS_DATE] {
                cd.extend(u16::to_le_bytes(v));
            }
            cd.extend(e.crc.to_le_bytes());
            for v in [e.csize, e.size] {
                cd.extend((v.min(BIG) as u32).to_le_bytes());
            }
            let elen = if z64.is_empty() { 0 } else { 4 + z64.len() as u16 };
            for v in [e.name.len() as u16, elen, 0, 0, 0] {
                cd.extend(v.to_le_bytes());
            }
            cd.extend(0u32.to_le_bytes());
            cd.extend((e.offset.min(BIG) as u32).to_le_bytes());
            cd.extend_from_slice(&e.name);
            if !z64.is_empty() {
                cd.extend(1u16.to_le_bytes());
                cd.extend((z64.len() as u16).to_le_bytes());
                cd.extend(z64);
            }
        }
        self.out.write_all(&cd)?;
        let (count, cd_len) = (self.entries.len() as u64, cd.len() as u64);
        let mut t = Vec::new();
        if count >= 0xFFFF || cd_len >= BIG || cd_start >= BIG {
            let rec = cd_start + cd_len;
            t.extend(0x0606_4b50u32.to_le_bytes());
            t.extend(44u64.to_le_bytes());
            t.extend(45u16.to_le_bytes());
            t.extend(45u16.to_le_bytes());
            t.extend(0u32.to_le_bytes());
            t.extend(0u32.to_le_bytes());
            for v in [count, count, cd_len, cd_start] {
                t.extend(v.to_le_bytes());
            }
            t.extend(0x0706_4b50u32.to_le_bytes());
            t.extend(0u32.to_le_bytes());
            t.extend(rec.to_le_bytes());
            t.extend(1u32.to_le_bytes());
        }
        t.extend(0x0605_4b50u32.to_le_bytes());
        t.extend(0u32.to_le_bytes());
        for _ in 0..2 {
            t.extend((count.min(0xFFFF) as u16).to_le_bytes());
        }
        t.extend((cd_len.min(BIG) as u32).to_le_bytes());
        t.extend((cd_start.min(BIG) as u32).to_le_bytes());
        t.extend(0u16.to_le_bytes());
        self.out.write_all(&t)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

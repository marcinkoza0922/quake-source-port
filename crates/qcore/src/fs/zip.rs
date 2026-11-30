//! Zip (PK3) reading: the central directory (with Zip64), entries inside a
//! window of a bigger file (a stored pk3 inside a zip), and streamed inflate
//! for reading part of a file or copying one out without holding it whole.

use super::*;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

/// General purpose flag bit 0: the entry is encrypted.
const ENCRYPTED: u16 = 1;

impl Pack {
    pub fn load_pk3(path: &Path) -> Option<Pack> {
        let len = crate::vfs::open_read(path).ok()?.seek(SeekFrom::End(0)).ok()?;
        Self::load_pk3_at(path, 0, len)
    }

    /// A zip occupying `len` bytes at `base` of `path` (all offsets inside it
    /// are relative to `base`).
    pub fn load_pk3_at(path: &Path, base: u64, len: u64) -> Option<Pack> {
        let mut f = crate::vfs::open_read(path).ok()?;
        let flen = len;
        let tail_len = flen.min(22 + 65535);
        let mut tail = vec![0u8; tail_len as usize];
        f.seek(SeekFrom::Start(base + flen - tail_len)).ok()?;
        f.read_exact(&mut tail).ok()?;
        let eocd = (0..=tail.len().checked_sub(22)?).rev().find(|&i| tail[i..i + 4] == *b"PK\x05\x06")?;
        let mut r = Reader::at(&tail, eocd + 10).ok()?;
        let mut count = r.u16().ok()? as u64;
        let mut cd_size = r.u32().ok()? as u64;
        let mut cd_ofs = r.u32().ok()? as u64;
        // Zip64 end of central directory: its locator sits right before the
        // classic record and holds the real count, size and offset.
        if (count == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_ofs == 0xFFFF_FFFF)
            && let Some(loc) = eocd.checked_sub(20).filter(|&l| tail[l..l + 4] == *b"PK\x06\x07")
        {
            let rec = u64::from_le_bytes(tail[loc + 8..loc + 16].try_into().ok()?);
            let mut z = [0u8; 56];
            f.seek(SeekFrom::Start(base + rec)).ok()?;
            f.read_exact(&mut z).ok()?;
            if z[..4] != *b"PK\x06\x06" {
                return None;
            }
            let q = |o: usize| u64::from_le_bytes(z[o..o + 8].try_into().unwrap_or_default());
            (count, cd_size, cd_ofs) = (q(32), q(40), q(48));
        }
        if cd_size > flen || count > cd_size / 46 + 1 {
            return None;
        }
        let mut cd = vec![0u8; cd_size as usize];
        f.seek(SeekFrom::Start(base + cd_ofs)).ok()?;
        f.read_exact(&mut cd).ok()?;
        let mut r = Reader::new(&cd);
        let mut pack = Pack { path: path.into(), entries: HashMap::new(), names: Vec::new(), unreadable: Vec::new() };
        for _ in 0..count {
            if r.bytes(4).ok()? != b"PK\x01\x02" {
                return None;
            }
            r.skip(4).ok()?;
            let flags = r.u16().ok()?;
            let method = r.u16().ok()?;
            r.skip(4).ok()?;
            let crc = r.u32().ok()?;
            let mut csize = r.u32().ok()? as u64;
            let mut size = r.u32().ok()? as u64;
            let nlen = r.u16().ok()? as usize;
            let elen = r.u16().ok()? as usize;
            let clen = r.u16().ok()? as usize;
            r.skip(8).ok()?;
            let mut local = r.u32().ok()? as u64;
            let name = String::from_utf8_lossy(r.bytes(nlen).ok()?).into_owned();
            // Zip64 (some archivers write it even for small files): sizes and
            // offset of 0xFFFFFFFF are in the 0x0001 extra field, in this order.
            let mut extra = Reader::new(r.bytes(elen).ok()?);
            while let (Ok(id), Ok(len)) = (extra.u16(), extra.u16()) {
                let Ok(body) = extra.bytes(len as usize) else { break };
                if id == 1 {
                    let mut z = Reader::new(body);
                    for v in [&mut size, &mut csize, &mut local] {
                        if *v == 0xFFFF_FFFF {
                            let (Ok(lo), Ok(hi)) = (z.u32(), z.u32()) else { break };
                            *v = u64::from(lo) | (u64::from(hi) << 32);
                        }
                    }
                }
            }
            r.skip(clen).ok()?;
            if name.ends_with('/') {
                continue;
            }
            if (method != 0 && method != 8) || flags & ENCRYPTED != 0 {
                pack.unreadable.push(norm(&name));
                continue;
            }
            // offset points at local header; resolved lazily on read.
            pack.insert(&name, Entry { offset: base + local, size, csize, method: method | 0x8000, crc });
        }
        Some(pack)
    }

    /// Entries the game can't read (an unsupported compression method or
    /// encryption), lowercased.
    pub fn unreadable(&self) -> &[String] {
        &self.unreadable
    }

    /// Where the entry's data starts in the file, and how it is stored.
    pub(super) fn locate(&self, f: &mut dyn crate::vfs::ReadSeek, e: &Entry) -> Option<u64> {
        if e.method & 0x8000 == 0 {
            return Some(e.offset);
        }
        let mut lh = [0u8; 30];
        f.seek(SeekFrom::Start(e.offset)).ok()?;
        f.read_exact(&mut lh).ok()?;
        if lh[..4] != *b"PK\x03\x04" {
            return None;
        }
        let n = u16::from_le_bytes([lh[26], lh[27]]) as u64;
        let x = u16::from_le_bytes([lh[28], lh[29]]) as u64;
        Some(e.offset + 30 + n + x)
    }

    /// A stored entry's (offset, length) in the file, for mounting an
    /// archive kept inside this one in place.
    pub fn stored_span(&self, name: &str) -> Option<(u64, u64)> {
        let e = *self.entries.get(&norm(name))?;
        if e.method & 0x7fff != 0 {
            return None;
        }
        let mut f = crate::vfs::open_read(&self.path).ok()?;
        Some((self.locate(&mut *f, &e)?, e.size))
    }

    /// (method, crc32, unpacked size) of an entry: 0 = stored, 8 = deflate.
    pub fn meta(&self, name: &str) -> Option<(u16, u32, u64)> {
        self.entries.get(&norm(name)).map(|e| (e.method & 0x7fff, e.crc, e.size))
    }

    /// The entry as it is stored: (method, crc32, size, compressed bytes),
    /// for copying it into another zip without recompressing.
    pub fn raw(&self, name: &str) -> Option<RawEntry> {
        let e = *self.entries.get(&norm(name))?;
        let method = e.method & 0x7fff;
        if !matches!(method, 0 | 8) {
            return None;
        }
        let mut f = crate::vfs::open_read(&self.path).ok()?;
        let ofs = self.locate(&mut *f, &e)?;
        if e.csize > f.seek(SeekFrom::End(0)).ok()? {
            return None;
        }
        let mut data = vec![0u8; usize::try_from(e.csize).ok()?];
        f.seek(SeekFrom::Start(ofs)).ok()?;
        f.read_exact(&mut data).ok()?;
        Some(RawEntry { method, crc: e.crc, size: e.size, data })
    }

    /// `len` bytes from `offset` of a file, reading (and for deflate,
    /// inflating) no further than needed. Shorter at the end of the file.
    pub fn read_at(&self, name: &str, offset: u64, len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        let end = offset.saturating_add(len as u64);
        let mut pos = 0u64;
        self.stream(name, &mut |chunk| {
            let (start, stop) = (pos, pos + chunk.len() as u64);
            pos = stop;
            if stop > offset && start < end {
                let a = offset.saturating_sub(start) as usize;
                let b = (end.min(stop) - start) as usize;
                out.extend_from_slice(&chunk[a..b]);
            }
            pos < end
        })?;
        Some(out)
    }

    /// Feeds the file's bytes to `sink` in chunks until it returns false or
    /// the file ends. None when the data is bad or can't be read.
    pub fn stream(&self, name: &str, sink: &mut dyn FnMut(&[u8]) -> bool) -> Option<()> {
        let e = *self.entries.get(&norm(name))?;
        let mut f = crate::vfs::open_read(&self.path).ok()?;
        let ofs = self.locate(&mut *f, &e)?;
        f.seek(SeekFrom::Start(ofs)).ok()?;
        let mut input = vec![0u8; 1 << 16];
        let mut left = e.csize;
        match e.method & 0x7fff {
            0 => {
                while left > 0 {
                    let n = input.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                    f.read_exact(&mut input[..n]).ok()?;
                    left -= n as u64;
                    if !sink(&input[..n]) {
                        break;
                    }
                }
                Some(())
            }
            8 => {
                let mut st = InflateState::new_boxed(DataFormat::Raw);
                let mut output = vec![0u8; 1 << 18];
                let (mut have, mut at) = (0usize, 0usize);
                let mut written = 0u64;
                loop {
                    if at == have && left > 0 {
                        let n = input.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                        f.read_exact(&mut input[..n]).ok()?;
                        left -= n as u64;
                        (have, at) = (n, 0);
                    }
                    let flush = if left == 0 { MZFlush::Finish } else { MZFlush::None };
                    let r = inflate(&mut st, &input[at..have], &mut output, flush);
                    at += r.bytes_consumed;
                    written += r.bytes_written as u64;
                    if written > e.size {
                        return None;
                    }
                    if r.bytes_written > 0 && !sink(&output[..r.bytes_written]) {
                        return Some(());
                    }
                    match r.status {
                        Ok(MZStatus::StreamEnd) => return (written == e.size).then_some(()),
                        Ok(_) => {}
                        Err(MZError::Buf) if r.bytes_written > 0 || r.bytes_consumed > 0 => {}
                        Err(_) => return None,
                    }
                    if left == 0 && at == have && r.bytes_written == 0 && r.bytes_consumed == 0 {
                        return None;
                    }
                }
            }
            _ => None,
        }
    }
}

/// A zip entry as stored ([`Pack::raw`]).
#[derive(Clone, Debug)]
pub struct RawEntry {
    /// 0 = stored, 8 = deflate.
    pub method: u16,
    pub crc: u32,
    pub size: u64,
    pub data: Vec<u8>,
}

/// CRC-32 (IEEE), continuing from `crc` (start with 0).
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
            }
            *v = c;
        }
        t
    });
    let mut c = !crc;
    for &b in data {
        c = t[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

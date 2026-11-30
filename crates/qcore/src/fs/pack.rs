use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    pub(super) offset: u64,
    pub(super) size: u64,
    pub(super) csize: u64,
    /// 0 = stored, 8 = deflate; bit 15 set = PK3 local header not resolved yet.
    pub(super) method: u16,
    /// Zip CRC-32 (0 in a PAK).
    pub(super) crc: u32,
}

/// A PAK or PK3 archive index (file data is read on demand).
#[derive(Debug)]
pub struct Pack {
    pub path: PathBuf,
    pub(super) entries: HashMap<String, Entry>,
    pub(super) names: Vec<String>,
    /// Zip entries with a compression method or encryption we can't read.
    pub(super) unreadable: Vec<String>,
}

pub(super) fn norm(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_ascii_lowercase()
}

impl Pack {
    pub fn load_pak(path: &Path) -> Option<Pack> {
        let len = crate::vfs::open_read(path).ok()?.seek(SeekFrom::End(0)).ok()?;
        Self::load_pak_at(path, 0, len)
    }

    /// A PAK occupying `len` bytes at `base` of `path` (a pak stored inside a zip).
    pub fn load_pak_at(path: &Path, base: u64, len: u64) -> Option<Pack> {
        let mut f = crate::vfs::open_read(path).ok()?;
        let mut hdr = [0u8; 12];
        f.seek(SeekFrom::Start(base)).ok()?;
        f.read_exact(&mut hdr).ok()?;
        let mut r = Reader::new(&hdr);
        if r.bytes(4).ok()? != b"PACK" {
            return None;
        }
        let ofs = r.i32().ok()?;
        let dlen = r.i32().ok()?;
        if ofs < 0 || dlen < 0 || dlen % 64 != 0 {
            return None;
        }
        if dlen as u64 > len {
            return None;
        }
        let mut dir = vec![0u8; dlen as usize];
        f.seek(SeekFrom::Start(base + ofs as u64)).ok()?;
        f.read_exact(&mut dir).ok()?;
        let mut r = Reader::new(&dir);
        let mut pack = Pack { path: path.into(), entries: HashMap::new(), names: Vec::new(), unreadable: Vec::new() };
        while r.remaining() >= 64 {
            let name = r.fixed_str(56).ok()?;
            let fo = r.i32().ok()?;
            let fl = r.i32().ok()?;
            if fo < 0 || fl < 0 || fo as u64 + fl as u64 > len {
                return None;
            }
            let (o, l) = (base + fo as u64, fl as u64);
            pack.insert(&name, Entry { offset: o, size: l, csize: l, method: 0, crc: 0 });
        }
        Some(pack)
    }

    pub(super) fn insert(&mut self, name: &str, e: Entry) {
        let n = norm(name);
        if self.entries.insert(n.clone(), e).is_none() {
            self.names.push(n);
        }
    }

    /// Renames every entry with `f` (None drops it): a zip's game dir root
    /// moved to the top, maps lying loose moved into `maps/`. The first
    /// entry to take a name keeps it.
    pub fn remap(&mut self, f: impl Fn(&str) -> Option<String>) {
        let old = std::mem::take(&mut self.names);
        let mut entries = std::mem::take(&mut self.entries);
        for n in old {
            if let (Some(to), Some(e)) = (f(&n), entries.remove(&n))
                && !self.entries.contains_key(&norm(&to))
            {
                self.insert(&to, e);
            }
        }
        self.unreadable = std::mem::take(&mut self.unreadable).into_iter().filter_map(|n| f(&n)).collect();
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(&norm(name))
    }

    /// Unpacked size of a file, as the archive says ([`Self::read`] gives no more).
    pub fn size(&self, name: &str) -> Option<u64> {
        self.entries.get(&norm(name)).map(|e| e.size)
    }

    /// Lowercased file names in archive order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Uncompressed length of an archive member, without opening it.
    pub fn entry_size(&self, name: &str) -> Option<u32> {
        self.entries.get(&norm(name)).and_then(|e| u32::try_from(e.size).ok())
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let e = *self.entries.get(&norm(name))?;
        let mut f = crate::vfs::open_read(&self.path).ok()?;
        let offset = self.locate(&mut *f, &e)?;
        if e.csize > f.seek(SeekFrom::End(0)).ok()? {
            return None;
        }
        let mut raw = vec![0u8; usize::try_from(e.csize).ok()?];
        f.seek(SeekFrom::Start(offset)).ok()?;
        f.read_exact(&mut raw).ok()?;
        match e.method & 0x7fff {
            0 => Some(raw),
            8 => {
                let size = usize::try_from(e.size).ok()?;
                let out = miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, size).ok()?;
                (out.len() == size).then_some(out)
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(super) enum Source {
    Dir(PathBuf),
    Pack(Pack),
}

#[cfg(test)]
mod tests {
    use super::Pack;

    /// One stored entry whose central record keeps its sizes in a Zip64
    /// extra field (0xFFFFFFFF in the 32-bit fields), as dtintin_fixed.zip does.
    fn zip64_entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        let crc = !crc;
        let (n, len) = (name.len() as u16, data.len() as u64);
        let mut v = Vec::new();
        let w16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let w32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        w32(&mut v, 0x0403_4b50);
        for x in [45u16, 0, 0, 0, 0] {
            w16(&mut v, x);
        }
        w32(&mut v, crc);
        w32(&mut v, len as u32);
        w32(&mut v, len as u32);
        w16(&mut v, n);
        w16(&mut v, 0);
        v.extend_from_slice(name.as_bytes());
        v.extend_from_slice(data);
        let cd = v.len() as u32;
        w32(&mut v, 0x0201_4b50);
        for x in [45u16, 45, 0, 0, 0, 0] {
            w16(&mut v, x);
        }
        w32(&mut v, crc);
        w32(&mut v, 0xFFFF_FFFF);
        w32(&mut v, 0xFFFF_FFFF);
        for x in [n, 20, 0, 0, 0] {
            w16(&mut v, x);
        }
        w32(&mut v, 0);
        w32(&mut v, 0);
        v.extend_from_slice(name.as_bytes());
        w16(&mut v, 1);
        w16(&mut v, 16);
        v.extend_from_slice(&len.to_le_bytes());
        v.extend_from_slice(&len.to_le_bytes());
        let cd_len = v.len() as u32 - cd;
        w32(&mut v, 0x0605_4b50);
        for x in [0u16, 0, 1, 1] {
            w16(&mut v, x);
        }
        w32(&mut v, cd_len);
        w32(&mut v, cd);
        w16(&mut v, 0);
        v
    }

    #[test]
    fn reads_zip64_sizes() {
        let p = std::env::temp_dir().join(format!("qcore-zip64-{}.zip", std::process::id()));
        std::fs::write(&p, zip64_entry("gfx/poster.png", b"hello zip64")).unwrap();
        let pack = Pack::load_pk3(&p).expect("zip64 central directory");
        assert_eq!(pack.read("gfx/poster.png").as_deref(), Some(&b"hello zip64"[..]));
        let _ = std::fs::remove_file(p);
    }

    /// Found by tools/fuzz: sizes past the end of the file were allocated
    /// before the read failed.
    #[test]
    fn rejects_directories_larger_than_the_file() {
        let p = std::env::temp_dir().join(format!("qcore-bigdir-{}.zip", std::process::id()));
        let mut zip = zip64_entry("a", b"x");
        let n = zip.len();
        zip[n - 10..n - 6].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&p, zip).unwrap();
        assert!(Pack::load_pk3(&p).is_none());
        let mut pak = b"PACK".to_vec();
        pak.extend(12i32.to_le_bytes());
        pak.extend((i32::MAX / 64 * 64).to_le_bytes());
        std::fs::write(&p, pak).unwrap();
        assert!(Pack::load_pak(&p).is_none());
        let _ = std::fs::remove_file(p);
    }
}

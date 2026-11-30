//! A mod's playable maps for Level Select.

use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

use qcore::fs::Fs;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapInfo {
    /// Name for the `map` command (no `maps/` or `.bsp`).
    pub name: String,
    /// worldspawn `message`, cleaned.
    pub title: String,
}

/// Playable maps the mod itself ships (not inherited from id1 or a base
/// pack): a map is playable when it has an `info_player_*` entity. `start`
/// comes first, then by name.
pub fn maps(basedir: &Path, dir: &str) -> Vec<MapInfo> {
    maps_roots(&[basedir], dir)
}

/// Playable maps shipped by `dir` across `roots` (e.g. `basedir` + user `mods/`).
/// Only each map's header and entity lump are read; for maps compressed in
/// a zip, the result is kept in a list per zip in the file cache.
pub fn maps_roots(roots: &[&Path], dir: &str) -> Vec<MapInfo> {
    maps_roots_with(roots, dir, &mut |_, _| {})
}

/// [`maps_roots`], calling `progress(done, total)` as maps are read.
pub fn maps_roots_with(roots: &[&Path], dir: &str, progress: &mut dyn FnMut(usize, usize)) -> Vec<MapInfo> {
    let Some((&first, rest)) = roots.split_first() else { return Vec::new() };
    let mut fs = Fs::new(first);
    for r in rest {
        fs.add_mod_root(r);
    }
    if !fs.add_game_dir(dir) {
        return Vec::new();
    }
    let mut lists: HashMap<PathBuf, ZipList> = HashMap::new();
    let mut out: Vec<MapInfo> = Vec::new();
    let all = fs.list("maps/", ".bsp");
    for (i, p) in all.iter().enumerate() {
        progress(i, all.len());
        let Some(name) = p.get(5..p.len() - 4).map(str::to_ascii_lowercase) else { continue };
        if name.contains('/') || name.starts_with("b_") {
            continue;
        }
        let zip = fs.origin(p).and_then(|o| o.pack).filter(|z| z.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")));
        let title = match zip {
            Some(z) => {
                let list = lists.entry(z.clone()).or_insert_with(|| ZipList::load(&z));
                match list.maps.get(&name) {
                    Some(t) => t.clone(),
                    None => {
                        let t = probe(&fs, p);
                        list.maps.insert(name.clone(), t.clone());
                        list.dirty = true;
                        t
                    }
                }
            }
            None => probe(&fs, p),
        };
        if let Some(title) = title {
            out.push(MapInfo { name, title });
        }
    }
    for l in lists.values() {
        l.save();
    }
    out.sort_by(|a, b| (a.name != "start", &a.name).cmp(&(b.name != "start", &b.name)));
    out
}

/// The map's title when it is playable (has an `info_player_*`).
fn probe(fs: &Fs, path: &str) -> Option<String> {
    let head = fs.read_at(path, 0, 12)?;
    let rd = |o: usize| head.get(o..o + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (ofs, len) = (u64::try_from(rd(4)?).ok()?, usize::try_from(rd(8)?).ok()?);
    let lump = fs.read_at(path, ofs, len)?;
    let end = lump.iter().position(|&b| b == 0).unwrap_or(lump.len());
    let ents = qformats::entities::parse_entities(&String::from_utf8_lossy(&lump[..end])).ok()?;
    if !ents.iter().any(|e| e.classname().is_some_and(|c| c.starts_with("info_player_"))) {
        return None;
    }
    Some(ents.first().and_then(|w| w.get("message")).map(clean_message).unwrap_or_default())
}

/// Level Select results for the maps in one zip, saved as
/// `<cache>/maplists/<zip name>-<size>-<time>.txt` (`name<TAB>1<TAB>title`
/// per map, 0 for maps that aren't playable).
struct ZipList {
    file: Option<PathBuf>,
    maps: HashMap<String, Option<String>>,
    dirty: bool,
}

const LIST_HEADER: &str = "qsp-maplist 1";

impl ZipList {
    fn load(zip: &Path) -> ZipList {
        let file = qcore::fs::cache_dir().and_then(|c| {
            let len = qcore::vfs::open_read(zip).ok()?.seek(SeekFrom::End(0)).ok()?;
            let time = qcore::vfs::modified(zip).ok()?.duration_since(qcore::time::UNIX_EPOCH).ok()?.as_secs();
            Some(c.join("maplists").join(format!("{}-{len}-{time}.txt", stem(zip))))
        });
        let mut maps = HashMap::new();
        let text = file.as_ref().and_then(|f| qcore::vfs::read(f).ok()).map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default();
        let mut lines = text.lines();
        if lines.next() == Some(LIST_HEADER) {
            for l in lines {
                let mut it = l.splitn(3, '\t');
                if let (Some(n), Some(ok), t) = (it.next(), it.next(), it.next()) {
                    maps.insert(n.to_string(), (ok == "1").then(|| t.unwrap_or("").to_string()));
                }
            }
        }
        ZipList { file, maps, dirty: false }
    }

    fn save(&self) {
        let Some(f) = self.file.as_ref().filter(|_| self.dirty) else { return };
        let Some(dir) = f.parent() else { return };
        let _ = qcore::vfs::create_dir_all(dir);
        // lists for older copies of the zip
        let own = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let prefix = own.rsplitn(3, '-').nth(2).map(|s| format!("{s}-")).unwrap_or_default();
        for e in qcore::vfs::read_dir(dir).into_iter().flatten() {
            let n = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let stamp = |r: &str| r.strip_suffix(".txt").is_some_and(|r| r.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) && r.matches('-').count() == 1);
            if n != own && n.strip_prefix(&prefix).is_some_and(stamp) {
                let _ = qcore::vfs::remove_file(&e.path);
            }
        }
        let mut names: Vec<&String> = self.maps.keys().collect();
        names.sort();
        let mut text = format!("{LIST_HEADER}\n");
        for n in names {
            match &self.maps[n] {
                Some(t) => text += &format!("{n}\t1\t{t}\n"),
                None => text += &format!("{n}\t0\n"),
            }
        }
        let _ = qcore::vfs::write_atomic(f, text.as_bytes());
    }
}

fn stem(p: &Path) -> String {
    let s = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "_.".contains(c) { c } else { '_' }).collect()
}

/// The entity lump text of a BSP29 / BSP2 / Quake64 file (lump 0 in all).
/// Not always UTF-8 (Quake charset bytes), so converted lossily.
pub fn entity_lump(data: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    let rd = |o: usize| data.get(o..o + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (ofs, len) = (usize::try_from(rd(4)?).ok()?, usize::try_from(rd(8)?).ok()?);
    let lump = data.get(ofs..ofs.checked_add(len)?)?;
    let end = lump.iter().position(|&b| b == 0).unwrap_or(lump.len());
    Some(String::from_utf8_lossy(&lump[..end]))
}

/// Worldspawn message as one line: `\n` escapes and newlines become spaces,
/// coloured (high-bit) characters become plain.
pub fn clean_message(m: &str) -> String {
    let m = m.replace("\\n", " ");
    let s: String = m.bytes().map(|b| (b & 0x7f) as char).map(|c| if c.is_ascii_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

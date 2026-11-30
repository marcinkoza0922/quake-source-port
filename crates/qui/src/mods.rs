//! Installed mods: game directories under the basedir, their metadata and
//! their playable maps.
//!
//! Metadata comes from an optional `modinfo.txt` in the mod dir (lines of
//! `key value`, value optionally quoted: `title`, `base` = hipnotic / rogue /
//! quoth or any other installed game dir, `description`), then a built-in
//! table for the official games, then the dir name. The first lines of the
//! mod's readme are shown as a blurb. A map pack without progs or modinfo
//! `base` whose readme names an installed mod ("Mod Needed : Arcane
//! Dimension 1.7") is mounted on that mod.
//!
//! A zip in a root is a game dir too (`qcore::fs::zip_games`): its readme
//! and modinfo are read from inside it, and a zip of maps in another mod's
//! folder (`ad/maps/`) runs on that mod when it is installed.

use std::path::{Path, PathBuf};

use qcore::fs::{Fs, Pack, ZipGame};

/// Game a mod builds on, mounted below it: a mission pack (`-hipnotic`) or
/// any other game dir (`-game ad -game mymap`, as ironwail and vkQuake stack
/// several `-game`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    Id,
    Hipnotic,
    Rogue,
    Quoth,
    Mod(String),
}

impl Base {
    pub fn dir(&self) -> Option<&str> {
        match self {
            Base::Id => None,
            Base::Hipnotic => Some("hipnotic"),
            Base::Rogue => Some("rogue"),
            Base::Quoth => Some("quoth"),
            Base::Mod(d) => Some(d),
        }
    }
    /// Engine arguments that mount the base itself.
    pub fn args(&self) -> Vec<String> {
        match self {
            Base::Id => Vec::new(),
            Base::Mod(d) => vec!["-game".into(), d.clone()],
            b => vec![format!("-{}", b.dir().unwrap_or_default())],
        }
    }
    fn from_name(s: &str) -> Option<Base> {
        [Base::Hipnotic, Base::Rogue, Base::Quoth].into_iter().find(|b| b.dir().is_some_and(|d| d.eq_ignore_ascii_case(s)))
    }
    /// A modinfo `base` value: a mission pack, else another game dir.
    fn parse(s: &str) -> Base {
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("id1") || s.contains(['/', '\\']) || s.contains("..") {
            return Base::Id;
        }
        Base::from_name(s).unwrap_or_else(|| Base::Mod(s.to_string()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModInfo {
    /// Directory name under the basedir.
    pub dir: String,
    pub title: String,
    pub base: Base,
    /// Short description: modinfo `description`, else the readme's first lines.
    pub blurb: Vec<String>,
}

impl ModInfo {
    /// Engine arguments that mount this mod (`-hipnotic -game foo`,
    /// `-game ad -game foo`).
    pub fn launch_args(&self) -> Vec<String> {
        let mut a = Vec::new();
        if self.base.dir().is_some_and(|b| !b.eq_ignore_ascii_case(&self.dir)) {
            a.extend(self.base.args());
        }
        if !self.dir.eq_ignore_ascii_case("id1") {
            a.push("-game".into());
            a.push(self.dir.clone());
        }
        a
    }
    /// Game dirs below id1 in mount order: the base (if any), then the mod.
    pub fn game_dirs(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(b) = self.base.dir().filter(|b| !b.eq_ignore_ascii_case(&self.dir)) {
            v.push(b.to_string());
        }
        if !self.dir.eq_ignore_ascii_case("id1") {
            v.push(self.dir.clone());
        }
        v
    }
}

/// Titles of the official releases.
const KNOWN: &[(&str, &str)] = &[
    ("id1", "Quake"),
    ("ad", "Arcane Dimensions"),
    ("hipnotic", "Scourge of Armagon"),
    ("rogue", "Dissolution of Eternity"),
    ("mg1", "Dimension of the Machine"),
    ("mg3", "Dawn of the Machine"),
    ("ctf", "Capture the Flag"),
    ("dopa", "Dimension of the Past"),
    ("q64", "Quake 64"),
];

fn known_blurb(dir: &str) -> Vec<String> {
    let lines: &[&str] = match dir.to_ascii_lowercase().as_str() {
        "id1" => &["id Software (1996)", "The original four-episode Quake campaign."],
        "hipnotic" => &["Ritual Entertainment (1997)", "Mission Pack 1: Scourge of Armagon."],
        "rogue" => &["Rogue Entertainment (1997)", "Mission Pack 2: Dissolution of Eternity."],
        "dopa" => &["MachineGames (2016)", "20th anniversary episode with classic Quake callbacks."],
        "mg1" => &["MachineGames (2021)", "Five-realm expansion culminating in a rematch with Chthon."],
        "mg3" => &["MachineGames & id Software (2026)", "30th anniversary expansion for Quake."],
        _ => &[],
    };
    lines.iter().map(|s| (*s).to_string()).collect()
}

/// True for a directory with game data (paks, pk3s, progs or maps).
pub fn is_game_dir(path: &Path) -> bool {
    let Ok(rd) = qcore::vfs::read_dir(path) else { return false };
    rd.into_iter().any(|e| {
        let n = e.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().to_ascii_lowercase());
        let dir = e.is_dir;
        (!dir && (n.ends_with(".pak") || n.ends_with(".pk3") || n == "progs.dat" || n == "csprogs.dat")) || (dir && n == "maps")
    })
}

/// One copy of a game dir: a folder, or a zip ([`qcore::fs::ZipGame`]).
enum Src {
    Dir(PathBuf),
    Zip(ZipGame, Box<Pack>),
}

impl Src {
    /// Top-level file names (lowercased for a zip).
    fn top_files(&self) -> Vec<String> {
        match self {
            Src::Dir(d) => qcore::vfs::read_dir(d)
                .into_iter()
                .flatten()
                .filter(|e| !e.is_dir)
                .filter_map(|e| Some(e.path.file_name()?.to_string_lossy().into_owned()))
                .collect(),
            Src::Zip(_, p) => p.names().iter().filter(|n| !n.contains('/')).cloned().collect(),
        }
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        match self {
            Src::Dir(d) => qcore::vfs::read(&d.join(name)).ok(),
            Src::Zip(_, p) => p.read(name),
        }
    }

    /// True when it has its own game code: a progs.dat, or a pak that holds
    /// one (a pak compressed inside a zip is taken to: unpacking it to look
    /// would stall the menu).
    fn has_progs(&self) -> bool {
        let (root, dir) = match self {
            Src::Dir(d) => (d.parent().unwrap_or(d), d.file_name().and_then(|d| d.to_str()).unwrap_or_default()),
            Src::Zip(z, p) => {
                if p.names().iter().any(|n| !n.contains('/') && n.ends_with(".pak") && p.stored_span(n).is_none()) {
                    return true;
                }
                (z.path.parent().unwrap_or(&z.path), z.dir.as_str())
            }
        };
        let mut fs = Fs::new(root);
        fs.set_extract_nested(false);
        fs.add_game_dir(dir) && ["progs.dat", "qwprogs.dat", "csprogs.dat"].iter().any(|f| fs.exists(f))
    }
}

/// All mods under `basedir`: id1 first, then by title.
pub fn scan(basedir: &Path) -> Vec<ModInfo> {
    scan_roots(&[basedir])
}

/// Game dirs in one root: folders with game data, then zips that are game
/// dirs (by file name).
fn sources(root: &Path) -> Vec<(String, Src)> {
    let mut v: Vec<(String, Src)> = qcore::vfs::read_dir(root)
        .into_iter()
        .flatten()
        .filter(|e| e.is_dir && is_game_dir(&e.path))
        .filter_map(|e| Some((e.path.file_name()?.to_str()?.to_string(), Src::Dir(e.path))))
        .collect();
    v.extend(qcore::fs::zip_games(root).into_iter().filter_map(|z| {
        let p = z.pack()?;
        Some((z.dir.clone(), Src::Zip(z, Box::new(p))))
    }));
    v
}

/// All mods across `roots` (e.g. `basedir` and `<user data>/mods`): id1 first,
/// then by title. A dir present in more than one root, or as both a folder
/// and a zip, is merged into one entry.
pub fn scan_roots(roots: &[&Path]) -> Vec<ModInfo> {
    let mut out: Vec<ModInfo> = Vec::new();
    let mut paths: Vec<Vec<Src>> = Vec::new();
    for root in roots {
        for (d, src) in sources(root) {
            if let Some(idx) = out.iter().position(|m| m.dir.eq_ignore_ascii_case(&d)) {
                paths[idx].push(src);
            } else {
                out.push(info(&src, &d));
                paths.push(vec![src]);
            }
        }
    }
    // a modinfo base that isn't installed would fail to mount: run on id1
    let dirs: Vec<String> = out.iter().map(|m| m.dir.to_ascii_lowercase()).collect();
    for m in &mut out {
        if let Base::Mod(d) = &m.base
            && !dirs.contains(&d.to_ascii_lowercase())
        {
            m.base = Base::Id;
        }
    }
    // map packs for another mod (no progs, no modinfo base): a zip whose
    // maps sit in that mod's folder, else the readme's "Mod Needed"
    let found: Vec<Option<Base>> = out
        .iter()
        .zip(&paths)
        .map(|(m, ps)| {
            if m.base != Base::Id || ps.iter().any(Src::has_progs) {
                return None;
            }
            let hint = ps.iter().find_map(|p| match p {
                Src::Zip(z, _) => z.base_hint.clone().filter(|h| !h.eq_ignore_ascii_case(&m.dir) && dirs.contains(&h.to_ascii_lowercase())),
                Src::Dir(_) => None,
            });
            let need = || ps.iter().flat_map(text_files).find_map(|t| needed_mod(&t)).and_then(|n| needed_dir(&n, &out, &m.dir));
            let d = hint.and_then(|h| out.iter().find(|o| o.dir.eq_ignore_ascii_case(&h)).map(|o| o.dir.clone())).or_else(need)?;
            Some(Base::from_name(&d).unwrap_or(Base::Mod(d)))
        })
        .collect();
    for (m, b) in out.iter_mut().zip(found) {
        if let Some(b) = b {
            m.base = b;
        }
    }
    out.sort_by_key(|m| (!m.dir.eq_ignore_ascii_case("id1"), m.title.to_ascii_lowercase()));
    out
}

/// Every top-level `.txt` in the dir (map packs name their readme after
/// the map: `ad_heresp1.txt`), readmes first.
fn text_files(src: &Src) -> Vec<String> {
    let mut files: Vec<(bool, String)> = src
        .top_files()
        .into_iter()
        .filter_map(|n| {
            let l = n.to_ascii_lowercase();
            l.ends_with(".txt").then(|| (!l.contains("readme"), n))
        })
        .collect();
    files.sort();
    files.iter().filter_map(|(_, n)| src.read(n)).map(|d| String::from_utf8_lossy(&d).into_owned()).collect()
}

/// The value of a readme's "Mod Needed :" / "Requires :" line, if any.
fn needed_mod(readme: &str) -> Option<String> {
    readme.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        let key = matches!(k.as_str(), "mod needed" | "mod required" | "requires" | "required mod" | "needs" | "base mod");
        (key && v.chars().any(|c| c.is_ascii_alphabetic()) && !v.eq_ignore_ascii_case("none")).then(|| v.to_string())
    })
}

/// The installed game dir a readme's needed mod names: by dir name or by
/// title, ignoring a version ("Arcane Dimension 1.7" -> `ad`, titled
/// "Arcane Dimensions").
fn needed_dir(need: &str, mods: &[ModInfo], own: &str) -> Option<String> {
    let norm = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    let first = need.split(|c: char| c.is_ascii_digit() || c == '(' || c == ',').next().unwrap_or("");
    let want = norm(first);
    let word = norm(need.split_whitespace().next().unwrap_or(""));
    if want.len() < 2 {
        return None;
    }
    mods.iter()
        .filter(|m| !m.dir.eq_ignore_ascii_case(own) && !m.dir.eq_ignore_ascii_case("id1"))
        .find(|m| {
            let t = norm(&m.title);
            let d = norm(&m.dir);
            d == word || d == want || (want.len() >= 6 && t.len() >= 6 && (t.starts_with(&want) || want.starts_with(&t)))
        })
        .map(|m| m.dir.clone())
}

fn info(src: &Src, dir: &str) -> ModInfo {
    let mut m = ModInfo {
        dir: dir.to_string(),
        title: KNOWN.iter().find(|k| k.0.eq_ignore_ascii_case(dir)).map_or_else(|| dir.to_string(), |k| k.1.to_string()),
        base: Base::from_name(dir).unwrap_or(Base::Id),
        blurb: Vec::new(),
    };
    let modinfo = src.top_files().into_iter().find(|n| n.eq_ignore_ascii_case("modinfo.txt"));
    if let Some(t) = modinfo.and_then(|n| src.read(&n)) {
        for line in String::from_utf8_lossy(&t).lines() {
            let line = line.trim();
            let (k, v) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let v = v.trim().trim_matches('"').trim();
            match k.to_ascii_lowercase().as_str() {
                "title" if !v.is_empty() => m.title = v.to_string(),
                "base" => m.base = Base::parse(v),
                "description" if !v.is_empty() => m.blurb.push(v.to_string()),
                _ => {}
            }
        }
    }
    if m.blurb.is_empty()
        && let Some(r) = readme(src, dir)
    {
        m.blurb = blurb(&r, 6);
    }
    if m.blurb.is_empty() {
        m.blurb = known_blurb(dir);
    }
    m
}

/// The mod's readme: a `.txt`/`.md` whose name says readme, else one named
/// after the mod, else none (changelogs and credits are no use as a blurb).
fn readme(src: &Src, dir: &str) -> Option<String> {
    let mut files: Vec<(u8, String)> = src
        .top_files()
        .into_iter()
        .filter_map(|n| {
            let l = n.to_ascii_lowercase();
            if !(l.ends_with(".txt") || l.ends_with(".md")) {
                return None;
            }
            let rank = if l.contains("readme") {
                0
            } else if l.starts_with(&dir.to_ascii_lowercase()) {
                1
            } else {
                return None;
            };
            Some((rank, n))
        })
        .collect();
    files.sort();
    let data = src.read(&files.first()?.1)?;
    Some(String::from_utf8_lossy(&data).into_owned())
}

/// First `n` lines with real text, cleaned to printable ASCII.
fn blurb(text: &str, n: usize) -> Vec<String> {
    text.lines()
        .map(|l| {
            let s: String = l.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| c.is_ascii() && !c.is_ascii_control()).collect();
            s.trim_matches(|c: char| c.is_whitespace() || "#*=-_~|".contains(c)).to_string()
        })
        .filter(|l| l.chars().filter(|c| c.is_ascii_alphanumeric()).count() >= 3)
        .take(n)
        .collect()
}

mod maps;
pub use maps::{MapInfo, clean_message, entity_lump, maps, maps_roots, maps_roots_with};

#[cfg(test)]
mod tests;

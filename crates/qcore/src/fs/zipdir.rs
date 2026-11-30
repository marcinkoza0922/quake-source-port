//! Zip files as game dirs: a `.zip` in the basedir or a mod root works as
//! if it were unpacked there, without unpacking it.
//!
//! The zip's game dir root is the shallowest folder holding `maps/*.bsp`, a
//! `pakN.pak`, a top-level `.pk3` or `progs.dat`; failing that, the folder
//! holding loose `.bsp` files, which move into `maps/` (Quaddicted zips made
//! for `id1/maps/`). The game dir's name follows the Quaddicted installer
//! (`src/quaddicted.rs`): the zip's own name, unless the root is a folder of
//! a mod with code of its own (`copper/progs.dat` in `copper_v1_30.zip` is
//! `copper`). A root folder without code (`ad/maps/` in `ad_heresp2.zip`)
//! names the mod the maps are for: [`ZipGame::base_hint`].
//!
//! Paks and pk3s inside the zip are mounted in place when stored; deflated
//! ones are unpacked once into [`cache_dir`] (`<cache>/nested/`).

use super::*;
use std::sync::{Mutex, RwLock};
use crate::time::{SystemTime, UNIX_EPOCH};

/// Map files that move into `maps/` when a zip has them loose.
const MAP_EXTS: &[&str] = &["bsp", "lit", "lit2", "dlit", "ent", "vis"];

/// How a zip's entries map onto a game dir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipLayout {
    /// Entries under this folder (`""` or ending in `/`) form the game dir.
    pub prefix: String,
    /// Loose maps in `prefix` move into `maps/`.
    pub flat: bool,
    /// Game dir name; None = the zip's own name.
    pub name: Option<String>,
    /// The mod the content is for, when the root was its folder.
    pub base_hint: Option<String>,
}

fn ext(n: &str) -> &str {
    n.rsplit_once('.').map_or("", |(_, e)| e)
}

/// True for a path (relative to a candidate root) that makes it a game dir.
fn root_marker(rest: &str) -> bool {
    (rest.starts_with("maps/") && rest.ends_with(".bsp"))
        || is_code(rest)
        || (!rest.contains('/') && rest.ends_with(".pk3"))
        || is_pak(rest)
}

fn is_pak(rest: &str) -> bool {
    rest.strip_prefix("pak").and_then(|r| r.strip_suffix(".pak")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_code(rest: &str) -> bool {
    matches!(rest, "progs.dat" | "csprogs.dat" | "qwprogs.dat" | "progs.lno")
}

/// The game dir inside a zip with these (lowercased) entry names.
pub fn layout(names: &[String]) -> Option<ZipLayout> {
    let names: Vec<&str> = names.iter().map(String::as_str).filter(|n| !n.starts_with("__macosx/")).collect();
    let prefixes = |n: &str, max: usize| -> Vec<(usize, String)> {
        let parts: Vec<&str> = n.split('/').collect();
        (0..parts.len().min(max + 1)).map(|k| (k, parts[..k].iter().map(|p| format!("{p}/")).collect())).collect()
    };
    let count = |p: &str| names.iter().filter(|n| n.starts_with(p)).count();
    let best = |cands: Vec<(usize, String)>| {
        cands.into_iter().min_by(|a, b| a.0.cmp(&b.0).then(count(&b.1).cmp(&count(&a.1))).then(a.1.cmp(&b.1)))
    };
    let roots: Vec<(usize, String)> = names
        .iter()
        .flat_map(|n| prefixes(n, 3).into_iter().filter(move |(_, p)| root_marker(&n[p.len()..])))
        .collect();
    if let Some((_, prefix)) = best(roots) {
        let rest: Vec<&str> = names.iter().filter_map(|n| n.strip_prefix(prefix.as_str())).collect();
        let folder = prefix.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
        let code = rest.iter().any(|r| is_code(r) || is_pak(r) || (!r.contains('/') && r.ends_with(".pk3")));
        let (name, base_hint) = match folder.as_str() {
            "" | "id1" => (None, None),
            f if code && !f.starts_with(['-', '+']) => (Some(folder.clone()), None),
            _ => (None, Some(folder.clone())),
        };
        return Some(ZipLayout { prefix, flat: false, name, base_hint });
    }
    let flat: Vec<(usize, String)> = names
        .iter()
        .filter(|n| n.ends_with(".bsp"))
        .filter_map(|n| n.rsplit_once('/').map_or(Some((0, String::new())), |(d, _)| Some((d.matches('/').count() + 1, format!("{d}/")))))
        .filter(|(depth, _)| *depth <= 2)
        .collect();
    let (_, prefix) = best(flat)?;
    Some(ZipLayout { prefix, flat: true, name: None, base_hint: None })
}

impl ZipLayout {
    /// Game dir path of a zip entry (None = not part of the game dir).
    pub fn map(&self, n: &str) -> Option<String> {
        if n.starts_with("__macosx/") {
            return None;
        }
        let Some(rest) = n.strip_prefix(self.prefix.as_str()) else {
            // a readme beside the mod's folder
            return (!n.contains('/') && matches!(ext(n), "txt" | "md")).then(|| n.to_string());
        };
        if self.flat && !rest.contains('/') && MAP_EXTS.contains(&ext(rest)) {
            return Some(format!("maps/{rest}"));
        }
        (!rest.is_empty()).then(|| rest.to_string())
    }
}

/// A zip that is a game dir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipGame {
    pub path: PathBuf,
    /// Game dir name.
    pub dir: String,
    pub layout: ZipLayout,
    pub base_hint: Option<String>,
}

impl ZipGame {
    /// The zip's index with entries at their game dir paths.
    pub fn pack(&self) -> Option<Pack> {
        let mut p = Pack::load_pk3(&self.path)?;
        p.remap(|n| self.layout.map(n));
        Some(p)
    }
}

type Stamp = (u64, Option<SystemTime>);
type Layouts = HashMap<PathBuf, (Stamp, Option<ZipGame>)>;
static LAYOUTS: Mutex<Option<Layouts>> = Mutex::new(None);
static CACHE_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Where unpacked nested archives and other per-zip caches go (set by the
/// engine to a folder in the user data dir; unset, deflated paks inside zips
/// are skipped).
pub fn set_cache_dir(dir: Option<PathBuf>) {
    if let Ok(mut g) = CACHE_DIR.write() {
        *g = dir;
    }
}

pub fn cache_dir() -> Option<PathBuf> {
    CACHE_DIR.read().ok().and_then(|g| g.clone())
}

/// `path` as a game dir, if it is a zip holding one (cached by size and time).
pub fn zip_game(path: &Path, len: u64) -> Option<ZipGame> {
    let stamp = (len, vfs::modified(path).ok());
    if let Ok(g) = LAYOUTS.lock()
        && let Some((s, z)) = g.as_ref().and_then(|m| m.get(path))
        && *s == stamp
    {
        return z.clone();
    }
    let found = (|| {
        let stem = path.file_stem()?.to_str()?;
        if stem.is_empty() || stem.starts_with(['-', '+', '.']) {
            return None;
        }
        let pack = Pack::load_pk3(path)?;
        let layout = layout(pack.names())?;
        let dir = layout.name.clone().unwrap_or_else(|| stem.to_string());
        Some(ZipGame { path: path.to_path_buf(), dir, base_hint: layout.base_hint.clone(), layout })
    })();
    if let Ok(mut g) = LAYOUTS.lock() {
        g.get_or_insert_with(HashMap::new).insert(path.to_path_buf(), (stamp, found.clone()));
    }
    found
}

/// Every zip directly in `root` that is a game dir, by file name.
pub fn zip_games(root: &Path) -> Vec<ZipGame> {
    let mut v: Vec<(PathBuf, u64)> = vfs::read_dir(root)
        .into_iter()
        .flatten()
        .filter(|e| !e.is_dir && e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip")))
        .map(|e| (e.path, e.len))
        .collect();
    v.sort();
    v.into_iter().filter_map(|(p, len)| zip_game(&p, len)).collect()
}

impl Fs {
    /// Mounts a zip game dir like [`Self::mount_dir`]: its files, then its
    /// paks in order, then its pk3s by name.
    pub(super) fn mount_zip(&mut self, game: usize, z: &ZipGame) {
        let Some(pack) = z.pack() else { return };
        let nested = nested_names(&pack);
        let opened: Vec<Pack> = nested.iter().filter_map(|(n, pak)| self.nested_pack(&pack, z, n, *pak)).collect();
        self.paths.push(SearchPath { game, is_user_dir: false, source: Source::Pack(pack) });
        for p in opened {
            self.paths.push(SearchPath { game, is_user_dir: false, source: Source::Pack(p) });
        }
    }

    fn nested_pack(&self, outer: &Pack, z: &ZipGame, name: &str, pak: bool) -> Option<Pack> {
        let load = |p: &Path, base: u64, len: u64| if pak { Pack::load_pak_at(p, base, len) } else { Pack::load_pk3_at(p, base, len) };
        if let Some((base, len)) = outer.stored_span(name) {
            return load(&outer.path, base, len);
        }
        if !self.extract_nested {
            return None;
        }
        let Some(cache) = cache_dir() else {
            crate::warnln!("{}: {name} is compressed inside the zip; skipped", z.path.display());
            return None;
        };
        let path = unpack_nested(outer, z, name, &cache, &mut |_| {})?;
        let len = vfs::open_read(&path).ok()?.seek(SeekFrom::End(0)).ok()?;
        load(&path, 0, len)
    }
}

/// The zip's paks in mount order, then its pk3s by name: (name, is a pak).
fn nested_names(pack: &Pack) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = (0..).map(|i| format!("pak{i}.pak")).take_while(|n| pack.contains(n)).map(|n| (n, true)).collect();
    let mut pk3s: Vec<String> = pack.names().iter().filter(|n| !n.contains('/') && n.ends_with(".pk3")).cloned().collect();
    pk3s.sort();
    v.extend(pk3s.into_iter().map(|n| (n, false)));
    v
}

/// Where a compressed pak of the zip is unpacked to.
fn nested_path(z: &ZipGame, name: &str, cache: &Path) -> Option<(PathBuf, String, PathBuf)> {
    let len = vfs::open_read(&z.path).ok()?.seek(SeekFrom::End(0)).ok()?;
    let time = vfs::modified(&z.path).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let stem: String = z.path.file_stem()?.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() || "_.".contains(c) { c } else { '_' }).collect();
    let dir = cache.join("nested").join(format!("{stem}-{len}-{time}"));
    Some((dir.join(name), stem, dir))
}

fn unpacked(outer: &Pack, name: &str, out: &Path) -> bool {
    outer.size(name).is_some_and(|s| vfs::open_read(out).ok().and_then(|mut f| f.seek(SeekFrom::End(0)).ok()) == Some(s))
}

/// A compressed pak inside a zip game dir that isn't unpacked yet.
#[derive(Clone, Debug)]
pub struct PendingPak {
    pub zip: ZipGame,
    pub name: String,
    /// Unpacked size in bytes.
    pub size: u64,
}

impl PendingPak {
    /// Unpacks it into the cache, calling `progress` with the bytes written
    /// so far. False when it couldn't be.
    pub fn unpack(&self, progress: &mut dyn FnMut(u64)) -> bool {
        let (Some(cache), Some(pack)) = (cache_dir(), self.zip.pack()) else { return false };
        unpack_nested(&pack, &self.zip, &self.name, &cache, progress).is_some()
    }
}

/// Compressed paks that mounting game dir `dir` from `roots` would have to
/// unpack first (none without a cache dir: they would be skipped).
pub fn pending_paks(roots: &[&Path], dir: &str) -> Vec<PendingPak> {
    let Some(cache) = cache_dir() else { return Vec::new() };
    let mut out = Vec::new();
    for z in roots.iter().flat_map(|r| zip_games(r)).filter(|z| z.dir.eq_ignore_ascii_case(dir)) {
        let Some(pack) = z.pack() else { continue };
        for (name, _) in nested_names(&pack) {
            if pack.stored_span(&name).is_some() {
                continue;
            }
            let Some((path, _, _)) = nested_path(&z, &name, &cache) else { continue };
            if !unpacked(&pack, &name, &path) {
                out.push(PendingPak { zip: z.clone(), size: pack.size(&name).unwrap_or(0), name });
            }
        }
    }
    out
}

/// `<cache>/nested/<dir>-<len>-<time>/<name>`, unpacked once; older copies
/// for the same zip are removed.
fn unpack_nested(outer: &Pack, z: &ZipGame, name: &str, cache: &Path, progress: &mut dyn FnMut(u64)) -> Option<PathBuf> {
    let (out, stem, dir) = nested_path(z, name, cache)?;
    let root = cache.join("nested");
    if unpacked(outer, name, &out) {
        return Some(out);
    }
    for e in vfs::read_dir(&root).into_iter().flatten() {
        let n = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stamp = |r: &str| r.split('-').skip(1).map(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).collect::<Vec<_>>() == [true, true];
        if e.is_dir && e.path != dir && n.strip_prefix(&stem).is_some_and(|r| r.starts_with('-') && stamp(r)) {
            let _ = std::fs::remove_dir_all(&e.path);
        }
    }
    std::fs::create_dir_all(&dir).ok()?;
    // temp files of an unpack cut short (the game quit) an hour ago or more
    for e in vfs::read_dir(&dir).into_iter().flatten() {
        let n = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let old = vfs::modified(&e.path).ok().and_then(|t| crate::time::SystemTime::now().duration_since(t).ok()).is_some_and(|d| d.as_secs() > 3600);
        if n.starts_with('.') && n.contains(".part-") && old {
            let _ = std::fs::remove_file(&e.path);
        }
    }
    crate::warnln!("unpacking {name} from {} (once)", z.path.display());
    // own temp file per process and thread: several engines (qsmoke -j) may
    // unpack the same pak at once, and the last rename wins
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.part-{}-{n}", std::process::id()));
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp).ok()?);
    let (mut ok, mut done) = (true, 0u64);
    outer.stream(name, &mut |chunk| {
        ok = std::io::Write::write_all(&mut f, chunk).is_ok();
        done += chunk.len() as u64;
        progress(done);
        ok
    })?;
    ok &= std::io::Write::flush(&mut f).is_ok();
    drop(f);
    if !ok || std::fs::rename(&tmp, &out).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(out)
}

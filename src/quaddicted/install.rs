//! Installing a downloaded release into the user `mods/` folder.
//!
//! The files stay zipped: each game dir the release fills becomes
//! `<dir>.zip`, laid out as the game dir itself (`maps/x.bsp` at the top), so
//! the engine mounts it without unpacking (`qcore::fs` zip game dirs).
//! Entries are copied as they are compressed in the download; paks and pk3s
//! are stored uncompressed so they mount in place. Content for somebody
//! else's game dir (`ad/maps/x.bsp`) goes into the release's own zip, which
//! runs on that dir (`base ad`), so the other dir is never changed. A game
//! dir that an older version unpacked as a folder is still updated as one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use qcore::fs::{Pack, ZipWriter};

use super::{BASES, Release, dep_base, game_exists, map_entry, missing_mods, plan};

/// The download is the file the index names: mirrors and plain `http://` urls
/// aren't trusted, its SHA-256 is.
fn verify(r: &Release, zip: &Path) -> Result<(), String> {
    let mut f = std::fs::File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let got = qcore::sha256::hex(&mut f).map_err(|e| format!("{}: {e}", zip.display()))?;
    if got != r.sha {
        return Err("the download does not match its checksum".into());
    }
    Ok(())
}

/// Most an archive may unpack to (the largest mods are a few GB).
const MAX_UNPACKED: u64 = 8 << 30;

/// Files a release may not bring into a game dir that isn't its own.
fn takes_over(rest: &str) -> bool {
    let file = rest.rsplit('/').next().unwrap_or(rest);
    let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(file, "progs.dat" | "csprogs.dat" | "modinfo.txt") || matches!(ext, "cfg" | "rc")
}

/// Why the plan can't be unpacked into folders, if it would change somebody
/// else's game dir: `ours` are the dirs installed this way before. Maps and
/// the like may be added to any mod, but never over a different file.
fn conflict(planned: &[(String, String)], pack: &Pack, install_root: &Path, basedir: &Path, ours: &[String]) -> Option<String> {
    planned.iter().find_map(|(dest, name)| {
        let (dir, rest) = dest.split_once('/')?;
        let mine = ours.iter().any(|o| o.eq_ignore_ascii_case(dir));
        let foreign = basedir.join(dir).is_dir() || (install_root.join(dir).is_dir() && !mine);
        if !foreign {
            return None;
        }
        let differs = [install_root, basedir].iter().any(|r| {
            let p = r.join(dest);
            p.is_file() && std::fs::read(p).ok() != pack.read(name)
        });
        (differs || takes_over(rest)).then(|| dest.clone())
    })
}

/// One zip to write: game dir paths -> download entries (the last entry
/// for a path wins, as when unpacking).
#[derive(Default)]
struct ZipPlan {
    files: Vec<(String, String)>,
    /// Keep the entries of the zip already there (an update of our own dir).
    merge: bool,
}

impl ZipPlan {
    fn put(&mut self, rest: String, entry: String) {
        self.files.retain(|(r, _)| *r != rest);
        self.files.push((rest, entry));
    }

    /// True when the files make a game dir (maps, paks, pk3s or progs at the top).
    fn is_game(&self) -> bool {
        let names: Vec<String> = self.files.iter().map(|(r, _)| r.clone()).collect();
        qcore::fs::zip_layout(&names).is_some_and(|l| l.prefix.is_empty() && !l.flat)
    }
}

/// Puts the release's files into zips in `install_root` (the user data
/// `mods/` folder), checking `basedir` and `install_root` for installed
/// dependencies; `ours` are the game dirs installed this way before. All or
/// nothing. Returns the game dir to show the release under; the release's
/// own zip carries a `modinfo.txt` with its title and base.
pub fn install(r: &Release, zip: &Path, install_root: &Path, basedir: &Path, ours: &[String]) -> Result<String, String> {
    verify(r, zip)?;
    let pack = Pack::load_pk3(zip).ok_or(qcore::t!("the download is not a valid zip"))?;
    if pack.unreadable().iter().any(|n| map_entry(&r.install, n).is_some()) {
        return Err("the download uses a kind of compression the game can't read".into());
    }
    let own = r.stem.clone();
    let (planned, base) = plan(&r.install, pack.names(), &own);
    if planned.is_empty() {
        return Err(qcore::t!("nothing to install for this engine").into());
    }
    if let Some((dest, _)) = planned.iter().find(|(d, _)| d.split('/').next().is_some_and(|x| x.eq_ignore_ascii_case("id1"))) {
        return Err(format!("it would replace {dest}, which is already installed"));
    }
    let roots = [basedir, install_root];
    let missing = missing_mods(&planned, &roots, &own);
    if !missing.is_empty() {
        return Err(qcore::tr!("needs {} installed first", missing.join(", ")));
    }
    // a mod built on a mission pack or another mod (deps like
    // quoth2pt2full_2, ad_v1_80p1final) needs it mounted
    let installed: Vec<String> = qui::mods::scan_roots(&roots).into_iter().map(|m| m.dir).collect();
    let dep_base = dep_base(&r.deps, &installed, &own);
    let mut base = base.map(str::to_string);
    if planned.iter().filter_map(|(_, n)| pack.size(n)).sum::<u64>() > MAX_UNPACKED {
        return Err("the archive unpacks to too much".into());
    }

    let mut zips: Vec<(String, ZipPlan)> = Vec::new();
    let mut loose: Vec<(String, String)> = Vec::new();
    let mods_zips = qcore::fs::zip_games(install_root);
    let mine = |d: &str| ours.iter().any(|o| o.eq_ignore_ascii_case(d));
    // `<d>.zip` in mods/ may be written: Some(merge with the one there)
    let writable = |d: &str| -> Option<bool> {
        let path = install_root.join(format!("{d}.zip"));
        let elsewhere = game_exists(basedir, d)
            || install_root.join(d).is_dir()
            || mods_zips.iter().any(|z| z.dir.eq_ignore_ascii_case(d) && z.path != path);
        let zipped = path.is_file();
        (!elsewhere && (!zipped || mine(d))).then_some(zipped)
    };
    let add = |zips: &mut Vec<(String, ZipPlan)>, d: &str, merge: bool, rest: &str, entry: &str| {
        let i = zips.iter().position(|(z, _)| z.eq_ignore_ascii_case(d)).unwrap_or_else(|| {
            zips.push((d.to_string(), ZipPlan { merge, ..ZipPlan::default() }));
            zips.len() - 1
        });
        zips[i].1.put(rest.to_string(), entry.to_string());
    };
    for (dest, entry) in &planned {
        let (d, rest) = dest.split_once('/').unwrap_or(("", dest.as_str()));
        if install_root.join(d).is_dir() && mine(d) && !game_exists(basedir, d) {
            // unpacked by an older version: keep updating the folder
            loose.push((dest.clone(), entry.clone()));
        } else if let Some(merge) = writable(d) {
            add(&mut zips, d, merge, rest, entry);
        } else if d.eq_ignore_ascii_case(&own) {
            return Err(format!("it would replace {d}, which is already installed"));
        } else if base.as_deref().is_none_or(|b| b.eq_ignore_ascii_case(d)) {
            // somebody else's game dir: the release runs on top of it
            let Some(merge) = writable(&own) else {
                return Err(format!("it would replace {own}, which is already installed"));
            };
            base = Some(d.to_string());
            add(&mut zips, &own, merge, rest, entry);
        } else {
            loose.push((dest.clone(), entry.clone()));
        }
    }
    if let Some(dest) = conflict(&loose, &pack, install_root, basedir, ours) {
        return Err(format!("it would replace {dest}, which is already installed"));
    }
    let base = base.or_else(|| dep_base.clone());
    // the own dir counts only when it is playable (not just a stray readme)
    zips.retain(|(d, z)| !d.eq_ignore_ascii_case(&own) || z.is_game());
    let own_game = zips.iter().any(|(d, _)| d.eq_ignore_ascii_case(&own));
    let q = |t: &str| t.replace('"', "'");
    let mut parts: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| -> Result<(), String> {
        std::fs::create_dir_all(install_root).map_err(|e| format!("{}: {e}", install_root.display()))?;
        for (d, z) in &zips {
            let mut info = None;
            if d.eq_ignore_ascii_case(&own) {
                let mut t = format!("title \"{}\"\n", q(&r.title));
                if let Some(b) = &base {
                    t += &format!("base {b}\n");
                }
                if !r.description.is_empty() {
                    t += &format!("description \"{}\"\n", q(&r.description));
                }
                info = Some(t);
            } else if let Some(b) = &dep_base
                // a game dir this release created itself (e.g. `bluemonday/`)
                && !z.merge
                && !BASES.contains(&d.as_str())
                && !d.eq_ignore_ascii_case(b)
                && z.is_game()
                && !z.files.iter().any(|(r, _)| r == "modinfo.txt")
            {
                info = Some(format!("title \"{}\"\nbase {b}\n", q(&r.title)));
            }
            let to = install_root.join(format!("{d}.zip"));
            let part = install_root.join(format!(".{d}.zip.part-{}", &r.sha[..12]));
            parts.push((part.clone(), to.clone()));
            write_zip(&part, &pack, z, z.merge.then_some(to.as_path()), info.as_deref())?;
        }
        if !loose.is_empty() {
            unpack(&loose, &pack, install_root, &r.sha)?;
        }
        for (part, to) in &parts {
            std::fs::rename(part, to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        Ok(())
    })();
    for (part, _) in &parts {
        let _ = std::fs::remove_file(part);
    }
    result?;
    if own_game {
        return Ok(own);
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (d, z) in &zips {
        *counts.entry(d.clone()).or_default() += z.files.len();
    }
    for (d, _) in &loose {
        *counts.entry(d.split('/').next().unwrap_or("").to_string()).or_default() += 1;
    }
    counts.remove(&own);
    Ok(counts.into_iter().max_by_key(|(_, n)| *n).map(|(d, _)| d).unwrap_or(own))
}

/// Writes one game dir zip: the old zip's other entries when merging, the
/// download's entries as compressed there (paks and pk3s stored), and the
/// modinfo.
fn write_zip(part: &Path, pack: &Pack, z: &ZipPlan, old: Option<&Path>, info: Option<&str>) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", part.display());
    let file = std::fs::File::create(part).map_err(err)?;
    let mut w = ZipWriter::new(std::io::BufWriter::new(file));
    let skip = |n: &str| z.files.iter().any(|(r, _)| r == n) || (info.is_some() && n == "modinfo.txt");
    if let Some(old) = old.and_then(Pack::load_pk3) {
        for n in old.names().iter().filter(|n| !skip(n)) {
            let e = old.raw(n).ok_or_else(|| qcore::tr!("couldn't unpack {}", n))?;
            w.add_raw(n, &e).map_err(err)?;
        }
    }
    for (rest, entry) in &z.files {
        if info.is_some() && rest == "modinfo.txt" {
            continue;
        }
        let nested = !rest.contains('/') && (rest.ends_with(".pak") || rest.ends_with(".pk3"));
        match pack.meta(entry) {
            Some((8, crc, size)) if nested => {
                w.add_stored_stream(rest, size, crc, &mut |sink| pack.stream(entry, sink).is_some()).map_err(err)?;
            }
            _ => {
                let e = pack.raw(entry).ok_or_else(|| qcore::tr!("couldn't unpack {}", entry))?;
                w.add_raw(rest, &e).map_err(err)?;
            }
        }
    }
    if let Some(t) = info {
        w.add_bytes("modinfo.txt", t.as_bytes(), false).map_err(err)?;
    }
    w.finish().map_err(err)?;
    Ok(())
}

/// Everything is unpacked beside its place first, so an archive that fails
/// halfway (or a full disk) leaves nothing behind.
pub(super) fn unpack(planned: &[(String, String)], pack: &Pack, install_root: &Path, sha: &str) -> Result<(), String> {
    let staging = install_root.join(format!(".unpacking-{}", &sha[..12]));
    let _ = std::fs::remove_dir_all(&staging);
    let put = || {
        let mkdir = |p: &Path| p.parent().map_or(Ok(()), |d| std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display())));
        for (dest, name) in planned {
            let data = pack.read(name).ok_or_else(|| qcore::tr!("couldn't unpack {}", name))?;
            let path = staging.join(dest);
            mkdir(&path)?;
            std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        for (dest, _) in planned {
            let (from, to) = (staging.join(dest), install_root.join(dest));
            mkdir(&to)?;
            // (two entries may map to one file)
            if from.is_file() {
                std::fs::rename(&from, &to).map_err(|e| format!("{}: {e}", to.display()))?;
            }
        }
        Ok(())
    };
    let r = put();
    let _ = std::fs::remove_dir_all(&staging);
    r
}

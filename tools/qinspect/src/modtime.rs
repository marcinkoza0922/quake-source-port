//! `qinspect modtime BASEDIR GAME [MAP] [--root DIR].. [--cache DIR]`: how long the Map
//! Packs scan, the Level Select list and reading a map's files take for one
//! game dir (loose or a zip), with the file system the engine uses. `--cache`
//! is the engine's zip cache (`<user data>/zipcache`): paks compressed in a
//! zip are unpacked there, and zipped maps' Level Select entries kept.

use std::path::{Path, PathBuf};
use std::time::Instant;

use qcore::fs::Fs;

pub fn run(args: &[String]) -> Result<(), String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut pos: Vec<&str> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--root" {
            roots.push(it.next().ok_or("--root needs a dir")?.into());
        } else if a == "--cache" {
            qcore::fs::set_cache_dir(Some(it.next().ok_or("--cache needs a dir")?.into()));
        } else {
            pos.push(a);
        }
    }
    let [basedir, game, rest @ ..] = pos.as_slice() else {
        return Err("usage: qinspect modtime BASEDIR GAME [MAP] [--root DIR].. [--cache DIR]".into());
    };
    let basedir = Path::new(basedir);
    let mut all: Vec<&Path> = vec![basedir];
    all.extend(roots.iter().map(PathBuf::as_path));

    let t = Instant::now();
    let mods = qui::mods::scan_roots(&all);
    println!("scan_roots    {:>8.1} ms  ({} game dirs)", ms(t), mods.len());
    let info = mods.iter().find(|m| m.dir.eq_ignore_ascii_case(game)).ok_or_else(|| format!("no game dir {game}"))?;

    let t = Instant::now();
    let maps = qui::mods::maps_roots(&all, game);
    println!("maps_roots    {:>8.1} ms  ({} playable maps)", ms(t), maps.len());

    let t = Instant::now();
    let mut fs = Fs::new(basedir);
    for r in &roots {
        fs.add_mod_root(r);
    }
    fs.add_game_dir("id1");
    for d in info.game_dirs() {
        fs.add_game_dir(&d);
    }
    println!("mount         {:>8.1} ms  ({} search paths)", ms(t), fs.search_paths().count());

    let Some(map) = rest.first().map(|m| m.to_string()).or_else(|| maps.first().map(|m| m.name.clone())) else {
        return Ok(());
    };
    let t = Instant::now();
    let mut bytes = 0usize;
    for f in [format!("maps/{map}.bsp"), format!("maps/{map}.lit")] {
        bytes += fs.open(&f).map_or(0, |d| d.len());
    }
    println!("read {map:<8} {:>8.1} ms  ({:.1} MB bsp+lit)", ms(t), bytes as f64 / 1e6);
    Ok(())
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

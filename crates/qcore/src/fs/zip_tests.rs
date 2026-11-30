use super::*;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("qcore-zip-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `(name, data, deflate)` entries.
fn write_zip(path: &Path, files: &[(&str, &[u8], bool)]) {
    let mut w = ZipWriter::new(std::fs::File::create(path).unwrap());
    for (n, d, c) in files {
        w.add_bytes(n, d, *c).unwrap();
    }
    w.finish().unwrap();
}

fn pak_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut data, mut dir, mut ofs) = (Vec::new(), Vec::new(), 12);
    for (n, b) in files {
        data.extend_from_slice(b);
        let mut name = [0u8; 56];
        name[..n.len()].copy_from_slice(n.as_bytes());
        dir.extend_from_slice(&name);
        dir.extend((ofs as i32).to_le_bytes());
        dir.extend((b.len() as i32).to_le_bytes());
        ofs += b.len();
    }
    let mut out = b"PACK".to_vec();
    out.extend((ofs as i32).to_le_bytes());
    out.extend((dir.len() as i32).to_le_bytes());
    out.extend(data);
    out.extend(dir);
    out
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn writer_round_trips_and_copies_raw() {
    let d = tmpdir("rt");
    let big = b"quake ".repeat(5000);
    write_zip(&d.join("a.zip"), &[("maps/a.bsp", &big, true), ("readme.txt", b"hi", false)]);
    let p = Pack::load_pk3(&d.join("a.zip")).unwrap();
    assert_eq!(p.read("maps/a.bsp").as_deref(), Some(&big[..]));
    let raw = p.raw("maps/a.bsp").unwrap();
    assert_eq!((raw.method, raw.crc, raw.size), (8, crc32(0, &big), big.len() as u64));
    assert!(raw.data.len() < big.len() / 10);
    let mut w = ZipWriter::new(std::fs::File::create(d.join("b.zip")).unwrap());
    w.add_raw("x/a.bsp", &raw).unwrap();
    w.finish().unwrap();
    let q = Pack::load_pk3(&d.join("b.zip")).unwrap();
    assert_eq!(q.read("x/a.bsp").as_deref(), Some(&big[..]));
    assert_eq!(q.read_at("x/a.bsp", 6 * 4000 + 1, 5).as_deref(), Some(&b"uake "[..]));
    assert_eq!(p.read_at("readme.txt", 1, 10).as_deref(), Some(&b"i"[..]));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn zip64_end_record_for_many_entries() {
    let d = tmpdir("z64");
    let mut w = ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(d.join("many.zip")).unwrap()));
    for i in 0..70_000 {
        w.add_bytes(&format!("f/{i}"), b"x", false).unwrap();
    }
    w.finish().unwrap();
    let p = Pack::load_pk3(&d.join("many.zip")).expect("zip64 eocd");
    assert_eq!(p.names().len(), 70_000);
    assert_eq!(p.read("f/69999").as_deref(), Some(&b"x"[..]));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn layouts() {
    let l = |v: &[&str]| zip_layout(&names(v));
    let root = l(&["maps/a.bsp", "readme.txt"]).unwrap();
    assert_eq!((root.prefix.as_str(), root.flat, root.name.as_deref()), ("", false, None));
    // a jam folder with its own code is named after the folder
    let copper = l(&["copper/progs.dat", "copper/maps/start.bsp", "copper.txt"]).unwrap();
    assert_eq!((copper.prefix.as_str(), copper.name.as_deref()), ("copper/", Some("copper")));
    assert_eq!(copper.map("copper.txt").as_deref(), Some("copper.txt"));
    assert_eq!(copper.map("copper/maps/start.bsp").as_deref(), Some("maps/start.bsp"));
    // maps for another mod: the zip's own name, the mod as the base
    let ad = l(&["ad/maps/ad_x.bsp", "ad/maps/ad_x.lit"]).unwrap();
    assert_eq!((ad.name, ad.base_hint.as_deref()), (None, Some("ad")));
    let id1 = l(&["id1/maps/x.bsp", "__macosx/id1/maps/._x.bsp"]).unwrap();
    assert_eq!((id1.prefix.as_str(), &id1.name, &id1.base_hint), ("id1/", &None, &None));
    assert_eq!(id1.map("__macosx/id1/maps/._x.bsp"), None);
    // Quaddicted-style loose maps
    let flat = l(&["x.bsp", "x.lit", "x.txt", "src/x.map"]).unwrap();
    assert!(flat.flat);
    assert_eq!(flat.map("x.lit").as_deref(), Some("maps/x.lit"));
    assert_eq!(flat.map("x.txt").as_deref(), Some("x.txt"));
    assert_eq!(flat.map("src/x.map").as_deref(), Some("src/x.map"));
    let nested = l(&["Pack v2/mypack/maps/a.bsp".to_ascii_lowercase().as_str(), "pack v2/readme.txt"]).unwrap();
    assert_eq!(nested.prefix, "pack v2/mypack/");
    // sources only, or a mapping kit
    assert!(l(&["src/a.map", "readme.txt"]).is_none());
    assert!(l(&["a/b/c/d/maps/x.bsp"]).is_none());
}

#[test]
fn zip_is_a_game_dir_under_its_folder() {
    let base = tmpdir("mount");
    let cache = tmpdir("mount-cache");
    std::fs::create_dir_all(base.join("id1")).unwrap();
    std::fs::write(base.join("id1/base.txt"), b"id1").unwrap();
    let pak0 = pak_bytes(&[("progs.dat", b"code")]);
    let pak1 = pak_bytes(&[("gfx/x.lmp", &[7u8; 4000])]);
    write_zip(
        &base.join("MyPack_v2.zip"),
        &[
            ("mypack/pak0.pak", &pak0, false),
            ("mypack/pak1.pak", &pak1, true),
            ("mypack/maps/a.bsp", &[1u8; 3000], true),
            ("mypack/maps/b.bsp", b"zip", false),
            ("mypack.txt", b"readme", true),
        ],
    );
    write_zip(&base.join("notes.zip"), &[("todo.txt", b"x", false)]);
    std::fs::create_dir_all(base.join("mypack/maps")).unwrap();
    std::fs::write(base.join("mypack/maps/b.bsp"), b"loose").unwrap();
    let games = zip_games(&base);
    assert_eq!(games.iter().map(|z| z.dir.as_str()).collect::<Vec<_>>(), ["mypack"]);

    set_cache_dir(None);
    let mut fs = Fs::new(&base);
    fs.add_game_dir("id1");
    assert!(fs.add_game_dir("mypack"));
    assert_eq!(fs.open("progs.dat").as_deref(), Some(&b"code"[..]), "stored pak mounts in place");
    assert!(!fs.exists("gfx/x.lmp"), "a deflated pak needs the cache");
    assert_eq!(fs.open("maps/a.bsp").map(|d| d.len()), Some(3000));
    assert_eq!(fs.open("maps/b.bsp").as_deref(), Some(&b"loose"[..]), "the folder beats the zip");
    assert_eq!(fs.open("mypack.txt").as_deref(), Some(&b"readme"[..]));
    assert_eq!(fs.read_at("maps/a.bsp", 2990, 100).map(|d| d.len()), Some(10));
    assert_eq!(fs.list("maps/", ".bsp"), ["maps/a.bsp", "maps/b.bsp"]);
    assert!(fs.origin("maps/a.bsp").unwrap().pack.unwrap().ends_with("MyPack_v2.zip"));

    set_cache_dir(Some(cache.clone()));
    let pending = pending_paks(&[&base], "mypack");
    assert_eq!(pending.iter().map(|p| (p.name.as_str(), p.size)).collect::<Vec<_>>(), [("pak1.pak", pak1.len() as u64)]);
    let mut seen = 0;
    assert!(pending[0].unpack(&mut |n| seen = n));
    assert_eq!(seen, pak1.len() as u64);
    assert!(pending_paks(&[&base], "mypack").is_empty(), "unpacked once");
    for _ in 0..2 {
        let mut fs = Fs::new(&base);
        fs.add_game_dir("id1");
        fs.add_game_dir("mypack");
        assert_eq!(fs.open("gfx/x.lmp").as_deref(), Some(&[7u8; 4000][..]));
    }
    let unpacked: Vec<_> = std::fs::read_dir(cache.join("nested")).unwrap().flatten().collect();
    assert_eq!(unpacked.len(), 1);
    set_cache_dir(None);
    let _ = std::fs::remove_dir_all(base);
    let _ = std::fs::remove_dir_all(cache);
}

use super::*;

fn basedir() -> Option<std::path::PathBuf> {
    let d = std::env::var_os("QUAKE_BASEDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vkQuake directory with maps"));
    d.join("id1").is_dir().then_some(d)
}

#[test]
fn launch_args_and_cleaning() {
    let m = |dir: &str, base| ModInfo { dir: dir.into(), title: String::new(), base, blurb: vec![] };
    assert!(m("id1", Base::Id).launch_args().is_empty());
    assert_eq!(m("hipnotic", Base::Hipnotic).launch_args(), ["-game", "hipnotic"]);
    assert_eq!(m("foo", Base::Rogue).launch_args(), ["-rogue", "-game", "foo"]);
    assert_eq!(m("oxy", Base::Mod("ad".into())).launch_args(), ["-game", "ad", "-game", "oxy"]);
    assert_eq!(m("oxy", Base::Mod("ad".into())).game_dirs(), ["ad", "oxy"]);
    assert_eq!(Base::parse("AD"), Base::Mod("AD".into()));
    assert_eq!(Base::parse("quoth"), Base::Quoth);
    assert_eq!(Base::parse("../x"), Base::Id);
    assert_eq!(clean_message("The\\nSlipgate  Complex\n"), "The Slipgate Complex");
    assert_eq!(blurb("=====\n\n  Title: Foo  \n--\nby someone\n", 1), ["Title: Foo"]);
    assert!(entity_lump(&[0; 6]).is_none());
}

#[test]
fn needed_mod_from_readme() {
    let r = "Title : X\nMod Needed\t\t: Arcane Dimension 1.7\nBase : -\n";
    assert_eq!(needed_mod(r).as_deref(), Some("Arcane Dimension 1.7"));
    assert_eq!(needed_mod("Base : -\nRequires : none\n"), None);
    let m = |d: &str, t: &str| ModInfo { dir: d.into(), title: t.into(), base: Base::Id, blurb: vec![] };
    let mods = [m("id1", "Quake"), m("ad", "Arcane Dimensions"), m("quoth", "quoth"), m("oxy", "oxy")];
    assert_eq!(needed_dir("Arcane Dimension 1.7", &mods, "oxy").as_deref(), Some("ad"));
    assert_eq!(needed_dir("Quoth 2.2", &mods, "oxy").as_deref(), Some("quoth"));
    assert_eq!(needed_dir("AD 1.80", &mods, "oxy").as_deref(), Some("ad"));
    assert_eq!(needed_dir("Quake", &mods, "oxy"), None);
    assert_eq!(needed_dir("Something else", &mods, "oxy"), None);
}

#[test]
fn scan_roots_merges_and_resolves_cross_root_base() {
    let base = std::env::temp_dir().join(format!("qui-mods-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (b, u) = (base.join("base"), base.join("mods"));
    for d in [b.join("id1/maps"), b.join("ad/maps"), u.join("ad/maps"), u.join("pack/maps")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(b.join("ad/progs.dat"), "p").unwrap();
    std::fs::write(u.join("pack/modinfo.txt"), "title \"User Pack\"\nbase ad\n").unwrap();
    let mods = scan_roots(&[&b, &u]);
    assert_eq!(mods.iter().filter(|m| m.dir == "ad").count(), 1, "merged into one entry");
    let pack = mods.iter().find(|m| m.dir == "pack").unwrap();
    assert_eq!(pack.title, "User Pack");
    assert_eq!(pack.base, Base::Mod("ad".into()));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn scan_real_basedir() {
    let Some(b) = basedir() else { return };
    let mods = scan(&b);
    assert_eq!(mods[0].dir, "id1");
    assert_eq!(mods[0].title, "Quake");
    let hip = mods.iter().find(|m| m.dir == "hipnotic").unwrap();
    assert_eq!(hip.base, Base::Hipnotic);
    // an AD map pack without progs, found by its readme's "Mod Needed"
    if let Some(oxy) = mods.iter().find(|m| m.dir == "Oxyblack_Fortress_by_Heresy")
        && b.join("ad").is_dir()
    {
        assert_eq!(oxy.base, Base::Mod("ad".into()));
    }
    // mods with their own progs keep running on id1
    if let Some(ad) = mods.iter().find(|m| m.dir == "ad") {
        assert_eq!(ad.base, Base::Id);
    }
    let maps = maps(&b, "id1");
    assert_eq!(maps[0].name, "start");
    let e1m1 = maps.iter().find(|m| m.name == "e1m1").unwrap();
    assert_eq!(e1m1.title, "The Slipgate Complex");
    assert!(!maps.iter().any(|m| m.name.starts_with("b_")));
    if b.join("ad").is_dir() {
        assert!(super::maps(&b, "ad").iter().any(|m| m.name == "ad_sepulcher"));
    }
}

/// A BSP29 header plus entity lump.
fn bsp(ents: &str) -> Vec<u8> {
    let mut v = 29i32.to_le_bytes().to_vec();
    v.extend(124i32.to_le_bytes());
    v.extend((ents.len() as i32 + 1).to_le_bytes());
    v.resize(124, 0);
    v.extend(ents.as_bytes());
    v.push(0);
    v
}

#[test]
fn zips_are_mods_with_their_maps() {
    let base = std::env::temp_dir().join(format!("qui-mods-zip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let cache = base.join("cache");
    for d in [base.join("id1/maps"), base.join("ad/maps")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(base.join("ad/progs.dat"), "p").unwrap();
    let play = bsp("{\n\"classname\" \"worldspawn\"\n\"message\" \"Big\\nHall\"\n}\n{\n\"classname\" \"info_player_start\"\n}\n");
    let box_ = bsp("{\n\"classname\" \"worldspawn\"\n}\n");
    let mut w = qcore::fs::ZipWriter::new(std::fs::File::create(base.join("ad_hall_v2.zip")).unwrap());
    w.add_bytes("ad/maps/hall.bsp", &play, true).unwrap();
    w.add_bytes("ad/maps/b_box.bsp", &box_, true).unwrap();
    w.add_bytes("ad/maps/test.bsp", &box_, true).unwrap();
    w.add_bytes("readme.txt", b"Hall\nby someone\n", true).unwrap();
    w.finish().unwrap();
    qcore::fs::set_cache_dir(Some(cache.clone()));
    let mods = scan(&base);
    let hall = mods.iter().find(|m| m.dir == "ad_hall_v2").expect("the zip is a mod");
    assert_eq!(hall.base, Base::Mod("ad".into()), "its maps sit in ad/");
    assert_eq!(hall.blurb, ["Hall", "by someone"]);
    for _ in 0..2 {
        let m = maps(&base, "ad_hall_v2");
        assert_eq!(m, [MapInfo { name: "hall".into(), title: "Big Hall".into() }]);
    }
    let lists: Vec<_> = std::fs::read_dir(cache.join("maplists")).unwrap().flatten().collect();
    assert_eq!(lists.len(), 1);
    qcore::fs::set_cache_dir(None);
    let _ = std::fs::remove_dir_all(&base);
}

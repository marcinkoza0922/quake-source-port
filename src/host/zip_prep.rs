//! The slow first look at a zipped map pack, off the main thread with a
//! progress bar: unpacking paks compressed inside the zip (once, into the
//! zip cache) and reading its maps for Level Select. Opening the pack's
//! level list or launching it waits for this, then carries on.

use std::sync::{Arc, Mutex};

use qcore::time::Instant;
use qui::mods::MapInfo;

use super::Host;
use crate::draw::Canvas;

/// What to do once the work is done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Then {
    /// Fill the mod menu's level list for this dir.
    Maps(String),
    /// `game <dir> [map]` again (nothing is left to unpack).
    Game(String, Option<String>),
}

#[derive(Default)]
struct Progress {
    /// 0..1 over all the work.
    frac: f32,
    /// What is being done: a pak's name and size, or maps read.
    detail: String,
    /// Set by the worker when it is done (with the maps for `Then::Maps`).
    done: Option<Vec<MapInfo>>,
}

pub(super) struct ZipPrep {
    title: String,
    then: Then,
    started: Instant,
    shared: Arc<Mutex<Progress>>,
}

/// Seconds before the bar shows (quick jobs don't flash it).
const SHOW_AFTER: f32 = 0.15;

impl Host {
    fn roots(&self) -> (std::path::PathBuf, std::path::PathBuf) {
        (self.fs_snapshot.0.clone(), crate::user_mods_dir())
    }

    /// Starts the work for `then` on a thread when it has any to do (the
    /// dirs are zipped); false to carry on right away.
    pub(super) fn start_zip_prep(&mut self, title: &str, dirs: &[String], then: Then) -> bool {
        let (base, mods) = self.roots();
        let zipped = |d: &String| [&base, &mods].iter().any(|r| qcore::fs::zip_games(r).iter().any(|z| z.dir.eq_ignore_ascii_case(d)));
        let paks: Vec<qcore::fs::PendingPak> = dirs.iter().flat_map(|d| qcore::fs::pending_paks(&[&base, &mods], d)).collect();
        let maps = match &then {
            Then::Maps(d) => zipped(d).then(|| d.clone()),
            Then::Game(..) => None,
        };
        if paks.is_empty() && maps.is_none() {
            return false;
        }
        let shared = Arc::new(Mutex::new(Progress::default()));
        let out = shared.clone();
        std::thread::spawn(move || {
            let set = |f: f32, detail: String| {
                let mut p = out.lock().unwrap_or_else(|e| e.into_inner());
                p.frac = f.clamp(0.0, 1.0);
                p.detail = detail;
            };
            // unpacking is most of the time when there is any
            let share = if paks.is_empty() { 0.0 } else if maps.is_some() { 0.8 } else { 1.0 };
            let total: u64 = paks.iter().map(|p| p.size).sum::<u64>().max(1);
            let mut before = 0u64;
            for p in &paks {
                let mb = |b: u64| b as f64 / 1e6;
                p.unpack(&mut |n| set(share * (before + n) as f32 / total as f32, format!("{}  {:.0} / {:.0} MB", p.name, mb(n), mb(p.size))));
                before += p.size;
            }
            let found = maps.map(|d| {
                qui::mods::maps_roots_with(&[&base, &mods], &d, &mut |i, n| {
                    set(share + (1.0 - share) * i as f32 / n.max(1) as f32, format!("{i} / {n}"));
                })
            });
            out.lock().unwrap_or_else(|e| e.into_inner()).done = Some(found.unwrap_or_default());
        });
        self.zip_prep = Some(ZipPrep { title: title.to_string(), then, started: Instant::now(), shared });
        true
    }

    /// Per frame: hands the finished work on.
    pub(super) fn zip_prep_frame(&mut self) {
        let Some(job) = &self.zip_prep else { return };
        let Some(maps) = job.shared.lock().unwrap_or_else(|e| e.into_inner()).done.take() else { return };
        let Some(job) = self.zip_prep.take() else { return };
        match job.then {
            Then::Maps(dir) => {
                let stats = qui::stats::Stats::load(&crate::user_dir(&dir));
                self.menu.set_mod_maps(maps, stats);
            }
            Then::Game(dir, map) => self.switch_game(&dir, map.as_deref()),
        }
    }

    /// True while the level list for `dir` is still being read.
    pub(super) fn zip_prep_pending(&self, then: &Then) -> bool {
        self.zip_prep.as_ref().is_some_and(|j| j.then == *then)
    }

    /// The progress panel, over everything else.
    pub(super) fn draw_zip_prep(&self, c: &mut Canvas) {
        let Some(job) = &self.zip_prep else { return };
        let t = job.started.elapsed().as_secs_f32();
        if t < SHOW_AFTER {
            return;
        }
        let (frac, detail) = {
            let p = job.shared.lock().unwrap_or_else(|e| e.into_inner());
            (p.frac, p.detail.clone())
        };
        draw_panel(c, &qcore::tr!("Preparing {}...", job.title), &detail, frac, t, ((t - SHOW_AFTER) * 5.0).min(1.0));
    }
}

const FG: [f32; 4] = [0.88, 0.86, 0.82, 1.0];
const GOLD: [f32; 4] = [0.95, 0.70, 0.34, 1.0];
const MUTED: [f32; 4] = [0.62, 0.59, 0.54, 1.0];
const EDGE: [f32; 4] = [0.55, 0.42, 0.25, 1.0];

fn alpha(mut c: [f32; 4], a: f32) -> [f32; 4] {
    c[3] *= a;
    c
}

/// A centred box with the title, a bar filled to `frac` with a highlight
/// sweeping along it, the percentage and `detail`; `fade` 0..1 fades it in.
fn draw_panel(c: &mut Canvas, title: &str, detail: &str, frac: f32, t: f32, fade: f32) {
    c.reset_origin();
    let (vw, vh) = (c.vw(), c.vh());
    c.fill(0.0, 0.0, vw, vh, [0.0, 0.0, 0.0, 0.45 * fade]);
    let w = (vw * 0.6).clamp(200.0, 300.0);
    let h = 52.0;
    let (x, y) = (((vw - w) / 2.0).floor(), ((vh - h) / 2.0).floor());
    c.round_box(x, y, w, h, 4.0, [0.045, 0.037, 0.031, 0.94 * fade], Some(alpha(EDGE, fade)));
    c.text_center(x + w / 2.0, y + 8.0, title, 8.0, alpha(GOLD, fade));
    let (bx, by, bw, bh) = (x + 12.0, y + 22.0, w - 24.0, 8.0);
    c.round_box(bx, by, bw, bh, 3.0, [0.0, 0.0, 0.0, 0.6 * fade], Some(alpha(EDGE, 0.7 * fade)));
    let fw = (bw * frac).max(bh);
    c.round_box(bx, by, fw, bh, 3.0, alpha([0.80, 0.52, 0.20, 1.0], fade), None);
    // a soft highlight sweeping along the filled part, so the bar moves even
    // while one big file is read
    let band = 24.0f32.min(fw);
    let sweep = (t * 0.9).fract();
    let hx = bx + (fw + band) * sweep - band;
    let (l, r) = (hx.max(bx), (hx + band).min(bx + fw));
    const STEPS: usize = 16;
    for i in 0..STEPS {
        let (a, b) = (l + (r - l) * i as f32 / STEPS as f32, l + (r - l) * (i + 1) as f32 / STEPS as f32);
        let mid = ((a + b) / 2.0 - hx) / band;
        let glow = 1.0 - (mid * 2.0 - 1.0).abs();
        if b > a {
            c.fill(a, by + 1.0, b - a, bh - 2.0, [1.0, 0.92, 0.75, 0.35 * glow * fade]);
        }
    }
    let pct = format!("{:.0}%", frac * 100.0);
    c.text(bx, by + bh + 5.0, detail, 8.0, alpha(MUTED, fade));
    c.text_right(bx + bw, by + bh + 5.0, &pct, 8.0, alpha(FG, fade));
}

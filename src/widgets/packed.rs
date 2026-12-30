//! Panoram's own widgets from packs (plan AH): a widget built in can be drawn instead by a signed,
//! sandboxed module from the one update path (updates.rs `WIDGETS`, named `pano-<widget>`), so how
//! it looks changes without a release. The built-in code decides everything else: whether the
//! widget shows, what it says (in Pano's language, from the text pack), how big a room it gets and
//! when it moves. The pack gets that as JSON (`data`) and only draws. Without a pack, or when it
//! stops, the built-in widget draws, so nothing depends on a download.
//!
//! The pack sources are in `packs/widgets/`; CI on main signs and publishes one whose files changed.

use super::addon::AddOn;
use super::{panel, At, Kind, Widget};
use crate::bar_style as s;
use std::collections::HashMap;
use std::time::Instant;

/// The widget packs Panoram fetches, by the widget each draws.
pub const PACKS: &[(Kind, &str)] = &[
    (Kind::Progress, "pano-progress"),
    (Kind::Timer, "pano-timer"),
    (Kind::Maths, "pano-maths"),
    (Kind::Weather, "pano-weather"),
    (Kind::Flight, "pano-flight"),
];

/// Their names, for the update path.
pub const NAMES: &[&str] = &["pano-progress", "pano-timer", "pano-maths", "pano-weather", "pano-flight"];

/// The pack that draws a kind of widget, if one may.
pub fn pack_for(kind: Kind) -> Option<&'static str> {
    PACKS.iter().find(|p| p.0 == kind).map(|p| p.1)
}

/// The style set's sizes a pack lays out with, in logical pixels (the looks pack changes them).
pub fn style() -> serde_json::Value {
    serde_json::json!({
        "pad": s::PAD, "gap": s::GAP, "line": s::LINE, "text_px": s::TEXT_PX, "pic": s::PIC,
        "ring_r": s::RING_R, "track": s::TRACK, "ring_square": s::CLOCK_RING,
        "block_w": s::BLOCK_W, "min_text_w": s::MIN_TEXT_W, "corner": s::CORNER,
        "half": s::HALF, "icon": s::ICON, "alpha": super::addon::sandbox::alphas(),
    })
}

/// A pack drawing one widget.
pub struct Packed {
    kind: Kind,
    w: AddOn,
    data: String,
    born: Instant,
    /// Whether the built-in widget would move now: the pack redraws as often, no more.
    moving: bool,
    dpi: f32,
}

impl Packed {
    fn step(&mut self) {
        self.w.step(self.born.elapsed().as_secs_f32());
        self.w.quiet();
    }
}

impl Widget for Packed {
    fn kind(&self) -> Kind {
        self.kind
    }

    fn size(&self) -> (f32, f32) {
        self.w.size()
    }

    /// The shared panel across the room, and the pack's shapes on it.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let (w, h) = self.size();
        let across = w.max(at.room);
        if panel(x, y, across, h, self.dpi, c, a, k) <= 0.0 {
            return;
        }
        self.w.paint_across(x, y, across, c, a, k);
    }

    fn moving(&self, _reduce: bool) -> bool {
        self.moving
    }
}

/// The packs drawing the widgets showing, kept with the bar's widgets (bar_media.rs).
#[derive(Default)]
pub struct Packs {
    shown: Vec<Packed>,
    /// A pack that isn't here, didn't open or stopped, with the update path's generation then:
    /// not looked for again until a new version could be in use.
    failed: HashMap<Kind, u64>,
}

impl Packs {
    /// Brings the packs in line with the widgets showing: one opened for a widget that has a pack
    /// installed, fed its data when that changes, stepped a frame; one whose widget went is closed.
    pub fn sync<'a>(&mut self, showing: impl Iterator<Item = &'a dyn Widget>, dpi: f32, max_w: f32, reduce: bool) -> bool {
        let gen = crate::updates::generation();
        let mut changed = false;
        let mut seen = vec![];
        for nw in showing {
            let kind = nw.kind();
            let (Some(name), Some(data)) = (pack_for(kind), nw.pack_data()) else { continue };
            seen.push(kind);
            let data = serde_json::json!({ "room": max_w / dpi, "reduce": reduce, "style": style(), "data": data }).to_string();
            let i = match self.shown.iter().position(|p| p.kind == kind) {
                Some(i) => i,
                None => {
                    if self.failed.get(&kind) == Some(&gen) {
                        continue;
                    }
                    if crate::widgets::addon::installed(name).is_none() {
                        self.failed.insert(kind, gen);
                        continue;
                    }
                    match crate::widgets::addon::open_installed(name, dpi, max_w) {
                        Ok(w) => {
                            self.shown.push(Packed { kind, w, data: String::new(), born: Instant::now(), moving: false, dpi });
                            changed = true;
                            self.shown.len() - 1
                        }
                        Err(e) => {
                            crate::logs::append("widgets", &format!("{name} didn't open: {e:#}"));
                            self.failed.insert(kind, gen);
                            continue;
                        }
                    }
                }
            };
            let p = &mut self.shown[i];
            if p.data != data {
                p.w.data(&data);
                p.data = data;
            }
            let before = p.size();
            p.moving = nw.moving(reduce);
            p.step();
            changed |= p.size() != before;
            if !p.w.running() {
                crate::logs::append("widgets", &format!("{name} stopped; the built-in widget shows"));
                self.failed.insert(kind, gen);
                self.shown.remove(i);
                changed = true;
            }
        }
        let before = self.shown.len();
        self.shown.retain(|p| seen.contains(&p.kind));
        changed || self.shown.len() != before
    }

    /// The pack drawing `kind`, when one is.
    pub fn get(&self, kind: Kind) -> Option<&Packed> {
        self.shown.iter().find(|p| p.kind == kind && p.size().1 > 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack's module as built by `cargo build --release --target wasm32-unknown-unknown` in
    /// packs/widgets. Missing: the test is skipped here, and fails in CI (PANORAM_PACKS_BUILT),
    /// which builds them first.
    fn built(name: &str) -> Option<Vec<u8>> {
        let path = format!("packs/widgets/target/wasm32-unknown-unknown/release/{}.wasm", name.replace('-', "_"));
        match std::fs::read(&path) {
            Ok(b) => Some(b),
            Err(_) if std::env::var_os("PANORAM_PACKS_BUILT").is_some() => panic!("{path} isn't built"),
            Err(_) => {
                eprintln!("{path} isn't built: skipped");
                None
            }
        }
    }

    /// The pack in a folder as the update path leaves it, with its own manifest.
    fn load(name: &str, dpi: f32, room: f32) -> Option<AddOn> {
        let wasm = built(name)?;
        let short = name.trim_start_matches("pano-");
        let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("packs/widgets/{short}/manifest.json")).unwrap()).unwrap();
        assert_eq!(m["name"], name);
        assert_eq!(m["inputs"], serde_json::json!(["data"]), "a pack takes only its data");
        assert_eq!(m["outputs"], serde_json::json!(["draw"]), "a pack only draws");
        m["module"]["sha256"] = crate::widgets::addon::manifest::sha256_hex(&wasm).into();
        m["min_panoram"] = env!("CARGO_PKG_VERSION").into();
        let dir = std::env::temp_dir().join(format!("panoram-pack-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("widget.wasm"), &wasm).unwrap();
        std::fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
        Some(AddOn::load(&dir, dpi, room).unwrap())
    }

    /// The pack drawing `native`'s data, against `native` itself: the same size, and pixels that
    /// differ only at anti-aliased edges.
    fn same_as_built_in(native: &dyn Widget, dpi: f32, room: f32) {
        let name = pack_for(native.kind()).unwrap();
        let Some(mut w) = load(name, dpi, room) else { return };
        let data = serde_json::json!({ "room": room / dpi, "reduce": true, "style": style(), "data": native.pack_data().unwrap() }).to_string();
        w.data(&data);
        let mut p = Packed { kind: native.kind(), w, data, born: Instant::now(), moving: false, dpi };
        p.step();
        assert!(p.w.running(), "{name} stopped");
        let (nw, nh) = native.size();
        let (pw, ph) = p.size();
        assert!((nw - pw).abs() <= 1.0 && (nh - ph).abs() <= 1.0, "{name}: {pw}x{ph}, built in {nw}x{nh}");
        let at = At { t: 0.0, room, reduce: true };
        let (mut off, mut n) = (0usize, 0usize);
        let mut y = 0.5;
        while y < nh {
            let mut x = 0.5;
            while x < room {
                let (mut c1, mut a1, mut c2, mut a2) = ([0.0; 3], 0.0, [0.0; 3], 0.0);
                native.paint(x, y, &at, &mut c1, &mut a1, 1.0);
                p.paint(x, y, &at, &mut c2, &mut a2, 1.0);
                let diff = (a1 - a2).abs().max(c1.iter().zip(&c2).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max));
                if diff > 0.2 {
                    off += 1;
                }
                n += 1;
                x += 1.0;
            }
            y += 1.0;
        }
        let share = off as f32 / n.max(1) as f32;
        assert!(share < 0.01, "{name}: {:.1}% of pixels differ from the built-in widget", share * 100.0);
    }

    #[test]
    fn each_pack_draws_what_its_widget_draws() {
        let (dpi, room) = (1.25, 560.0);
        let long = "A very long line of words that has to wrap inside the widget's room to fit it".to_string();
        let progress = super::super::progress::Progress::lay_out(super::super::progress::tests::key("Pano's voice"), dpi, room);
        same_as_built_in(&progress, dpi, room);
        let progress = super::super::progress::Progress::lay_out(super::super::progress::tests::key(&long), dpi, room);
        same_as_built_in(&progress, dpi, room);
        let sign = crate::clock::timer::Sign { left: std::time::Duration::from_secs(300), total: std::time::Duration::from_secs(600), more: 2, lang: "en", label: Some("Tea".into()) };
        let timer = super::super::timer::Timer::lay_out(sign, ("5:00".to_string(), 2, "en", Some("Tea".into())), Instant::now(), dpi, room);
        same_as_built_in(&timer, dpi, room);
        let maths = super::super::maths::Maths::new(r"\zeta(s) = \sum_{n=1}^{\infty} \frac{1}{n^s}", dpi, room).unwrap();
        same_as_built_in(&maths, dpi, room);
        let weather = super::super::weather::WeatherCard::new(&crate::weather::tests::sample(), dpi, room, false);
        same_as_built_in(&weather, dpi, room);
        let flight = super::super::flight::FlightCard::new(&super::super::flight::tests::sample(), dpi, room, crate::flights::parse_time("2026-12-24T16:40-06:00").unwrap()).unwrap();
        same_as_built_in(&flight, dpi, room);
    }

    #[test]
    fn every_pack_is_fetched_and_has_a_source() {
        for (_, name) in PACKS {
            assert!(NAMES.contains(name));
            let short = name.trim_start_matches("pano-");
            assert!(std::path::Path::new(&format!("packs/widgets/{short}/src/lib.rs")).exists(), "{name} has no source");
        }
        assert_eq!(NAMES.len(), PACKS.len());
    }
}

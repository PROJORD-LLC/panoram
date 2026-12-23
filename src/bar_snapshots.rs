//! The gate for plan part F: the island bar looks the same on Windows, macOS and Linux. Each
//! state is drawn by the bar's own code at two display scalings and compared with the saved
//! pictures in tests/bar/, which every platform's CI run checks against, so all three match
//! each other too.
//!
//! - New or changed look, on purpose: `PANORAM_SNAPSHOTS=update cargo test --profile quick
//!   bar_looks_the_same_everywhere`, then look at the pictures before committing them.
//! - `PANORAM_SNAPSHOT_OUT=<dir>` also writes what this platform drew (CI keeps them).
//!
//! Small differences in the system's maths library (the orb's sines and exponentials) move a
//! few pixels by a step or two; anything more is a real difference and fails.

use crate::meter::Reading;
use crate::orb::Signals;
use crate::overlay::{Area, Bar};
use crate::ui_state::{Shown, Tone};

const AREA: Area = Area { l: 0.0, t: 0.0, r: 1920.0, b: 1032.0 };
const DT: f32 = 1.0 / 60.0;
const QUIET: Reading = Reading { level: 0.0, pitch: 0.4, active: false };
const TALK: Reading = Reading { level: 0.6, pitch: 0.5, active: true };
/// Room around the bar in each picture.
const PAD: i32 = 24;
/// A pixel differs when a colour channel is off by more than this ...
const NEAR: u8 = 6;
/// ... and a picture differs when more than this share of its pixels do, or any is off by more
/// than [`FAR`].
const SHARE: f64 = 0.002;
const FAR: u8 = 48;

static TERMS: &[(&str, &str)] =
    &[("Terms of Use", "https://projord.com/panoram/terms"), ("Privacy Policy", "https://projord.com/panoram/privacy")]; // gate: links

fn status(id: u64, text: &str) -> Shown {
    Shown { id, text: text.into(), message: false, tone: Tone::Normal, ..Default::default() }
}

fn message(id: u64, text: &str, tone: Tone) -> Shown {
    Shown { id, text: text.into(), message: true, tone, pinned: true, ..Default::default() }
}

/// The wallpaper behind the bar: a dark gradient with a light window on the right, so the
/// frosted background has something to show.
fn wall(x: i32, y: i32) -> [u8; 3] {
    if x > 1000 && y > 30 {
        return [233, 237, 242];
    }
    let f = ((x as f32 / 1920.0) * 0.6 + (y as f32 / 1032.0) * 0.4).clamp(0.0, 1.0);
    let (a, b) = ([29.0, 49.0, 87.0], [11.0, 16.0, 27.0]);
    [0, 1, 2].map(|k| (a[k] + (b[k] - a[k]) * f) as u8)
}

fn frost(bar: &mut Bar) {
    let Some((x0, y0, w, h)) = bar.frame_rect() else { return };
    let (gx, gy, gw, gh) = (x0 - 80, y0 - 80, w as usize + 160, h as usize + 160);
    let mut bg = vec![0u8; gw * gh * 4];
    for j in 0..gh {
        for i in 0..gw {
            let c = wall(gx + i as i32, gy + j as i32);
            bg[(j * gw + i) * 4..][..4].copy_from_slice(&[c[2], c[1], c[0], 255]);
        }
    }
    bar.set_backdrop(&bg, gw * 4, gx, gy, gw, gh);
}

fn run(bar: &mut Bar, secs: f32, voice: Reading, busy: bool, shown: &Shown, sig: Signals) {
    for _ in 0..(secs / DT).round() as usize {
        bar.set_signals(sig);
        bar.step(DT, voice, busy, shown);
    }
}

/// The bar over the wallpaper, as the screen would show it.
fn picture(bar: &mut Bar) -> image::RgbImage {
    frost(bar);
    let (x0, y0, w, h) = bar.frame_rect().expect("the bar is showing");
    let (w, h) = (w as usize, h as usize);
    let mut buf = vec![0u8; w * h * 4];
    bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
    let (cw, ch) = (w as u32 + 2 * PAD as u32, h as u32 + 2 * PAD as u32);
    let mut img = image::RgbImage::from_fn(cw, ch, |i, j| image::Rgb(wall(x0 - PAD + i as i32, y0 - PAD + j as i32)));
    for j in 0..h {
        for i in 0..w {
            let k = (j * w + i) * 4;
            let a = buf[k + 3] as f32 / 255.0;
            let px = img.get_pixel_mut(i as u32 + PAD as u32, j as u32 + PAD as u32);
            for (c, s) in [(0, 2), (1, 1), (2, 0)] {
                px.0[c] = (buf[k + s] as f32 + px.0[c] as f32 * (1.0 - a)).round().min(255.0) as u8;
            }
        }
    }
    img
}

/// Every state of the bar the gate checks, by name.
fn states(dpi: f32) -> Vec<(String, image::RgbImage)> {
    let q = Signals::default();
    let none = Shown::default();
    let mut out = Vec::new();
    let mut add = |name: &str, bar: &mut Bar| out.push((format!("{name}@{dpi}x"), picture(bar)));

    // Opening on speech: the circle growing in, then "Listening" with the waves.
    let mut bar = Bar::new(dpi, AREA);
    run(&mut bar, 0.15, TALK, false, &none, q);
    add("1-opening", &mut bar);
    run(&mut bar, 1.0, TALK, false, &none, q);
    add("2-listening", &mut bar);

    // Working: three steps, the newest bright.
    for (id, s) in ["Opening Chrome", "Searching the web", "Reading the result"].iter().enumerate() {
        run(&mut bar, 0.5, QUIET, true, &status(id as u64 + 1, s), q);
    }
    run(&mut bar, 1.0, QUIET, true, &status(3, "Reading the result"), q);
    add("3-steps", &mut bar);

    // Searching: the small orb circling.
    run(&mut bar, 1.0, QUIET, true, &status(4, "Searching the web"), Signals { search: true, ..q });
    add("4-searching", &mut bar);

    // A reply, all words in.
    let reply = message(5, "Hugging Face is a privately held company. Its founders started it in New York in 2016.", Tone::Normal);
    run(&mut bar, 3.0, QUIET, false, &reply, q);
    add("5-reply", &mut bar);

    // The colours that mean something: a warning, a question before something destructive,
    // something lasting confirmed.
    let mut bar = Bar::new(dpi, AREA);
    run(&mut bar, 0.6, TALK, false, &none, q);
    run(&mut bar, 2.0, QUIET, false, &message(6, "I didn't catch that clearly.", Tone::Warning), q);
    add("6-warning", &mut bar);
    run(&mut bar, 2.0, QUIET, false, &message(7, "Delete 3 files?", Tone::Confirm), q);
    add("7-confirm", &mut bar);
    run(&mut bar, 2.0, QUIET, false, &message(8, "Signed in to Projord.", Tone::Success), q);
    add("8-confirmed", &mut bar);

    // The terms, with the legal links and bullet points.
    let mut bar = Bar::new(dpi, AREA);
    run(&mut bar, 0.6, TALK, false, &none, q);
    let terms = Shown {
        links: TERMS,
        ..message(9, "\u{2022} What you say is sent to your AI service.\nDo you agree to the Terms of Use and Privacy Policy?", Tone::Normal)
    };
    run(&mut bar, 3.0, QUIET, false, &terms, q);
    add("9-terms", &mut bar);

    // The usage ring, under half left.
    let mut bar = Bar::new(dpi, AREA);
    bar.set_usage(Some(0.2));
    run(&mut bar, 0.6, TALK, false, &none, q);
    run(&mut bar, 2.0, QUIET, true, &status(10, "Thinking"), q);
    add("10-usage", &mut bar);

    // The very first start: the orb alone and big in the middle, then on its way to its spot
    // with its dark circle growing in.
    let mut bar = Bar::new(dpi, AREA);
    bar.intro(1.0, true);
    run(&mut bar, 0.6, QUIET, false, &none, q);
    add("11-first-start", &mut bar);
    run(&mut bar, 0.52, QUIET, false, &none, q);
    add("12-first-start-arriving", &mut bar);
    out
}

/// How far apart two pictures are: (pixels off by more than [`NEAR`], the most any is off).
fn difference(a: &image::RgbImage, b: &image::RgbImage) -> Option<(usize, u8)> {
    if a.dimensions() != b.dimensions() {
        return None;
    }
    let (mut off, mut most) = (0, 0u8);
    for (p, q) in a.pixels().zip(b.pixels()) {
        let d = (0..3).map(|c| p.0[c].abs_diff(q.0[c])).max().unwrap_or(0);
        if d > NEAR {
            off += 1;
        }
        most = most.max(d);
    }
    Some((off, most))
}

#[test]
fn bar_looks_the_same_everywhere() {
    let refs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bar");
    let update = std::env::var("PANORAM_SNAPSHOTS").is_ok_and(|v| v == "update");
    let out = std::env::var_os("PANORAM_SNAPSHOT_OUT").map(std::path::PathBuf::from);
    if let Some(o) = &out {
        std::fs::create_dir_all(o).unwrap();
    }
    let mut failed = Vec::new();
    for dpi in [1.0, 2.0] {
        for (name, img) in states(dpi) {
            let file = format!("{name}.png");
            if let Some(o) = &out {
                img.save(o.join(&file)).unwrap();
            }
            if update {
                std::fs::create_dir_all(&refs).unwrap();
                img.save(refs.join(&file)).unwrap();
                continue;
            }
            let Ok(want) = image::open(refs.join(&file)).map(|i| i.to_rgb8()) else {
                failed.push(format!("{file}: no saved picture (PANORAM_SNAPSHOTS=update makes one)"));
                continue;
            };
            match difference(&img, &want) {
                None => failed.push(format!("{file}: {:?} here, {:?} saved", img.dimensions(), want.dimensions())),
                Some((off, most)) => {
                    let share = off as f64 / (img.width() * img.height()) as f64;
                    println!("{file:24} {off:6} pixels off by more than {NEAR}, the most by {most}");
                    if share > SHARE || most > FAR {
                        failed.push(format!("{file}: {off} pixels differ ({:.2}%), the most by {most}", share * 100.0));
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "the bar looks different here:\n{}", failed.join("\n"));
}

/// Projord's plans as cards under Pano's line, for looking at (not part of the gate above):
/// `PANORAM_PLANS_OUT=<dir> cargo test --profile quick plans_in_the_bar -- --ignored`.
#[test]
#[ignore]
fn plans_in_the_bar() {
    let Some(out) = std::env::var_os("PANORAM_PLANS_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let plans = crate::projord::parse_plans(&serde_json::json!({
        "plans": [
            { "id": "free", "name": "Free", "price_cents": { "month": 0, "year": 0 }, "free_multiple": 1 },
            { "id": "plus", "name": "Plus", "price_cents": { "month": 1000, "year": 10000 }, "free_multiple": 3.5 },
            { "id": "pro", "name": "Pro", "price_cents": { "month": 2000, "year": 20000 }, "free_multiple": 7 },
            { "id": "max", "name": "Max", "price_cents": { "month": 6000, "year": 60000 }, "free_multiple": 20 },
            { "id": "enterprise", "name": "Enterprise" }
        ],
        "packs": [{ "id": "credits-5", "price_cents": 500, "credits": 5000 }, { "id": "credits-10", "price_cents": 1000, "credits": 10000 }]
    }))
    .unwrap();
    let q = Signals::default();
    for dpi in [1.0, 2.0] {
        for (name, cards) in [("plans", crate::connectors::builtin::plan_cards(&plans)), ("packs", crate::connectors::builtin::pack_cards(&plans))] {
            let mut bar = Bar::new(dpi, AREA);
            run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
            crate::cards::offer(cards);
            let line = if name == "plans" { "Projord's plans" } else { "Credit packs" };
            run(&mut bar, 3.0, QUIET, false, &message(1, line, Tone::Normal), q);
            picture(&mut bar).save(out.join(format!("{name}@{dpi}x.png"))).unwrap();
        }
    }
}

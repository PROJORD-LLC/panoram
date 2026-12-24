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

fn frost_on(bar: &mut Bar, wall: fn(i32, i32) -> [u8; 3]) {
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
    picture_on(bar, wall)
}

/// The bar over any background.
fn picture_on(bar: &mut Bar, wall: fn(i32, i32) -> [u8; 3]) -> image::RgbImage {
    frost_on(bar, wall);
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

    // Pano holds the mouse and keyboard (control.rs): the mini bubble faces its pointer, down
    // and to the right; then a click's ripple, halfway through.
    let mut bar = Bar::new(dpi, AREA);
    run(&mut bar, 0.6, TALK, false, &none, q);
    let held = Signals { control: true, pointer: Some((1500.0, 700.0)), ..q };
    run(&mut bar, 1.5, QUIET, true, &status(11, "Opening Chrome"), held);
    add("13-in-control", &mut bar);
    bar.feed_hand(crate::orb::Hand::Click { count: 1, right: false });
    run(&mut bar, crate::ripple::LIFE / 2.0, QUIET, true, &status(11, "Opening Chrome"), held);
    add("14-in-control-click", &mut bar);
    out
}

/// The mini bubble and its ripples on light and dark backgrounds, for looking at (not part of the
/// gate): `PANORAM_CONTROL_OUT=<dir> cargo test --profile quick in_control_pictures -- --ignored`.
/// Writes each moment, and a strip of frames of a move and a click.
#[test]
#[ignore]
fn in_control_pictures() {
    use crate::orb::Hand;
    let Some(out) = std::env::var_os("PANORAM_CONTROL_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let q = Signals::default();
    let light: fn(i32, i32) -> [u8; 3] = |_, _| [244, 246, 250];
    let dark: fn(i32, i32) -> [u8; 3] = |_, _| [18, 20, 26];
    let status = status(1, "Opening Chrome");
    for (bg_name, bg) in [("light", light), ("dark", dark)] {
        let save = |bar: &mut Bar, name: &str| picture_on(bar, bg).save(out.join(format!("{bg_name}-{name}.png"))).unwrap();
        let mut bar = Bar::new(2.0, AREA);
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 1.0, QUIET, true, &status, q);
        save(&mut bar, "0-before");
        let (cx, cy) = (bar.orb_centre().0, bar.orb_centre().1);
        // Facing the pointer at a few places round the screen.
        for (n, (dx, dy)) in [(600.0, 0.0), (400.0, 400.0), (0.0, 500.0), (-500.0, 200.0), (-500.0, -40.0)].iter().enumerate() {
            let s = Signals { control: true, pointer: Some((cx + dx, cy + dy)), ..q };
            run(&mut bar, 1.0, QUIET, true, &status, s);
            save(&mut bar, &format!("1-facing-{n}"));
        }
        let s = Signals { control: true, pointer: Some((cx + 400.0, cy + 400.0)), ..q };
        run(&mut bar, 1.0, QUIET, true, &status, s);
        for (name, h, at) in [
            ("2-click", Hand::Click { count: 1, right: false }, 0.5),
            ("3-double-click", Hand::Click { count: 2, right: false }, 0.6),
            ("4-right-click", Hand::Click { count: 1, right: true }, 0.5),
            ("5-key", Hand::Keys(1), 0.5),
            ("6-scroll-down", Hand::Scroll { dx: 0.0, dy: 1.0 }, 0.5),
        ] {
            bar.feed_hand(h);
            run(&mut bar, crate::ripple::life(matches!(h, Hand::Keys(_) | Hand::Scroll { .. })) * at, QUIET, true, &status, s);
            save(&mut bar, name);
            run(&mut bar, 1.0, QUIET, true, &status, s);
        }
        bar.feed_hand(Hand::Press);
        run(&mut bar, 0.5, QUIET, true, &status, s);
        save(&mut bar, "7-held");
        bar.feed_hand(Hand::Release);
        run(&mut bar, 0.15, QUIET, true, &status, s);
        save(&mut bar, "8-let-go");
        run(&mut bar, 1.0, QUIET, true, &status, s);
        // Handed back: the mini bubble shrinks away.
        run(&mut bar, 1.0, QUIET, true, &status, q);
        save(&mut bar, "9-after");
        // A strip: the pointer moves from the right to below, then a click.
        let mut frames = Vec::new();
        let s1 = Signals { control: true, pointer: Some((cx + 600.0, cy)), ..q };
        run(&mut bar, 1.0, QUIET, true, &status, s1);
        let s2 = Signals { control: true, pointer: Some((cx + 100.0, cy + 600.0)), ..q };
        for i in 0..12 {
            if i == 6 {
                bar.feed_hand(Hand::Click { count: 1, right: false });
            }
            run(&mut bar, 0.06, QUIET, true, &status, s2);
            frames.push(picture_on(&mut bar, bg));
        }
        let (fw, fh) = frames[0].dimensions();
        let mut strip = image::RgbImage::new(fw * frames.len() as u32, fh);
        for (i, f) in frames.iter().enumerate() {
            image::imageops::replace(&mut strip, f, i as i64 * fw as i64, 0);
        }
        strip.save(out.join(format!("{bg_name}-strip.png"))).unwrap();
    }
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
    // Timers set by other tests would show in the bar.
    let _timers = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
    crate::clock::timer::cancel_all();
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

/// Projord's plans in the list widget under Pano's line, for looking at (not part of the gate above):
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
        for (name, items) in [("plans", crate::connectors::builtin::plan_items(&plans)), ("packs", crate::connectors::builtin::pack_items(&plans))] {
            let mut bar = Bar::new(dpi, AREA);
            run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
            crate::widgets::list::offer(items);
            let line = if name == "plans" { "Projord's plans" } else { "Credit packs" };
            run(&mut bar, 3.0, QUIET, false, &message(1, line, Tone::Normal), q);
            picture(&mut bar).save(out.join(format!("{name}@{dpi}x.png"))).unwrap();
        }
    }
}

/// Every element the bubble draws, at 1x and 2x, for looking at side by side (not part of the
/// gate above): `PANORAM_STYLES_OUT=<dir> cargo test --profile quick every_element_in_the_bar -- --ignored`.
#[test]
#[ignore]
fn every_element_in_the_bar() {
    use crate::widgets::list::{Item, Pic};
    use crate::widgets::Picture;
    let Some(out) = std::env::var_os("PANORAM_STYLES_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let q = Signals::default();
    // A made-up picture: a diagonal two-colour gradient with a light disc, `w` x `h`.
    let made = |w: usize, h: usize, a: [u8; 3], b: [u8; 3]| {
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let u = (x as f32 / w as f32 + y as f32 / h as f32) / 2.0;
                let disc = ((x as f32 - w as f32 * 0.35).hypot(y as f32 - h as f32 * 0.4) < h as f32 * 0.22) as u8 as f32;
                for k in 0..3 {
                    let v = a[k] as f32 + (b[k] as f32 - a[k] as f32) * u;
                    rgba.push((v + (250.0 - v) * disc * 0.8) as u8);
                }
                rgba.push(255);
            }
        }
        std::sync::Arc::new(Picture { w, h, rgba })
    };
    let icon = |rgb: [u8; 3]| {
        image::RgbaImage::from_fn(64, 64, |x, y| {
            let (dx, dy) = (x as f32 - 31.5, y as f32 - 31.5);
            if dx.hypot(dy) > 30.0 {
                image::Rgba([0, 0, 0, 0])
            } else if dy.abs() < 6.0 && dx.abs() < 18.0 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([rgb[0], rgb[1], rgb[2], 255])
            }
        })
    };
    crate::icons::put_for_test("harbordaily.test", icon([200, 60, 50]));
    crate::icons::put_for_test("northtimes.test", icon([40, 120, 220]));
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
    let now = |title: &str, by: &str, cover: Option<std::sync::Arc<Picture>>| crate::media::Now {
        app: "Tunes".into(),
        title: title.into(),
        artist: by.into(),
        cover,
        position: 74.0,
        duration: 212.0,
        playing: false,
        stopped: false,
        read_at: std::time::Instant::now(),
    };
    for dpi in [1.0, 2.0] {
        let save = |name: &str, bar: &mut Bar| picture(bar).save(out.join(format!("{name}@{dpi}x.png"))).unwrap();
        for (name, img) in states(dpi) {
            img.save(out.join(format!("{name}.png"))).unwrap();
        }
        let shows = |line: &str, items: Option<Vec<Item>>, sources: &[&str]| {
            let mut bar = Bar::new(dpi, AREA);
            run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
            if let Some(c) = items {
                crate::widgets::list::offer(c);
            }
            let m = Shown { sources: sources.iter().map(|s| s.to_string()).collect(), ..message(1, line, Tone::Normal) };
            run(&mut bar, 3.0, QUIET, false, &m, q);
            bar
        };
        save("13-sources-one", &mut shows("Harbor Daily says the vote passed 52 to 48.", None, &["harbordaily.test"]));
        save("14-sources-three", &mut shows("Three sites say the launch moved to March 4.", None, &["northtimes.test", "harbordaily.test", "westwire.test"]));
        let card = |pic: Pic, lines: &[&str]| Item { pic, lines: lines.iter().map(|l| l.to_string()).collect() };
        save(
            "15-card-picture",
            &mut shows("Here's the one I found.", Some(vec![card(Pic::Image(made(160, 120, [40, 90, 170], [200, 80, 120])), &["Trail runner 4", "$129", "Ships in 2 days"])]), &[]),
        );
        save("16-card-orb", &mut shows("You're on Max.", Some(vec![card(Pic::Orb("max".into()), &["Max", "$60 a month"])]), &[]));
        save("17-card-usage", &mut shows("Here's your usage.", Some(vec![card(Pic::Usage(0.35), &["35% left today", "Resets at midnight"])]), &[]));
        save("18-cards-two-pictures", &mut shows(
            "Two covers match.",
            Some(vec![
                card(Pic::Image(made(120, 120, [30, 160, 110], [20, 60, 90])), &["Northern Lights", "Kai Rivers"]),
                card(Pic::Image(made(120, 120, [220, 140, 40], [140, 40, 60])), &["Harbor Song", "The Wires"]),
            ]),
            &[],
        ));
        save("19-plans", &mut shows("Projord's plans", Some(crate::connectors::builtin::plan_items(&plans)), &[]));
        save("20-packs", &mut shows("Credit packs", Some(crate::connectors::builtin::pack_items(&plans)), &[]));
        save(
            "20b-clock-list",
            &mut shows(
                "You have 2 alarms. The next is 7 am tomorrow.",
                Some(vec![card(Pic::Clock(7 * 60), &["7 am", "Tomorrow", "Dentist"]), card(Pic::Clock(18 * 60 + 30), &["6:30 pm", "Every weekday"])]),
                &[],
            ),
        );
        crate::media::show_for_test(Some(now("Northern Lights", "Kai Rivers", None)));
        save("21-player", &mut shows("Playing Northern Lights.", None, &[]));
        crate::media::show_for_test(Some(now("Harbor Song", "The Wires", Some(made(120, 120, [220, 140, 40], [140, 40, 60])))));
        save("22-player-cover", &mut shows("Playing Harbor Song.", None, &[]));
        crate::media::show_for_test(None);
        let clip = crate::clip::State {
            title: "How bridges hold".into(),
            by: "Field Notes".into(),
            playing: false,
            position: 31.0,
            duration: 95.0,
            read_at: std::time::Instant::now(),
            video: Some((1280, 720)),
        };
        crate::clip::set_for_test(Some(clip), Some(made(320, 180, [60, 110, 160], [20, 30, 50])));
        save("23-video", &mut shows("Here's the clip.", None, &[]));
        // A sound Sound Search found, with the credit its licence asks for (found_sounds.rs).
        let found = crate::clip::State {
            title: "delphis FART 03.wav".into(),
            by: "delphidebrain, CC BY 4.0, Freesound via Openverse".into(),
            playing: true,
            position: 1.2,
            duration: 3.5,
            read_at: std::time::Instant::now(),
            video: None,
        };
        crate::clip::set_for_test(Some(found), None);
        save("23-found-sound", &mut shows("Here's a wetter one.", None, &[]));
        crate::clip::set_for_test(None, None);
        crate::widgets::checkout::open_for_test(true);
        save("24-checkout", &mut shows("Here's Pro's checkout.", None, &[]));
        crate::widgets::checkout::open_for_test(false);
        // Projord Wallet's card, settled (reduce motion holds it still, the sheen mid-card).
        let w = crate::wallet::tests::sample();
        crate::widgets::wallet_card::offer(w.face(&w.cards[0], &serde_json::json!({ "cards": { "pm_aaaaaaaa": { "nickname": "Travel" } } })).unwrap());
        let mut bar = Bar::new(dpi, AREA);
        bar.reduce = true;
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 3.0, QUIET, false, &message(1, "I'll use your Travel card, Visa ending in 4242.", Tone::Normal), q);
        save("25-payment-card", &mut bar);
        // A flight in the air, half way (its track and dot), with Pano's answer.
        crate::widgets::flight::offer(&crate::widgets::flight::tests::sample_now());
        save("26-flight", &mut shows("UA1234 is in the air, 37 minutes late.", None, &[]));
        // A long list: compact rows instead of dropping any (scale, don't drop).
        let many: Vec<Item> = (1..=9).map(|i| card(Pic::Tokens((i % 3 + 1) as u8), &[&format!("Pack {i}"), &format!("${}", i * 5), "Never expires"])).collect();
        save("27-long-list", &mut shows("Nine packs match.", Some(many), &[]));
        // Each widget gets its own room: never over the orb, the words or another widget.
        crate::media::show_for_test(Some(now("Northern Lights", "Kai Rivers", None)));
        let mut bar = Bar::new(dpi, AREA);
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 3.0, QUIET, false, &Shown::default(), q);
        save("28-player-alone", &mut bar);
        save(
            "29-player-long-message",
            &mut shows("Playing Northern Lights by Kai Rivers, from the album Long Winter. It runs three and a half minutes, and the next track is Harbor Song by The Wires.", None, &[]),
        );
        let mut bar = Bar::new(dpi, AREA);
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 3.0, TALK, true, &message(1, "Playing Northern Lights.", Tone::Normal), q);
        save("30-player-talking", &mut bar);
        let mut bar = Bar::new(dpi, AREA);
        bar.apply(crate::ui_state::BarCommand::Spot { top: false, col: crate::ui_state::Col::Right });
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 3.0, QUIET, false, &message(1, "Playing Northern Lights.", Tone::Normal), q);
        save("31-player-corner", &mut bar);
        crate::media::show_for_test(None);
        crate::widgets::flight::offer(&crate::widgets::flight::tests::sample_now());
        save(
            "32-two-widgets",
            &mut shows("UA1234 is late. Here are two packs.", Some(vec![card(Pic::Tokens(1), &["$5 pack", "Never expires"]), card(Pic::Tokens(2), &["$10 pack"])]), &[]),
        );
        crate::widgets::wallet_card::offer(w.face(&w.cards[0], &serde_json::Value::Null).unwrap());
        let mut bar = Bar::new(dpi, AREA);
        bar.reduce = true;
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        crate::widgets::list::offer(vec![card(Pic::Orb("pro".into()), &["Pro", "$20 a month"])]);
        run(&mut bar, 3.0, QUIET, false, &message(1, "Pro, with your Visa ending in 4242.", Tone::Normal), q);
        save("33-card-and-list", &mut bar);
        crate::widgets::checkout::open_for_test(true);
        let mut bar = Bar::new(dpi, AREA);
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 3.0, QUIET, false, &Shown::default(), q);
        save("34-checkout-alone", &mut bar);
        crate::widgets::checkout::open_for_test(false);
        {
            let _one = crate::game_host::tests::SLOT.lock().unwrap_or_else(|e| e.into_inner());
            crate::game_host::start("solitaire", None, None).unwrap();
            let mut bar = Bar::new(dpi, AREA);
            bar.reduce = true;
            run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
            run(&mut bar, 3.0, QUIET, false, &Shown::default(), q);
            save("35-game-alone", &mut bar);
            crate::game_host::quit();
        }
    }
}

/// Projord Wallet's card tilting, as frames a second apart at 1x and 2x, and how long a frame of
/// the bar takes with it and without (not part of the gate):
/// `PANORAM_STYLES_OUT=<dir> cargo test --profile quick card_tilts -- --ignored --nocapture`.
#[test]
#[ignore]
fn card_tilts() {
    let Some(out) = std::env::var_os("PANORAM_STYLES_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let q = Signals::default();
    let line = "I'll use your Travel card, Visa ending in 4242.";
    // A first frame (all of it), then a frame each 60th of a second as the card turns.
    let time = |bar: &mut Bar| {
        let (x0, y0, w, h) = bar.frame_rect().unwrap();
        let (w, h) = (w as usize, h as usize);
        let mut buf = vec![0u8; w * h * 4];
        let at = std::time::Instant::now();
        bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
        let first = at.elapsed().as_secs_f64() * 1000.0;
        let n = 60;
        let at = std::time::Instant::now();
        for i in 0..n {
            bar.card_age(3.0 + i as f32 / 60.0);
            buf.fill(0);
            bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
        }
        (first, at.elapsed().as_secs_f64() * 1000.0 / n as f64, w, h)
    };
    for dpi in [1.0, 2.0] {
        let mut plain = Bar::new(dpi, AREA);
        run(&mut plain, 0.6, TALK, false, &Shown::default(), q);
        run(&mut plain, 3.0, QUIET, false, &message(1, line, Tone::Normal), q);
        let (ms, _, w, h) = time(&mut plain);
        println!("{dpi}x without the card: {ms:.2} ms a frame ({w} x {h})");
        let w = crate::wallet::tests::sample();
        crate::widgets::wallet_card::offer(w.face(&w.cards[0], &serde_json::json!({ "cards": { "pm_aaaaaaaa": { "nickname": "Travel" } } })).unwrap());
        let mut bar = Bar::new(dpi, AREA);
        run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
        run(&mut bar, 3.0, QUIET, false, &message(1, line, Tone::Normal), q);
        let (first, ms, w, h) = time(&mut bar);
        println!("{dpi}x with the card: {first:.2} ms the first frame, then {ms:.2} ms a frame as it turns ({w} x {h})");
        for (i, s) in [0.1f32, 0.3, 0.6, 1.0, 2.5, 4.0, 5.5, 7.0, 8.5, 10.0].iter().enumerate() {
            bar.card_age(*s);
            picture(&mut bar).save(out.join(format!("card-{i:02}@{dpi}x.png"))).unwrap();
        }
        // A turn and a half, 20 frames a second, for an animation.
        if dpi == 1.0 {
            for i in 0..300 {
                bar.card_age(i as f32 / 20.0);
                picture(&mut bar).save(out.join(format!("seq-{i:03}.png"))).unwrap();
            }
        }
    }
}

/// While only the payment card turns, the bubble redraws just the card's pixels over the last
/// frame: that has to look exactly like drawing it all, and come 20 times a second.
#[test]
fn card_turning_redraws_only_the_card() {
    let q = Signals::default();
    let w = crate::wallet::tests::sample();
    crate::widgets::wallet_card::offer(w.face(&w.cards[0], &serde_json::Value::Null).unwrap());
    let mut bar = Bar::new(1.0, AREA);
    run(&mut bar, 0.6, TALK, false, &Shown::default(), q);
    run(&mut bar, 3.0, QUIET, false, &message(1, "I'll use your Visa ending in 4242.", Tone::Normal), q);
    assert!(bar.animating());
    assert_eq!(bar.frame_gap(std::time::Duration::from_millis(16)), std::time::Duration::from_millis(50));
    let (x0, y0, w, h) = bar.frame_rect().unwrap();
    let (w, h) = (w as usize, h as usize);
    let draw = |bar: &Bar| {
        let mut buf = vec![0u8; w * h * 4];
        bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
        buf
    };
    bar.card_age(3.0);
    draw(&bar);
    for at in [3.4, 5.0, 8.0] {
        bar.card_age(at);
        let part = draw(&bar);
        bar.forget_last();
        let whole = draw(&bar);
        let off = part.iter().zip(&whole).filter(|(a, b)| a != b).count();
        assert_eq!(off, 0, "{at}s: {off} bytes differ");
    }
}

//! The fast player: Panoram's own reflexes for real-time games. The AI is the coach: it looks
//! about once a second and gives standing orders (which things on screen to follow, which keys
//! to hold or press when, where to aim) plus predictions of what will happen next. This player
//! carries the orders out on this computer, many times a second with no AI calls, so it reacts
//! in milliseconds and keeps playing while the AI thinks.
//!
//! Objects are found by color: a color the AI names, or the color at a point it picks. Each one
//! is tracked frame to frame with its speed, so rules can act on where it will be (`lead`)
//! instead of where it was, and the AI's predictions are checked against what really happened.

use crate::hands::parse_combo;
use crate::screen;
use anyhow::{anyhow, bail, Result};
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse};
use image::{GenericImageView, Rgba, RgbaImage};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// [x0, y0, x1, y1] in screenshot (model) pixels.
type Rect = [f64; 4];

/// Fastest frame rate the player aims for. Capture speed usually sets the real one.
const FRAME: Duration = Duration::from_millis(8);
/// Sampled pixels per object search, at most: keeps a frame to a few milliseconds.
const MAX_SAMPLES: f64 = 160_000.0;
/// Frames kept for the coach, and how far apart.
const KEEP_FRAMES: usize = 8;
const FRAME_EVERY: Duration = Duration::from_millis(150);
/// A key press is held this long, so games that check keys once per frame see it.
const TAP: Duration = Duration::from_millis(35);
/// An object missing this long counts as lost (shorter gaps are flicker).
const LOST_AFTER: f64 = 0.3;
/// A pixel counts as changed when a colour channel moves by more than this, which skips
/// dithering and video noise.
const PIXEL_MOVED: u8 = 30;
/// What the screen capture itself adds between two captures of an unchanged screen, per colour
/// channel. Measured (`capture_noise`, Windows, Dec 23, 2026): 0 in 33 of 40 pairs 150 ms apart,
/// the other 7 being real changes on screen. Captures are exact copies, so the purchase guard
/// treats any change above this as real; a faint prompt edge counts too.
const CAPTURE_NOISE: u8 = 0;
/// Pixels compared per region, at most, so a comparison stays well under a millisecond.
const DIFF_SAMPLES: f64 = 20_000.0;

#[derive(Clone, Debug)]
enum Find {
    Color([u8; 3]),
    At([f64; 2]),
}

#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Largest,
    Lowest,
    Highest,
    Leftmost,
    Rightmost,
    Nearest(String),
}

#[derive(Clone, Debug)]
struct ObjSpec {
    name: String,
    find: Find,
    tol: u8,
    region: Option<Rect>,
    pick: Pick,
    /// Smallest blob that counts, in screenshot pixels across.
    min_size: f64,
}

#[derive(Clone, Copy, Debug)]
enum Side {
    Left,
    Right,
    Above,
    Below,
}

#[derive(Clone, Debug)]
enum Ref {
    Obj(String),
    Coord(f64),
}

#[derive(Clone, Debug)]
enum Cond {
    Seen(String, bool),
    In(String, Rect),
    Side { a: String, side: Side, b: Ref, by: f64 },
    Near { a: String, b: Ref, within: f64 },
    Changed(Rect),
}

#[derive(Clone, Debug)]
enum Act {
    Hold(Vec<Key>),
    Press { keys: Vec<Key>, every: f64 },
    Aim { obj: String, offset: [f64; 2], click: bool, every: f64 },
}

#[derive(Clone, Debug)]
struct Rule {
    label: String,
    when: Vec<Cond>,
    act: Act,
    /// Judge the conditions on where things will be this many seconds ahead.
    lead: f64,
}

#[derive(Clone, Debug)]
struct Expect {
    obj: String,
    after: f64,
    at: Option<[f64; 2]>,
    within: f64,
    area: Option<Rect>,
    seen: Option<bool>,
    says: String,
}

/// The coach's standing orders.
#[derive(Clone, Debug)]
pub struct Orders {
    area: Rect,
    objects: Vec<ObjSpec>,
    rules: Vec<Rule>,
    expect: Vec<Expect>,
    check_in: f64,
    /// Mouse-look games read relative mouse movement: aim moves the view by the distance from
    /// the area's center to the target, times this gain.
    relative_gain: Option<f64>,
    paused: bool,
    /// The orders as the AI wrote them, to hand to a fresh session.
    pub raw: Value,
}

fn rect(v: &Value) -> Option<Rect> {
    let a = v.as_array()?;
    if a.len() != 4 {
        return None;
    }
    let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
    (n.len() == 4).then(|| [n[0].min(n[2]), n[1].min(n[3]), n[0].max(n[2]), n[1].max(n[3])])
}

fn point(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
}

fn reference(v: &Value) -> Option<Ref> {
    if let Some(n) = v.as_f64() {
        return Some(Ref::Coord(n));
    }
    let s = v.as_str()?.trim();
    Some(match s.parse::<f64>() {
        Ok(n) => Ref::Coord(n),
        Err(_) => Ref::Obj(s.to_string()),
    })
}

impl Orders {
    pub fn parse(v: &Value, screen_w: f64, screen_h: f64) -> Result<Orders> {
        let paused = v["pause"].as_bool().unwrap_or(false);
        let area = rect(&v["area"]).unwrap_or([0.0, 0.0, screen_w, screen_h]);
        let area = [area[0].max(0.0), area[1].max(0.0), area[2].min(screen_w), area[3].min(screen_h)];
        if area[2] - area[0] < 8.0 || area[3] - area[1] < 8.0 {
            bail!("play: the area is too small");
        }
        let mut objects = vec![];
        for o in v["objects"].as_array().into_iter().flatten() {
            let name = o["name"].as_str().unwrap_or("").trim().to_string();
            if name.is_empty() {
                bail!("play: every object needs a name");
            }
            let find = if let Some(c) = o["color"].as_array().filter(|c| c.len() == 3) {
                let c: Vec<u8> = c.iter().map(|x| x.as_f64().unwrap_or(0.0).clamp(0.0, 255.0) as u8).collect();
                Find::Color([c[0], c[1], c[2]])
            } else if let Some(p) = point(&o["at"]) {
                Find::At(p)
            } else {
                bail!("play: object `{name}` needs a color [r, g, b] or a point `at` [x, y] on it");
            };
            let pick = match o["pick"].as_str().unwrap_or("largest") {
                "lowest" => Pick::Lowest,
                "highest" => Pick::Highest,
                "leftmost" => Pick::Leftmost,
                "rightmost" => Pick::Rightmost,
                s if s.starts_with("nearest:") => Pick::Nearest(s["nearest:".len()..].trim().to_string()),
                _ => Pick::Largest,
            };
            objects.push(ObjSpec {
                name,
                find,
                tol: o["tolerance"].as_f64().unwrap_or(30.0).clamp(0.0, 255.0) as u8,
                region: rect(&o["region"]),
                pick,
                min_size: o["min_size"].as_f64().unwrap_or(3.0).max(1.0),
            });
        }
        let known = |n: &str| objects.iter().any(|o| o.name == n);
        let mut rules = vec![];
        for (i, r) in v["rules"].as_array().into_iter().flatten().enumerate() {
            let label = r["label"].as_str().map(str::to_string).unwrap_or_else(|| format!("rule {}", i + 1));
            let mut when = vec![];
            for c in r["when"].as_array().into_iter().flatten() {
                when.push(parse_cond(c).ok_or_else(|| anyhow!("play: {label}: can't read condition {c}"))?);
            }
            for c in &when {
                let names: Vec<&str> = match c {
                    Cond::Seen(a, _) | Cond::In(a, _) => vec![a],
                    Cond::Side { a, b, .. } | Cond::Near { a, b, .. } => match b {
                        Ref::Obj(b) => vec![a, b],
                        Ref::Coord(_) => vec![a],
                    },
                    Cond::Changed(_) => vec![],
                };
                if let Some(n) = names.into_iter().find(|n| !known(n)) {
                    bail!("play: {label} uses `{n}`, which isn't in objects");
                }
            }
            let keys = |field: &str| -> Result<Vec<Key>> {
                let combo = parse_combo(r[field].as_str().unwrap_or(""))?;
                // Keys that close, quit or minimize act on the window, not the game: the player
                // presses too fast to ask, so it never presses them (screen_guard.rs asks).
                if let Some(w) = crate::screen_guard::window_shortcut(&combo, cfg!(target_os = "macos")) {
                    bail!("play: {label} would {}; the player only presses game keys", w.doing());
                }
                Ok(combo)
            };
            let act = if r["hold"].is_string() {
                Act::Hold(keys("hold")?)
            } else if r["press"].is_string() {
                Act::Press { keys: keys("press")?, every: r["every"].as_f64().unwrap_or(0.25).max(0.0) }
            } else if let Some(obj) = r["aim"].as_str() {
                if !known(obj) {
                    bail!("play: {label} aims at `{obj}`, which isn't in objects");
                }
                Act::Aim {
                    obj: obj.to_string(),
                    offset: point(&r["offset"]).unwrap_or([0.0, 0.0]),
                    click: r["click"].as_bool().unwrap_or(false),
                    every: r["every"].as_f64().unwrap_or(0.2).max(0.0),
                }
            } else {
                bail!("play: {label} needs hold, press or aim");
            };
            rules.push(Rule { label, when, act, lead: r["lead"].as_f64().unwrap_or(0.0).clamp(0.0, 3.0) });
        }
        let mut expect = vec![];
        for e in v["expect"].as_array().into_iter().flatten() {
            let obj = e["object"].as_str().unwrap_or("").to_string();
            if !known(&obj) {
                bail!("play: a prediction is about `{obj}`, which isn't in objects");
            }
            expect.push(Expect {
                obj,
                after: e["after"].as_f64().unwrap_or(1.0).clamp(0.05, 30.0),
                at: point(&e["at"]),
                within: e["within"].as_f64().unwrap_or(40.0).max(1.0),
                area: rect(&e["in"]),
                seen: e["seen"].as_bool(),
                says: e["says"].as_str().unwrap_or("").to_string(),
            });
        }
        let relative_gain = (v["mouse"].as_str() == Some("relative")).then(|| v["mouse_gain"].as_f64().unwrap_or(0.5).clamp(0.01, 5.0));
        Ok(Orders {
            area,
            objects,
            rules,
            expect,
            check_in: v["check_in_seconds"].as_f64().unwrap_or(1.0).clamp(0.2, 10.0),
            relative_gain,
            paused,
            raw: v.clone(),
        })
    }

    pub fn describe(&self) -> String {
        if self.paused {
            return "paused".into();
        }
        let names: Vec<&str> = self.objects.iter().map(|o| o.name.as_str()).collect();
        format!(
            "following {}; {} rule{}; {} prediction{}",
            if names.is_empty() { "nothing".to_string() } else { names.join(", ") },
            self.rules.len(),
            if self.rules.len() == 1 { "" } else { "s" },
            self.expect.len(),
            if self.expect.len() == 1 { "" } else { "s" },
        )
    }
}

fn parse_cond(c: &Value) -> Option<Cond> {
    if let Some(n) = c["seen"].as_str() {
        return Some(Cond::Seen(n.into(), true));
    }
    if let Some(n) = c["missing"].as_str() {
        return Some(Cond::Seen(n.into(), false));
    }
    if let Some(r) = rect(&c["changed"]) {
        return Some(Cond::Changed(r));
    }
    let a = c["object"].as_str()?.to_string();
    if let Some(r) = rect(&c["in"]) {
        return Some(Cond::In(a, r));
    }
    if !c["near"].is_null() {
        return Some(Cond::Near { a, b: reference(&c["near"])?, within: c["within"].as_f64().unwrap_or(40.0) });
    }
    for (key, side) in [("left_of", Side::Left), ("right_of", Side::Right), ("above", Side::Above), ("below", Side::Below)] {
        if !c[key].is_null() {
            return Some(Cond::Side { a, side, b: reference(&c[key])?, by: c["by"].as_f64().unwrap_or(0.0) });
        }
    }
    None
}

/// What the player knows about one object.
#[derive(Clone, Copy, Debug, Default)]
struct Track {
    pos: [f64; 2],
    vel: [f64; 2],
    seen: bool,
    ever: bool,
    last_seen: Option<Instant>,
    /// Seen long enough in a row for the speed to mean something.
    steady: u32,
}

impl Track {
    fn ahead(&self, secs: f64) -> [f64; 2] {
        [self.pos[0] + self.vel[0] * secs, self.pos[1] + self.vel[1] * secs]
    }
    fn lost_for(&self) -> f64 {
        self.last_seen.map(|t| t.elapsed().as_secs_f64()).unwrap_or(f64::INFINITY)
    }
}

/// What the player shares with the coach.
#[derive(Default)]
struct Shared {
    orders: Option<Orders>,
    version: u64,
    set_at: Option<Instant>,
    tracks: HashMap<String, Track>,
    /// Colors found at the points the coach picked.
    sampled: Vec<(String, [u8; 3])>,
    fires: HashMap<String, u32>,
    events: Vec<(Instant, String)>,
    results: Vec<String>,
    /// Something the coach should hear about now (a prediction missed, an object lost).
    urgent: bool,
    frames: VecDeque<(Instant, RgbaImage)>,
    held: Vec<String>,
    fps: f64,
    error: Option<String>,
}

pub struct Report {
    pub text: String,
    pub frames: Vec<String>,
}

pub struct Player {
    inner: Arc<(Mutex<Shared>, Condvar)>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Screenshot pixels per physical screen pixel.
    scale: f64,
    /// The game keeps the card awake: no keep-awake pulses meanwhile.
    _playing: crate::neural::awake::Playing,
}

impl Player {
    /// Start the player thread. `scale` maps physical screen pixels to screenshot pixels.
    pub fn spawn(scale: f64, cancel: Arc<AtomicBool>) -> Player {
        let inner = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (i2, s2) = (inner.clone(), stop.clone());
        // Its first input takes the mouse and keyboard, and its stopping hands them back, once
        // each however many keys it presses (control.rs; its own tests stand in for this, as
        // players in other tests would count there too).
        #[cfg(not(test))]
        crate::control::player_started();
        let thread = std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                if let Err(e) = run(&i2, &s2, &cancel, scale) {
                    if let Ok(mut s) = i2.0.lock() {
                        s.error = Some(format!("{e:#}"));
                        s.urgent = true;
                    }
                    i2.1.notify_all();
                }
            })
            .ok();
        Player { inner, stop, thread, scale, _playing: crate::neural::awake::Playing::start() }
    }

    /// Replace the standing orders. Predictions count from now.
    pub fn set(&self, orders: Orders) {
        if let Ok(mut s) = self.inner.0.lock() {
            s.orders = Some(orders);
            s.version += 1;
            s.set_at = Some(Instant::now());
            s.results.clear();
            s.urgent = false;
        }
    }

    pub fn orders(&self) -> Option<Value> {
        self.inner.0.lock().ok()?.orders.as_ref().map(|o| o.raw.clone())
    }

    /// Wait for the check-in time, or sooner when something needs the coach (a prediction
    /// missed, an object was lost, the player stopped), then report what happened, with the
    /// last few frames of the game area.
    pub fn report(&self, cancel: &AtomicBool) -> Report {
        let (lock, cv) = &*self.inner;
        let Ok(mut s) = lock.lock() else {
            return Report { text: "The player stopped.".into(), frames: vec![] };
        };
        let start = Instant::now();
        let wait = s.orders.as_ref().map(|o| o.check_in).unwrap_or(1.0);
        let longest = s.orders.as_ref().map(|o| o.expect.iter().map(|e| e.after).fold(0.0, f64::max)).unwrap_or(0.0);
        // Give predictions their time, unless something goes wrong first.
        let deadline = start + Duration::from_secs_f64(wait.max(longest + 0.05).min(10.0));
        while !s.urgent && !cancel.load(Ordering::Relaxed) && Instant::now() < deadline && self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            let left = deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(50));
            s = match cv.wait_timeout(s, left) {
                Ok((g, _)) => g,
                Err(e) => {
                    s = e.into_inner().0;
                    break;
                }
            };
        }
        s.urgent = false;
        let now = Instant::now();
        let mut text = String::new();
        if let Some(e) = s.error.take() {
            text.push_str(&format!("The player stopped: {e}. "));
        }
        let Some(orders) = s.orders.clone() else {
            return Report { text: text + "No orders yet.", frames: vec![] };
        };
        let ran = s.set_at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        if orders.paused {
            text.push_str("The player is paused (no keys held). ");
        } else {
            text.push_str(&format!("The player ran your orders for {ran:.1}s at {:.0} frames a second. ", s.fps));
        }
        if !s.sampled.is_empty() {
            let c: Vec<String> = s.sampled.iter().map(|(n, c)| format!("{n} = [{}, {}, {}]", c[0], c[1], c[2])).collect();
            text.push_str(&format!("Colors found at the points you picked: {}. ", c.join(", ")));
        }
        let mut objs = vec![];
        for o in &orders.objects {
            let t = s.tracks.get(&o.name).copied().unwrap_or_default();
            objs.push(if t.seen {
                let moving = if t.vel[0].hypot(t.vel[1]) < 15.0 {
                    "still".to_string()
                } else {
                    format!("moving ({:.0}, {:.0}) px/s", t.vel[0], t.vel[1])
                };
                format!("{} at ({:.0}, {:.0}) {moving}", o.name, t.pos[0], t.pos[1])
            } else if t.ever {
                format!("{}: not seen for {:.1}s, last at ({:.0}, {:.0})", o.name, t.lost_for(), t.pos[0], t.pos[1])
            } else {
                format!("{}: never found (check its color or area)", o.name)
            });
        }
        if !objs.is_empty() {
            text.push_str(&format!("Objects, in screenshot pixels: {}. ", objs.join("; ")));
        }
        text.push_str(&format!("Keys held now: {}. ", if s.held.is_empty() { "none".to_string() } else { s.held.join(", ") }));
        if !s.fires.is_empty() {
            let mut f: Vec<String> = s.fires.iter().map(|(k, n)| format!("{k} {n}x")).collect();
            f.sort();
            text.push_str(&format!("Rules that acted: {}. ", f.join(", ")));
        }
        if !s.results.is_empty() {
            text.push_str(&format!("Your predictions: {}. ", s.results.join("; ")));
        }
        let pending = orders.expect.len().saturating_sub(s.results.len());
        if pending > 0 && !orders.paused {
            text.push_str(&format!("{pending} prediction{} not due yet. ", if pending == 1 { "" } else { "s" }));
        }
        if !s.events.is_empty() {
            let ev: Vec<String> = s.events.iter().map(|(t, e)| format!("{:.1}s ago {e}", now.duration_since(*t).as_secs_f64())).collect();
            text.push_str(&format!("Events: {}. ", ev.join("; ")));
        }
        s.fires.clear();
        s.events.clear();
        // The newest frame and two older ones, about 0.3 s apart, oldest first.
        let mut picked: Vec<(Instant, RgbaImage)> = vec![];
        for back in [0.6, 0.3, 0.0] {
            let want = now - Duration::from_secs_f64(back);
            if let Some(f) = s.frames.iter().min_by_key(|(t, _)| if *t > want { *t - want } else { want - *t }) {
                if !picked.iter().any(|(t, _)| *t == f.0) {
                    picked.push(f.clone());
                }
            }
        }
        drop(s);
        let a = orders.area;
        let ages: Vec<String> = picked.iter().map(|(t, _)| format!("{:.1}s", now.duration_since(*t).as_secs_f64())).collect();
        // The one redaction step (redact.rs) before the coach sees them: password managers and
        // fields that take a secret, where they are now.
        let origin = ((a[0] / self.scale).round() as i32, (a[1] / self.scale).round() as i32);
        let frames: Vec<String> = picked
            .iter_mut()
            .filter_map(|(_, img)| {
                crate::redact::picture_scaled(img, origin, self.scale);
                screen::encode_jpeg(img, 70).ok()
            })
            .collect();
        if !frames.is_empty() {
            text.push_str(&format!(
                "Attached: the game area [{:.0}, {:.0}, {:.0}, {:.0}] as it was {} ago, oldest first, at screenshot scale \
                 (an image's pixel (u, v) is ({:.0} + u, {:.0} + v) on screen).",
                a[0], a[1], a[2], a[3], ages.join(", "), a[0], a[1]
            ));
        }
        Report { text: text.trim().to_string(), frames }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        #[cfg(not(test))]
        crate::control::player_stopped();
    }
}

/// A found blob, in screenshot pixels.
#[derive(Clone, Copy, Debug)]
struct Blob {
    c: [f64; 2],
    bbox: Rect,
    n: usize,
}

/// Color blobs in `img` (whose top-left is `origin` in physical pixels), within `region`
/// (physical, relative to the image). Sampled every `step` pixels.
fn blobs(img: &RgbaImage, color: [u8; 3], tol: u8, region: [u32; 4], step: u32, origin: [f64; 2], scale: f64) -> Vec<Blob> {
    let (x0, y0, x1, y1) = (region[0], region[1], region[2].min(img.width()), region[3].min(img.height()));
    if x1 <= x0 || y1 <= y0 {
        return vec![];
    }
    let (gw, gh) = ((x1 - x0).div_ceil(step) as usize, (y1 - y0).div_ceil(step) as usize);
    let raw = img.as_raw();
    let w = img.width() as usize;
    let mut mask = vec![false; gw * gh];
    for gy in 0..gh {
        let y = y0 as usize + gy * step as usize;
        let row = y * w;
        for gx in 0..gw {
            let x = x0 as usize + gx * step as usize;
            let i = (row + x) * 4;
            let ok = (0..3).all(|c| raw[i + c].abs_diff(color[c]) <= tol);
            mask[gy * gw + gx] = ok;
        }
    }
    let mut out = vec![];
    let mut seen = vec![false; mask.len()];
    let mut stack = vec![];
    for s in 0..mask.len() {
        if !mask[s] || seen[s] {
            continue;
        }
        seen[s] = true;
        stack.push(s);
        let (mut sx, mut sy, mut n) = (0f64, 0f64, 0usize);
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        while let Some(i) = stack.pop() {
            let (gx, gy) = (i % gw, i / gw);
            let (px, py) = ((x0 as usize + gx * step as usize) as f64, (y0 as usize + gy * step as usize) as f64);
            sx += px;
            sy += py;
            n += 1;
            b = [b[0].min(px), b[1].min(py), b[2].max(px), b[3].max(py)];
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (gx as i64 + dx, gy as i64 + dy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < gw && (ny as usize) < gh {
                        let j = ny as usize * gw + nx as usize;
                        if mask[j] && !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
            }
        }
        let m = |x: f64, o: f64| (o + x) * scale;
        out.push(Blob {
            c: [m(sx / n as f64, origin[0]), m(sy / n as f64, origin[1])],
            bbox: [m(b[0], origin[0]), m(b[1], origin[1]), m(b[2] + step as f64, origin[0]), m(b[3] + step as f64, origin[1])],
            n,
        });
    }
    out
}

fn inside(p: [f64; 2], r: &Rect) -> bool {
    p[0] >= r[0] && p[0] <= r[2] && p[1] >= r[1] && p[1] <= r[3]
}

/// Keys and buttons the player holds, so they're all let go when it stops.
struct Input {
    enigo: Enigo,
    held: Vec<Key>,
    /// Taps to let go of, and when.
    taps: Vec<(Instant, Vec<Key>)>,
    ipp: f64,
    /// A purchase prompt is on screen (door::fast_keys_ok, read on the guard thread): no key is
    /// pressed but Escape, which backs out.
    held_back: Arc<AtomicBool>,
}

impl Input {
    fn key(&mut self, k: Key, dir: Direction) {
        // A game's purchase confirmation can be answered by any key the game chooses, so while one
        // is up every press waits, whichever key; letting go is always fine.
        if dir != Direction::Release && k != Key::Escape && self.held_back.load(Ordering::Relaxed) {
            return;
        }
        if k == Key::Escape {
            crate::hotkey::note_self_escape();
        }
        let _sending = crate::actor::sending();
        let _ = self.enigo.key(k, dir);
    }

    /// Make exactly `want` held (besides taps in progress).
    fn hold(&mut self, want: &[Key]) {
        for k in self.held.clone() {
            if !want.contains(&k) {
                self.key(k, Direction::Release);
            }
        }
        for k in want {
            if !self.held.contains(k) {
                self.key(*k, Direction::Press);
            }
        }
        // Keys held, or let go: the bubble's held look (orb.rs).
        match (self.held.is_empty(), want.is_empty()) {
            (true, false) => crate::orb::hand(crate::orb::Hand::Press),
            (false, true) => crate::orb::hand(crate::orb::Hand::Release),
            _ => {}
        }
        self.held = want.to_vec();
    }

    fn tap(&mut self, keys: &[Key]) {
        for k in keys {
            if !self.held.contains(k) {
                self.key(*k, Direction::Press);
            }
        }
        self.taps.push((Instant::now() + TAP, keys.to_vec()));
        crate::orb::hand(crate::orb::Hand::Keys(1));
    }

    fn settle_taps(&mut self) {
        let now = Instant::now();
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.taps).into_iter().partition(|(t, _)| *t <= now);
        self.taps = keep;
        for (_, keys) in done {
            for k in keys.iter().rev() {
                if !self.held.contains(k) {
                    self.key(*k, Direction::Release);
                }
            }
        }
    }

    fn release_all(&mut self) {
        self.hold(&[]);
        for (_, keys) in std::mem::take(&mut self.taps) {
            for k in keys.iter().rev() {
                self.key(*k, Direction::Release);
            }
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Whether `r` ([x0, y0, x1, y1] in pixels) differs between two pictures of the same size: more
/// than `share` of the compared pixels changed (0: any of them), a pixel counting as changed when
/// a colour channel moves by more than `tol`.
fn differs<A, B>(a: &A, b: &B, r: [u32; 4], share: f64, tol: u8) -> bool
where
    A: GenericImageView<Pixel = Rgba<u8>>,
    B: GenericImageView<Pixel = Rgba<u8>>,
{
    let [x0, y0, x1, y1] = r;
    let (mut n, mut hit) = (0u32, 0u32);
    let st = (((x1.saturating_sub(x0) * y1.saturating_sub(y0)) as f64 / DIFF_SAMPLES).sqrt().ceil() as u32).max(1);
    for y in (y0..y1).step_by(st as usize) {
        for x in (x0..x1).step_by(st as usize) {
            n += 1;
            let (p, q) = (a.get_pixel(x, y), b.get_pixel(x, y));
            if (0..3).any(|c| p[c].abs_diff(q[c]) > tol) {
                hit += 1;
            }
        }
    }
    n > 0 && hit as f64 / n as f64 > share
}

/// The player's guard thread, asked to look again whenever what it judges could have changed.
/// Asks that come while a look is running fold into one more look after it.
#[derive(Default)]
struct Guard {
    state: Mutex<GuardState>,
    wake: Condvar,
}

#[derive(Default)]
struct GuardState {
    asked: bool,
    stopped: bool,
}

impl Guard {
    fn ask(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.asked = true;
            self.wake.notify_one();
        }
    }

    fn stop(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.stopped = true;
            self.wake.notify_one();
        }
    }

    /// Runs `look` once per ask (asks made during a look count as one), until stopped.
    fn serve(&self, mut look: impl FnMut()) {
        loop {
            {
                let Ok(mut s) = self.state.lock() else { return };
                while !s.asked && !s.stopped {
                    s = match self.wake.wait(s) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                }
                if s.stopped {
                    return;
                }
                s.asked = false;
            }
            look();
        }
    }
}

/// What the guard last looked at, as the game loop sees it: the window in front and the middle
/// of the picture (the half of its width and height that fast_keys_ok reads).
#[derive(Default)]
struct Seen {
    front: Option<String>,
    middle: Option<RgbaImage>,
}

impl Seen {
    /// Whether the window in front changed since the last call.
    fn front_moved(&mut self, key: String) -> bool {
        if self.front.as_ref() == Some(&key) {
            return false;
        }
        self.front = Some(key);
        true
    }

    /// Whether the middle of `frame` changed at all since the last time it did. A still screen
    /// captures the same pixels every time, so any change is real; a small prompt counts too.
    fn middle_moved(&mut self, frame: &RgbaImage) -> bool {
        let (w, h) = (frame.width(), frame.height());
        let mid = image::imageops::crop_imm(frame, w / 4, h / 4, w - w / 2, h - h / 2);
        let moved = match &self.middle {
            Some(m) if m.dimensions() == mid.dimensions() => differs(m, &*mid, [0, 0, m.width(), m.height()], 0.0, CAPTURE_NOISE),
            _ => true,
        };
        if moved {
            self.middle = Some(mid.to_image());
        }
        moved
    }
}

/// The guard's reads can run back to back while a game's middle keeps moving. At the lowest
/// priority they use only processor time the game and Panoram's voice leave free, so the guard
/// never slows the game; a busy processor delays a check instead of the game.
fn lowest_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
    #[cfg(target_os = "linux")]
    unsafe {
        // On Linux a nice value set by thread id applies to that thread only.
        libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 19);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

fn run(inner: &Arc<(Mutex<Shared>, Condvar)>, stop: &AtomicBool, cancel: &AtomicBool, scale: f64) -> Result<()> {
    if !crate::input_gate::allowed() {
        return Err(anyhow!("the keyboard and mouse aren't used under tests"));
    }
    let monitor = screen::primary_monitor()?;
    let (mw, mh) = (monitor.width().map_err(|e| anyhow!("{e}"))?, monitor.height().map_err(|e| anyhow!("{e}"))?);
    let mut input = Input {
        enigo: Enigo::new(&crate::actor::enigo_settings()).map_err(|e| anyhow!("input init: {e}"))?,
        held: vec![],
        taps: vec![],
        ipp: screen::input_per_pixel(),
        held_back: Arc::new(AtomicBool::new(false)),
    };
    let mut version = 0;
    let mut orders: Option<Orders> = None;
    let mut tracks: HashMap<String, Track> = HashMap::new();
    let mut last_fire: HashMap<usize, Instant> = HashMap::new();
    let mut prev: Option<RgbaImage> = None;
    let mut last_frame_kept = Instant::now() - FRAME_EVERY;
    let mut fps = 0.0;
    let mut set_at = Instant::now();
    let mut judged: Vec<bool> = vec![];
    let mut last = Instant::now();
    // The fast player presses keys and clicks many times a second, too fast to ask about each one
    // (door.rs). So it holds still whenever the window in front is a checkout, payment, mail or
    // chat window, and presses no key while the game shows a purchase prompt
    // (door::fast_keys_ok), both checked on a thread of its own so the loop only reads a flag.
    // The guard looks again only when something it judges could have changed: the window in
    // front (its handle and title) or the middle of the picture, where fast_keys_ok reads.
    // Both are compared on every frame the loop already captures, which on Windows costs about
    // 1 µs for the window and 26 to 36 µs for the middle, at 720p to 1440p
    // (tests::guard_cost). A still screen costs no reads at all, where a read every half second
    // (92 to 148 ms each) took about a quarter of a core. A prompt that appears is noticed on
    // the next frame and its keys held back as soon as one read ends (1.4 ms besides the read,
    // tests::a_purchase_prompt_is_checked_at_once); one that lands during a read waits for that
    // read too. While the middle keeps moving, reads run back to back, one at a time.
    let blocked = Arc::new(AtomicBool::new(false));
    let guard = Arc::new(Guard::default());
    {
        let (blocked, guard, held_back) = (blocked.clone(), guard.clone(), input.held_back.clone());
        let _ = std::thread::Builder::new().name("player-guard".into()).spawn(move || {
            lowest_priority();
            guard.serve(|| {
                blocked.store(crate::screen_guard::player_blocked(&crate::desktop::front_window()).is_some(), Ordering::Relaxed);
                held_back.store(!crate::door::fast_keys_ok(), Ordering::Relaxed);
            })
        });
    }
    struct StopGuard(Arc<Guard>);
    impl Drop for StopGuard {
        fn drop(&mut self) {
            self.0.stop();
        }
    }
    let _stop_guard = StopGuard(guard.clone());
    let mut seen = Seen::default();

    while !stop.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        if seen.front_moved(crate::stop_signs::front_key()) {
            guard.ask();
        }
        if blocked.load(Ordering::Relaxed) {
            input.release_all();
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        // New orders?
        {
            let mut s = inner.0.lock().map_err(|_| anyhow!("player state poisoned"))?;
            if s.version != version {
                version = s.version;
                orders = s.orders.clone();
                set_at = s.set_at.unwrap_or(t0);
                judged = vec![false; orders.as_ref().map(|o| o.expect.len()).unwrap_or(0)];
                last_fire.clear();
                prev = None;
                s.sampled.clear();
            }
        }
        let Some(ord) = orders.as_mut() else {
            input.release_all();
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        if ord.paused {
            input.release_all();
            if let Ok(mut s) = inner.0.lock() {
                s.held.clear();
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        // Capture the game area.
        let to_phys = |v: f64| (v / scale).round().max(0.0) as u32;
        let (px0, py0) = (to_phys(ord.area[0]).min(mw - 1), to_phys(ord.area[1]).min(mh - 1));
        let (px1, py1) = (to_phys(ord.area[2]).clamp(px0 + 1, mw), to_phys(ord.area[3]).clamp(py0 + 1, mh));
        let img = monitor
            .capture_region(px0, py0, px1 - px0, py1 - py0)
            .map_err(|e| anyhow!("screen capture failed: {e}"))?;
        if seen.middle_moved(&img) {
            guard.ask();
        }
        let origin = [px0 as f64, py0 as f64];
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f64().max(0.001);
        last = now;
        fps = if fps == 0.0 { 1.0 / dt } else { fps * 0.9 + 0.1 / dt };

        // Colors at the points the coach picked: median of a small patch.
        let mut newly_sampled = vec![];
        for o in ord.objects.iter_mut() {
            if let Find::At(p) = o.find {
                let (cx, cy) = (to_phys(p[0]).saturating_sub(px0), to_phys(p[1]).saturating_sub(py0));
                let mut ch: [Vec<u8>; 3] = [vec![], vec![], vec![]];
                for y in cy.saturating_sub(2)..(cy + 3).min(img.height()) {
                    for x in cx.saturating_sub(2)..(cx + 3).min(img.width()) {
                        let px = img.get_pixel(x, y);
                        for c in 0..3 {
                            ch[c].push(px[c]);
                        }
                    }
                }
                let med = |v: &mut Vec<u8>| {
                    v.sort_unstable();
                    v.get(v.len() / 2).copied().unwrap_or(0)
                };
                let c = [med(&mut ch[0]), med(&mut ch[1]), med(&mut ch[2])];
                o.find = Find::Color(c);
                newly_sampled.push((o.name.clone(), c));
            }
        }

        // Find and track every object.
        let area_px = ((px1 - px0) * (py1 - py0)) as f64;
        let step = ((area_px / MAX_SAMPLES).sqrt().ceil() as u32).max(1);
        let mut events = vec![];
        let mut urgent = false;
        let names: Vec<String> = ord.objects.iter().map(|o| o.name.clone()).collect();
        for o in &ord.objects {
            let Find::Color(color) = o.find else { continue };
            let region = match o.region {
                Some(r) => [to_phys(r[0]).saturating_sub(px0), to_phys(r[1]).saturating_sub(py0), to_phys(r[2]).saturating_sub(px0), to_phys(r[3]).saturating_sub(py0)],
                None => [0, 0, img.width(), img.height()],
            };
            let min_n = ((o.min_size / scale / step as f64).powi(2) * 0.5).max(1.0) as usize;
            let found: Vec<Blob> = blobs(&img, color, o.tol, region, step, origin, scale).into_iter().filter(|b| b.n >= min_n).collect();
            let prev_t = tracks.get(&o.name).copied().unwrap_or_default();
            let chosen = match &o.pick {
                Pick::Largest => found.iter().max_by_key(|b| b.n),
                Pick::Lowest => found.iter().max_by(|a, b| a.bbox[3].total_cmp(&b.bbox[3])),
                Pick::Highest => found.iter().min_by(|a, b| a.bbox[1].total_cmp(&b.bbox[1])),
                Pick::Leftmost => found.iter().min_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0])),
                Pick::Rightmost => found.iter().max_by(|a, b| a.bbox[2].total_cmp(&b.bbox[2])),
                Pick::Nearest(other) => {
                    let to = tracks.get(other).map(|t| t.pos).unwrap_or(prev_t.pos);
                    found.iter().min_by(|a, b| (a.c[0] - to[0]).hypot(a.c[1] - to[1]).total_cmp(&(b.c[0] - to[0]).hypot(b.c[1] - to[1])))
                }
            }
            .copied();
            let mut t = prev_t;
            match chosen {
                Some(b) => {
                    if t.seen {
                        let v = [(b.c[0] - t.pos[0]) / dt, (b.c[1] - t.pos[1]) / dt];
                        // A jump far beyond any sensible speed is a different object: restart.
                        if v[0].hypot(v[1]) > 20_000.0 {
                            t.vel = [0.0, 0.0];
                            t.steady = 0;
                        } else {
                            let k = if t.steady < 2 { 1.0 } else { 0.35 };
                            t.vel = [t.vel[0] + k * (v[0] - t.vel[0]), t.vel[1] + k * (v[1] - t.vel[1])];
                            t.steady += 1;
                        }
                    } else {
                        t.vel = [0.0, 0.0];
                        t.steady = 0;
                        if t.ever && t.lost_for() > LOST_AFTER {
                            events.push(format!("{} came back", o.name));
                        }
                    }
                    t.pos = b.c;
                    t.seen = true;
                    t.ever = true;
                    t.last_seen = Some(now);
                }
                None => {
                    if t.seen && t.lost_for() > LOST_AFTER {
                        t.seen = false;
                        events.push(format!("{} disappeared", o.name));
                        urgent = true;
                    } else if t.seen {
                        // Brief gap: keep it where its speed says it is.
                        t.pos = [t.pos[0] + t.vel[0] * dt, t.pos[1] + t.vel[1] * dt];
                    }
                }
            }
            tracks.insert(o.name.clone(), t);
        }

        // Rules.
        let get = |n: &str, lead: f64| tracks.get(n).filter(|t| t.seen).map(|t| t.ahead(lead));
        let changed = |r: &Rect| -> bool {
            let Some(p) = &prev else { return false };
            if p.dimensions() != img.dimensions() {
                return false;
            }
            let (x0, y0) = (to_phys(r[0]).saturating_sub(px0), to_phys(r[1]).saturating_sub(py0));
            let (x1, y1) = (to_phys(r[2]).saturating_sub(px0).min(img.width()), to_phys(r[3]).saturating_sub(py0).min(img.height()));
            differs(p, &img, [x0, y0, x1, y1], 0.02, PIXEL_MOVED)
        };
        let holds = |c: &Cond, lead: f64| -> bool {
            match c {
                Cond::Seen(a, want) => tracks.get(a).is_some_and(|t| t.seen) == *want,
                Cond::In(a, r) => get(a, lead).is_some_and(|p| inside(p, r)),
                Cond::Side { a, side, b, by } => {
                    let Some(pa) = get(a, lead) else { return false };
                    let pb = match b {
                        Ref::Obj(n) => match get(n, lead) {
                            Some(p) => p,
                            None => return false,
                        },
                        Ref::Coord(v) => [*v, *v],
                    };
                    match side {
                        Side::Left => pa[0] < pb[0] - by,
                        Side::Right => pa[0] > pb[0] + by,
                        Side::Above => pa[1] < pb[1] - by,
                        Side::Below => pa[1] > pb[1] + by,
                    }
                }
                Cond::Near { a, b, within } => {
                    let (Some(pa), Ref::Obj(n)) = (get(a, lead), b) else { return false };
                    get(n, lead).is_some_and(|pb| (pa[0] - pb[0]).hypot(pa[1] - pb[1]) <= *within)
                }
                Cond::Changed(r) => changed(r),
            }
        };
        let mut want_held: Vec<Key> = vec![];
        let mut fired = vec![];
        let area_center = [(ord.area[0] + ord.area[2]) / 2.0, (ord.area[1] + ord.area[3]) / 2.0];
        for (i, r) in ord.rules.iter().enumerate() {
            if !r.when.iter().all(|c| holds(c, r.lead)) {
                continue;
            }
            let due = |every: f64| last_fire.get(&i).is_none_or(|t| now.duration_since(*t).as_secs_f64() >= every);
            match &r.act {
                Act::Hold(keys) => {
                    for k in keys {
                        if !want_held.contains(k) {
                            want_held.push(*k);
                        }
                    }
                    if last_fire.insert(i, now).is_none() {
                        fired.push(r.label.clone());
                    }
                }
                Act::Press { keys, every } => {
                    if due(*every) {
                        input.tap(keys);
                        last_fire.insert(i, now);
                        fired.push(r.label.clone());
                    }
                }
                Act::Aim { obj, offset, click, every } => {
                    let Some(p) = get(obj, r.lead) else { continue };
                    let target = [p[0] + offset[0], p[1] + offset[1]];
                    let k = input.ipp / scale;
                    match ord.relative_gain {
                        Some(g) => {
                            let (dx, dy) = ((target[0] - area_center[0]) * k * g, (target[1] - area_center[1]) * k * g);
                            { let _sending = crate::actor::sending(); let _ = input.enigo.move_mouse(dx.round() as i32, dy.round() as i32, Coordinate::Rel); }
                        }
                        None => {
                            { let _sending = crate::actor::sending(); let _ = input.enigo.move_mouse((target[0] * k).round() as i32, (target[1] * k).round() as i32, Coordinate::Abs); }
                            crate::orb::hand(crate::orb::Hand::Pointer { x: (target[0] / scale) as f32, y: (target[1] / scale) as f32 });
                        }
                    }
                    // Not on a shop's Buy button or anything else that needs a request
                    // (screen_guard.rs): the player can't ask, so it skips that click.
                    if *click && due(*every) && input.enigo.location().ok().is_none_or(crate::door::fast_press_ok) {
                        { let _sending = crate::actor::sending(); let _ = input.enigo.button(Button::Left, Direction::Click); }
                        crate::orb::hand(crate::orb::Hand::Click { count: 1, right: false });
                        last_fire.insert(i, now);
                        fired.push(r.label.clone());
                    }
                }
            }
        }
        // A hold rule that stopped applying can fire again later.
        for (i, r) in ord.rules.iter().enumerate() {
            if matches!(r.act, Act::Hold(_)) && !r.when.iter().all(|c| holds(c, r.lead)) {
                last_fire.remove(&i);
            }
        }
        input.hold(&want_held);
        input.settle_taps();

        // Check the coach's predictions that are due.
        let since = now.duration_since(set_at).as_secs_f64();
        let mut results = vec![];
        for (i, e) in ord.expect.iter().enumerate() {
            if judged.get(i).copied().unwrap_or(true) || since < e.after {
                continue;
            }
            judged[i] = true;
            let t = tracks.get(&e.obj).copied().unwrap_or_default();
            let what = if e.says.is_empty() { String::new() } else { format!(" ({})", e.says) };
            let (hit, detail) = if let Some(want) = e.seen {
                (t.seen == want, format!("{} {}", e.obj, if t.seen { "was there" } else { "was gone" }))
            } else if !t.seen {
                (false, format!("{} wasn't seen", e.obj))
            } else if let Some(r) = e.area {
                (inside(t.pos, &r), format!("{} was at ({:.0}, {:.0})", e.obj, t.pos[0], t.pos[1]))
            } else if let Some(p) = e.at {
                let off = (t.pos[0] - p[0]).hypot(t.pos[1] - p[1]);
                (off <= e.within, format!("{} was at ({:.0}, {:.0}), {off:.0} px from ({:.0}, {:.0})", e.obj, t.pos[0], t.pos[1], p[0], p[1]))
            } else {
                (true, format!("{} was at ({:.0}, {:.0})", e.obj, t.pos[0], t.pos[1]))
            };
            if !hit {
                urgent = true;
            }
            results.push(format!("after {:.1}s{what}: {} — {detail}", e.after, if hit { "right" } else { "WRONG" }));
        }

        // Keep a frame now and then for the coach, at screenshot scale.
        let keep = now.duration_since(last_frame_kept) >= FRAME_EVERY;
        let small = keep.then(|| {
            let (w, h) = (((img.width() as f64) * scale).round().max(1.0) as u32, ((img.height() as f64) * scale).round().max(1.0) as u32);
            if (scale - 1.0).abs() < 0.01 {
                img.clone()
            } else {
                image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
            }
        });
        if keep {
            last_frame_kept = now;
        }
        prev = Some(img);

        {
            let mut s = inner.0.lock().map_err(|_| anyhow!("player state poisoned"))?;
            if s.version == version {
                s.tracks = tracks.clone();
                s.sampled.extend(newly_sampled);
                for f in fired {
                    *s.fires.entry(f).or_insert(0) += 1;
                }
                for e in events {
                    s.events.push((now, e));
                }
                s.results.extend(results);
                s.urgent |= urgent;
                s.held = want_held.iter().map(crate::hands::key_label).collect();
                s.fps = fps;
                if let Some(f) = small {
                    s.frames.push_back((now, f));
                    while s.frames.len() > KEEP_FRAMES {
                        s.frames.pop_front();
                    }
                }
            }
        }
        if urgent {
            inner.1.notify_all();
        }
        let _ = &names;
        let spent = t0.elapsed();
        if spent < FRAME {
            std::thread::sleep(FRAME - spent);
        }
    }
    input.release_all();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A game's picture: a pattern everywhere, so a comparison has real pixels to look at.
    fn game(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x + y) % 256) as u8, 255]))
    }

    /// The same picture with a purchase prompt drawn in its middle: a dark box with light lines
    /// of text, `w` by `h` pixels.
    fn with_prompt(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
        let mut out = img.clone();
        let (x0, y0) = ((img.width() - w) / 2, (img.height() - h) / 2);
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let text = (y - y0) % 12 < 4 && (x - x0) % 9 < 6;
                out.put_pixel(x, y, if text { Rgba([240, 240, 240, 255]) } else { Rgba([20, 20, 30, 255]) });
            }
        }
        out
    }

    /// A guard thread whose look reads a made-up screen's words, as fast_keys_ok reads the real
    /// one: holds keys back while they're a purchase prompt, and counts its looks.
    fn fake_guard(words: Arc<Mutex<String>>) -> (Arc<Guard>, Arc<AtomicBool>, Arc<std::sync::atomic::AtomicUsize>, std::thread::JoinHandle<()>) {
        let guard = Arc::new(Guard::default());
        let held_back = Arc::new(AtomicBool::new(false));
        let looks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (g, hb, n) = (guard.clone(), held_back.clone(), looks.clone());
        let t = std::thread::spawn(move || {
            g.serve(|| {
                hb.store(crate::screen_guard::purchase_prompt(&words.lock().unwrap()), Ordering::SeqCst);
                n.fetch_add(1, Ordering::SeqCst);
            })
        });
        (guard, held_back, looks, t)
    }

    #[test]
    fn a_purchase_prompt_is_checked_at_once() {
        let words = Arc::new(Mutex::new("Health 100  Ammo 30".to_string()));
        let (guard, held_back, looks, t) = fake_guard(words.clone());
        let mut seen = Seen::default();
        let frame = game(1280, 720);
        assert!(seen.front_moved("game|Some Game".into()) | seen.middle_moved(&frame), "the first frame is looked at");
        guard.ask();
        let until = Instant::now() + Duration::from_secs(5);
        while looks.load(Ordering::SeqCst) < 1 && Instant::now() < until {
            std::thread::yield_now();
        }
        assert!(!held_back.load(Ordering::SeqCst));

        // The prompt appears: the next frame asks, and the keys are held back as soon as the
        // look ends, with no interval to wait out.
        *words.lock().unwrap() = "Buy 500 gems?\nConfirm".into();
        let prompt = with_prompt(&frame, 240, 60);
        let shown = Instant::now();
        assert!(seen.middle_moved(&prompt));
        guard.ask();
        while !held_back.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::yield_now();
        }
        println!("prompt on screen to keys held back, besides the read itself: {:?}", shown.elapsed());
        assert!(held_back.load(Ordering::SeqCst), "keys held back");
        assert!(!seen.middle_moved(&prompt), "the prompt staying up asks nothing more");
        guard.stop();
        t.join().unwrap();
    }

    #[test]
    fn a_still_screen_is_not_checked() {
        let (guard, _held_back, looks, t) = fake_guard(Arc::new(Mutex::new(String::new())));
        let mut seen = Seen::default();
        let frame = game(1280, 720);
        assert!(seen.front_moved("game|Some Game".into()));
        assert!(seen.middle_moved(&frame));
        guard.ask();
        for _ in 0..500 {
            let same = frame.clone();
            if seen.front_moved("game|Some Game".into()) | seen.middle_moved(&same) {
                guard.ask();
            }
        }
        guard.stop();
        t.join().unwrap();
        assert!(looks.load(Ordering::SeqCst) <= 1, "only the first frame was looked at: {}", looks.load(Ordering::SeqCst));
        // Changes away from the middle (a score in a corner) ask nothing either.
        let mut corner = frame.clone();
        for y in 0..40 {
            for x in 0..120 {
                corner.put_pixel(x, y, Rgba([255, 255, 0, 255]));
            }
        }
        assert!(!seen.middle_moved(&corner));
        // A new window in front does.
        assert!(seen.front_moved("chat|Messages".into()));
    }

    #[test]
    fn asks_during_a_look_make_one_more() {
        let guard = Arc::new(Guard::default());
        let looks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (g, n) = (guard.clone(), looks.clone());
        let t = std::thread::spawn(move || {
            g.serve(|| {
                if n.fetch_add(1, Ordering::SeqCst) == 0 {
                    started_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                }
            })
        });
        guard.ask();
        started_rx.recv().unwrap();
        for _ in 0..10 {
            guard.ask();
        }
        go_tx.send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while looks.load(Ordering::SeqCst) < 2 && Instant::now() < until {
            std::thread::yield_now();
        }
        guard.stop();
        t.join().unwrap();
        assert_eq!(looks.load(Ordering::SeqCst), 2, "ten asks during a look make one more look");
    }

    /// What the guard's watching costs the game loop per frame, on this computer:
    /// `cargo test --profile quick player::tests::guard_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn guard_cost() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440)] {
            let mut seen = Seen::default();
            let frame = game(w, h);
            seen.middle_moved(&frame);
            let same = frame.clone();
            let n = 1000;
            let t = Instant::now();
            for _ in 0..n {
                assert!(!seen.middle_moved(&same));
            }
            println!("{w}x{h}: the middle compared on a still frame in {:?}", t.elapsed() / n);
        }
        let n = 1000;
        let t = Instant::now();
        for _ in 0..n {
            std::hint::black_box(crate::stop_signs::front_key());
        }
        println!("the window in front read in {:?}", t.elapsed() / n);
        let t = Instant::now();
        let ok = crate::door::fast_keys_ok();
        println!("the middle read ({ok}) in {:?}", t.elapsed());
    }

    /// How much two captures of the screen differ when nothing on it changed: the noise the
    /// capture itself adds. Noise would show in every pair, so the smallest pair's largest change
    /// is the capture's noise, even while something on the screen moves now and then.
    /// `cargo test --profile quick player::tests::capture_noise -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn capture_noise() {
        let monitor = screen::primary_monitor().unwrap();
        let grab = || {
            let f = monitor.capture_image().unwrap();
            let (w, h) = (f.width(), f.height());
            image::imageops::crop_imm(&f, w / 4, h / 4, w - w / 2, h - h / 2).to_image()
        };
        let mut prev = grab();
        let mut largest = vec![];
        for _ in 0..40 {
            std::thread::sleep(FRAME_EVERY);
            let next = grab();
            let most = prev.pixels().zip(next.pixels()).map(|(p, q)| (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap()).max().unwrap();
            largest.push(most);
            prev = next;
        }
        largest.sort();
        println!("largest change per pair of captures, sorted: {largest:?}");
        println!("capture noise (smallest pair): {}", largest[0]);
    }

    #[test]
    fn finds_blobs_by_color() {
        let mut img = RgbaImage::from_pixel(400, 300, Rgba([0, 0, 0, 255]));
        for y in 100..120 {
            for x in 50..70 {
                img.put_pixel(x, y, Rgba([250, 40, 40, 255]));
            }
        }
        for y in 200..204 {
            for x in 300..304 {
                img.put_pixel(x, y, Rgba([250, 40, 40, 255]));
            }
        }
        let b = blobs(&img, [255, 40, 40], 20, [0, 0, 400, 300], 1, [100.0, 0.0], 0.5);
        assert_eq!(b.len(), 2);
        let big = b.iter().max_by_key(|b| b.n).unwrap();
        // Centre (59.5, 109.5) in the image, + origin 100 on x, then halved to screenshot scale.
        assert!((big.c[0] - 79.75).abs() < 0.6 && (big.c[1] - 54.75).abs() < 0.6, "{big:?}");
    }

    #[test]
    fn reads_orders() {
        let o = Orders::parse(
            &json!({
                "area": [100, 100, 900, 700],
                "objects": [
                    {"name": "ball", "at": [400, 300]},
                    {"name": "paddle", "color": [200, 200, 200], "region": [100, 600, 900, 700]}
                ],
                "rules": [
                    {"label": "follow left", "when": [{"object": "ball", "left_of": "paddle", "by": 8}], "hold": "left", "lead": 0.2},
                    {"label": "follow right", "when": [{"object": "ball", "right_of": "paddle", "by": 8}], "hold": "right", "lead": 0.2},
                    {"when": [{"missing": "ball"}], "press": "space", "every": 1}
                ],
                "expect": [{"object": "ball", "after": 0.5, "at": [450, 250], "within": 30}],
                "check_in_seconds": 1.5
            }),
            1366.0,
            768.0,
        )
        .unwrap();
        assert_eq!(o.rules.len(), 3);
        assert_eq!(o.expect.len(), 1);
        assert_eq!(o.check_in, 1.5);
        assert_eq!(o.describe(), "following ball, paddle; 3 rules; 1 prediction");
        // Rules about things that aren't tracked are refused, with the reason.
        let bad = Orders::parse(&json!({"rules": [{"when": [{"seen": "ghost"}], "press": "space"}]}), 1366.0, 768.0);
        assert!(bad.unwrap_err().to_string().contains("ghost"));
    }
}

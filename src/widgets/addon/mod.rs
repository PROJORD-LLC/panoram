//! Downloaded widgets (owner, Dec 23, 2026): a widget whose code isn't in the app. It installs the
//! first time it's used, as a connector does, signed by Projord and run in a sandbox, so Panoram
//! stays small and a widget can't reach anything Panoram doesn't hand it.
//!
//! - [`manifest`]: what's trusted. It arrives through Panoram's one update path (updates.rs
//!   `WIDGETS`): Projord's signature over every file's SHA-256, no rollback, minimum Panoram
//!   version, revoked serials and withdrawal; then the manifest's own checks.
//! - [`sandbox`]: how it runs. A WebAssembly interpreter with no WASI. A widget is isolated:
//!   Panoram hands it inputs and reads its outputs, checked against what the manifest declared,
//!   and Panoram decides whether to act on each. It can't call tools, other widgets or anything of
//!   Panoram's. Capped memory and work per frame.
//! - [`AddOn`]: the widget in the bubble. It draws only shapes in the style set's colours and the
//!   one text style, inside its own rect. A crash or a limit hit stops this widget only, and Pano
//!   says so; a widget revoked or withdrawn while it runs is stopped at the next check too.
//!
//! Every widget built in stays native code: it's needed offline, and the list, the Wallet card, the
//! player and the checkout carry money and legal flows that mustn't depend on a download. The
//! progress, timer, maths, weather and flight widgets can be drawn by a signed pack of Panoram's
//! own instead (packed.rs), their built-in code the fallback.
//!
//! Nothing in the app opens one yet: the first downloadable widget (the games) brings the tool the
//! main model calls to open it, and that tool's description comes from the open model (steer).
#![allow(dead_code)]

pub mod manifest;
pub mod sandbox;

use super::{At, Kind, Widget};
use crate::bar_style::{corner_for, look, LINE, TEXT_PX};
use crate::overlay::{layout, over, TextBlock};
use anyhow::{bail, Result};
use manifest::Manifest;
use sandbox::{Declared, Output, Sandbox, Shape};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};


/// What Pano says when a downloaded widget stops by itself.
pub const STOPPED: &str = "That widget stopped working, so I closed it.";

// --- The widget ---------------------------------------------------------------------------------

/// A downloaded widget in the bubble.
pub struct AddOn {
    pub manifest: Manifest,
    sandbox: Option<Sandbox>,
    shapes: Vec<Shape>,
    /// Its own text, laid out once per string.
    texts: HashMap<String, TextBlock>,
    /// Its labels (text, size, dimmed) and formulas, laid out once each at its scale.
    labels: HashMap<(String, u8, bool, u32), TextBlock>,
    inks: HashMap<(String, u32), crate::widgets::maths::layout::Ink>,
    /// Its size, when it sets its own (Panoram's own widgets size to what they show).
    own_size: Option<(f32, f32)>,
    pictures: Vec<Option<Arc<crate::widgets::Picture>>>,
    fitted: HashMap<(u32, usize, usize), crate::widgets::Fitted>,
    /// Its rect's scale: the display's, times how far it was shrunk to fit the room.
    scale: f32,
    /// What the update path had when it started ([`crate::updates::generation`]).
    gen: u64,
    /// Its folder, when it came through the update path: checked again whenever what's in use
    /// changes, so a revoked or withdrawn version stops.
    home: Option<PathBuf>,
    /// Lines for Pano to say (the widget's own, or that it stopped).
    said: Vec<String>,
    /// Its own files' bytes, for the clips Panoram plays when it asks.
    assets: Vec<Arc<Vec<u8>>>,
    /// Where its state is kept between runs.
    saved: PathBuf,
    /// Its game events ("move made"), newest last: data for Panoram, never acted on by itself.
    pub events: Vec<String>,
    /// When it last had a line said, so it can't talk over everything.
    last_said: Option<f32>,
}

/// Game events kept, at most.
const EVENTS_MAX: usize = 20;
/// A widget's lines are said at most this often (seconds).
const SAY_EVERY: f32 = 2.0;

impl AddOn {
    /// Checks a widget's folder and starts it, sized to fit `room`.
    pub fn load(dir: &Path, dpi: f32, room: f32) -> Result<AddOn> {
        let m = manifest::verify(dir, env!("CARGO_PKG_VERSION"))?;
        let module = std::fs::read(dir.join(&m.module.file))?;
        let assets: Vec<Vec<u8>> = m.assets.iter().map(|a| std::fs::read(dir.join(&a.file))).collect::<std::io::Result<_>>()?;
        // Re-checked as read: the files can't change between the check and the start.
        if manifest::sha256_hex(&module) != m.module.sha256.to_lowercase() || m.assets.iter().zip(&assets).any(|(r, b)| manifest::sha256_hex(b) != r.sha256.to_lowercase()) {
            bail!("a file changed while it was being read");
        }
        let pictures = assets.iter().map(|b| crate::widgets::Picture::decode(b)).collect();
        // Kept beside its versions, so a new version finds it: `<root>/<name>/saved.bin`.
        let saved = dir.parent().unwrap_or(dir).join("saved.bin");
        let state = std::fs::read(&saved).ok().filter(|b| b.len() <= sandbox::SAVE_MAX);
        let mut sandbox = Sandbox::new(&module, Declared::of(&m), &assets, state.as_deref())?;
        let [w, _] = m.size;
        let fit = if w * dpi > room && w > 0.0 { room / (w * dpi) } else { 1.0 };
        sandbox.set_dpi(dpi * fit);
        Ok(AddOn {
            manifest: m,
            sandbox: Some(sandbox),
            shapes: vec![],
            texts: HashMap::new(),
            labels: HashMap::new(),
            inks: HashMap::new(),
            own_size: None,
            pictures,
            fitted: HashMap::new(),
            scale: dpi * fit,
            gen: crate::updates::generation(),
            home: None,
            said: vec![],
            assets: assets.into_iter().map(Arc::new).collect(),
            saved,
            events: vec![],
            last_said: None,
        })
    }

    /// Whether it's still running.
    pub fn running(&self) -> bool {
        self.sandbox.is_some()
    }

    fn stop(&mut self, why: &str) {
        if self.sandbox.take().is_some() {
            crate::logs::append("widgets", &format!("{} {}: stopped: {why}", self.manifest.name, self.manifest.version));
            self.shapes.clear();
            self.said.push(STOPPED.to_string());
        }
    }

    /// Runs one frame of it. Stops it on any error or limit, or when Projord revoked or withdrew
    /// the version running.
    pub fn step(&mut self, t: f32) {
        let gen = crate::updates::generation();
        if gen != self.gen {
            self.gen = gen;
            if self.home.is_some() && crate::updates::widget_dir(&self.manifest.name) != self.home {
                self.stop("revoked or withdrawn by Projord");
                return;
            }
        }
        let Some(s) = self.sandbox.as_mut() else { return };
        match s.frame(t) {
            Ok(shapes) => {
                self.shapes = shapes.to_vec();
                self.own_size = s.host().size;
                let outputs = s.take_outputs();
                let refused = s.host().refused.clone();
                for o in outputs {
                    self.decide(o, t);
                }
                if !refused.is_empty() {
                    crate::logs::append("widgets", &format!("{} {}: refused {}", self.manifest.name, self.manifest.version, refused.join(", ")));
                }
            }
            Err(e) => self.stop(&format!("{e:#}")),
        }
        // Lay out new text now, not per pixel.
        let d = self.scale;
        for sh in &self.shapes {
            if let Shape::Text { text, .. } = sh {
                if !self.texts.contains_key(text) {
                    let b = layout(&[(text.as_str(), false, 1)], TEXT_PX * d, LINE * d, self.manifest.size[0] * d, &[]);
                    self.texts.insert(text.clone(), b);
                }
            }
            if let Shape::Label { text, size, dim, max_w, .. } = sh {
                let key = (text.clone(), *size, *dim, max_w.to_bits());
                if !self.labels.contains_key(&key) {
                    let (px, line) = sandbox::text_size(*size);
                    let b = layout(&[(text.as_str(), *dim, 1)], px * d, line * d, max_w * d, &[]);
                    self.labels.insert(key, b);
                }
            }
            if let Shape::Maths { latex, max_w, .. } = sh {
                let key = (latex.clone(), max_w.to_bits());
                if !self.inks.contains_key(&key) {
                    if let Some(i) = crate::widgets::maths::ink(latex, d, max_w * d) {
                        self.inks.insert(key, i);
                    }
                }
            }
            if let Shape::Image { asset, w, h, .. } = sh {
                let key = (*asset, (*w * d) as usize, (*h * d) as usize);
                if !self.fitted.contains_key(&key) {
                    if let Some(Some(p)) = self.pictures.get(*asset as usize) {
                        self.fitted.insert(key, p.fit(key.1.max(key.2).max(1)));
                    }
                }
            }
        }
    }

    /// Panoram's choice for one checked output. Only these happen, and only like this: a line
    /// said (not more often than [`SAY_EVERY`]), one of its own clips played if it's in the
    /// sounds' format, an event kept as data, its state written to its own file.
    fn decide(&mut self, o: Output, t: f32) {
        match o {
            Output::Say(line) => {
                if self.last_said.is_none_or(|l| t - l >= SAY_EVERY || t < l) {
                    self.last_said = Some(t);
                    self.said.push(line);
                }
            }
            Output::Sound(i) => {
                if let Some(a) = self.assets.get(i) {
                    crate::chime::play_clip(a.clone());
                }
            }
            Output::Move(e) => {
                self.events.push(e);
                let over = self.events.len().saturating_sub(EVENTS_MAX);
                self.events.drain(..over);
            }
            Output::Save(b) => {
                let _ = std::fs::write(&self.saved, b);
            }
            Output::Schedule { alert, at } => {
                // Kept only if Can interrupt is allowed for it and the alert is one it declared.
                let id = format!("widget:{}", self.manifest.name);
                if let Err(e) = crate::interruptions::schedule(&id, &alert, at) {
                    crate::logs::append("interruptions", &format!("{id}: schedule refused: {e:#}"));
                }
            }
        }
    }

    /// A pointer event while it's focused (games: the mouse or touch), in its own pixels.
    pub fn pointer(&mut self, kind: i32, x: f32, y: f32) {
        let s = self.scale;
        if let Some(sb) = self.sandbox.as_mut() {
            if let Err(e) = sb.pointer(kind, x / s, y / s) {
                self.stop(&format!("{e:#}"));
            }
        }
    }

    /// What Panoram shows in it (one of Panoram's own widgets, packed.rs), as JSON.
    pub fn data(&mut self, json: &str) {
        if let Some(sb) = self.sandbox.as_mut() {
            if let Err(e) = sb.data(json.as_bytes()) {
                self.stop(&format!("{e:#}"));
            }
        }
    }

    /// Lines it asked Pano to say are dropped: Panoram's own widgets never speak.
    pub fn quiet(&mut self) {
        self.said.clear();
    }

    /// A line Panoram chose to hand it ("move the seven onto the eight").
    pub fn voice(&mut self, line: &str) {
        if let Some(sb) = self.sandbox.as_mut() {
            if let Err(e) = sb.voice(line) {
                self.stop(&format!("{e:#}"));
            }
        }
    }

    /// Lines for Pano to say since last asked.
    pub fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }
}

impl Widget for AddOn {
    fn kind(&self) -> Kind {
        Kind::AddOn
    }

    fn size(&self) -> (f32, f32) {
        if !self.running() {
            return (0.0, 0.0);
        }
        let [w, h] = self.manifest.size;
        let (w, h) = self.own_size.unwrap_or((w, h));
        (w * self.scale, h * self.scale)
    }

    /// Its shapes, in order, clipped to its own rect.
    fn paint(&self, x: f32, y: f32, _at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        self.paint_across(x, y, self.size().0, c, a, k);
    }

    /// It's asked for a frame each time the bar draws while it runs.
    fn moving(&self, _reduce: bool) -> bool {
        self.running()
    }
}

impl AddOn {
    /// Its shapes, in order, clipped to its height and `across` wide (its own width, or the
    /// panel's when one of Panoram's own widgets is stretched across the bubble).
    pub fn paint_across(&self, x: f32, y: f32, across: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let (_, h) = self.size();
        if x < 0.0 || y < 0.0 || x >= across || y >= h {
            return;
        }
        let d = self.scale;
        for sh in &self.shapes {
            match sh {
                Shape::Rect { x: rx, y: ry, w: rw, h: rh, colour, alpha, round } => {
                    let (lx, ly) = (x - rx * d, y - ry * d);
                    let (bw, bh) = (rw * d, rh * d);
                    if lx < -1.0 || ly < -1.0 || lx > bw + 1.0 || ly > bh + 1.0 {
                        continue;
                    }
                    let r = if *round { corner_for(rw.min(*rh)) * d } else { 0.0 };
                    let cover = (super::rounded(lx, ly, bw, bh, r) + 0.5).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        over(c, a, sandbox::colour(*colour), cover * alpha * k);
                    }
                }
                Shape::Circle { x: cx, y: cy, r, colour, alpha } => {
                    let cover = (r * d - (x - cx * d).hypot(y - cy * d) + 0.5).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        over(c, a, sandbox::colour(*colour), cover * alpha * k);
                    }
                }
                Shape::Text { x: tx, y: ty, text } => {
                    if let Some(b) = self.texts.get(text) {
                        super::text_px(b, x - tx * d, y - ty * d, c, a, k);
                    }
                }
                Shape::Label { x: tx, y: ty, text, size, colour, dim, max_w } => {
                    if let Some(b) = self.labels.get(&(text.clone(), *size, *dim, max_w.to_bits())) {
                        let col = colour.map_or(look().text, sandbox::colour);
                        super::text_in(b, x - tx * d, y - ty * d, col, c, a, k);
                    }
                }
                Shape::Arc { x: ax, y: ay, r, width, from, len, colour, alpha } => {
                    let col = if *colour == 30 { crate::orb::usage_colour(*len) } else { sandbox::colour(*colour) };
                    super::arc_px(x - ax * d, y - ay * d, r * d, width * d / 2.0, *from, *len, col, c, a, k * alpha);
                }
                Shape::Line { x1, y1, x2, y2, width, colour, alpha } => {
                    let (px, py) = (x / d, y / d);
                    let (dx, dy) = (x2 - x1, y2 - y1);
                    let l2 = dx * dx + dy * dy;
                    let t = if l2 > 0.0 { (((px - x1) * dx + (py - y1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                    let dist = (px - (x1 + t * dx)).hypot(py - (y1 + t * dy)) * d;
                    let cover = (width * d / 2.0 + 0.5 - dist).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        over(c, a, sandbox::colour(*colour), cover * alpha * k);
                    }
                }
                Shape::Panel { x: px, y: py, w: pw, h: ph } => {
                    super::panel(x - px * d, y - py * d, pw * d, ph * d, d, c, a, k);
                }
                Shape::Maths { x: mx, y: my, latex, max_w } => {
                    if let Some(i) = self.inks.get(&(latex.clone(), max_w.to_bits())) {
                        let (ix, iy) = (x - mx * d, y - my * d);
                        if ix >= 0.0 && iy >= 0.0 && (ix as usize) < i.w && (iy as usize) < i.h {
                            let m = i.alpha[iy as usize * i.w + ix as usize];
                            if m > 0 {
                                over(c, a, look().text, m as f32 / 255.0 * k);
                            }
                        }
                    }
                }
                Shape::Sky { kind, night, x: sx, y: sy, size } => {
                    if let Some(s) = crate::weather::Sky::ALL.get(*kind as usize) {
                        super::weather::sky_px(*s, *night, x - sx * d, y - sy * d, size * d, c, a, k);
                    }
                }
                Shape::Image { asset, x: ix, y: iy, w: iw, h: ih } => {
                    let key = (*asset, (*iw * d) as usize, (*ih * d) as usize);
                    if let Some(f) = self.fitted.get(&key) {
                        let size = key.1.max(key.2) as f32;
                        super::image_px(f, x - ix * d, y - iy * d, size, d, c, a, k);
                    }
                }
            }
        }
        let _ = look();
    }
}

// --- Showing one ---------------------------------------------------------------------------------

/// The downloaded widget to show, handed to the bar (bar_media.rs takes it at its next frame), and
/// whether it was asked to close.
static SHOWN: Mutex<Option<AddOn>> = Mutex::new(None);
static CLOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TALK: Mutex<Option<(crate::ui_state::UiHandle, crate::voice::Speak)>> = Mutex::new(None);

/// Where Pano says a downloaded widget's lines (engine.rs, once at start).
pub fn set_voice(ui: &crate::ui_state::UiHandle, speak: &crate::voice::Speak) {
    if let Ok(mut t) = TALK.lock() {
        *t = Some((ui.clone(), speak.clone()));
    }
}

/// Says lines a downloaded widget handed over (or that it stopped).
pub fn say(lines: Vec<String>) {
    let Some((ui, speak)) = TALK.lock().ok().and_then(|t| t.clone()) else { return };
    for l in lines {
        ui.message(l.clone());
        let _ = speak.send(l);
    }
}

/// The name of the downloaded widget in the bubble, if any.
static SHOWING: Mutex<Option<String>> = Mutex::new(None);

/// Puts a downloaded widget in the bubble (replacing one showing).
pub fn show(w: AddOn) {
    CLOSE.store(false, Ordering::SeqCst);
    if let Ok(mut n) = SHOWING.lock() {
        *n = Some(w.manifest.name.clone());
    }
    if let Ok(mut s) = SHOWN.lock() {
        *s = Some(w);
    }
    crate::overlay::wake();
}

/// Takes it out of the bubble ("close the game").
pub fn close() {
    if let Ok(mut n) = SHOWING.lock() {
        *n = None;
    }
    CLOSE.store(true, Ordering::SeqCst);
    crate::overlay::wake();
}

/// Closes `name` if it's in the bubble or about to be (before it's removed). Returns whether it
/// was.
pub fn close_named(name: &str) -> bool {
    let pending = SHOWN.lock().ok().is_some_and(|mut s| {
        let is = s.as_ref().is_some_and(|w| w.manifest.name == name);
        if is {
            *s = None;
        }
        is
    });
    let showing = SHOWING.lock().ok().is_some_and(|n| n.as_deref() == Some(name));
    if showing {
        close();
    }
    pending || showing
}

/// Whether `name` is in the bubble now.
pub fn showing(name: &str) -> bool {
    SHOWING.lock().ok().is_some_and(|n| n.as_deref() == Some(name))
}

/// An installed widget to open in the bubble by name (an interruption while asleep): the bar
/// opens it at its own scale and room ([`open_installed`]).
static TO_OPEN: Mutex<Option<String>> = Mutex::new(None);

/// Puts the installed widget `name` in the bubble, without downloading anything.
pub fn show_installed(name: &str) {
    CLOSE.store(false, Ordering::SeqCst);
    if let Ok(mut n) = TO_OPEN.lock() {
        *n = Some(name.to_string());
    }
    if let Ok(mut n) = SHOWING.lock() {
        *n = Some(name.to_string());
    }
    crate::overlay::wake();
}

/// For the bar: the installed widget to open, if one was asked for.
pub(crate) fn take_to_open() -> Option<String> {
    TO_OPEN.lock().ok().and_then(|mut n| n.take())
}

/// Starts an installed widget from the folder of its version in use, checked as at any start,
/// fetching nothing.
pub fn open_installed(name: &str, dpi: f32, room: f32) -> Result<AddOn> {
    let (dir, _) = installed(name).ok_or_else(|| anyhow::anyhow!("{name} isn't installed"))?;
    started(&dir, dpi, room)
}

/// Starts the widget in `dir`, a folder of the update path's, watched for revocation.
fn started(dir: &Path, dpi: f32, room: f32) -> Result<AddOn> {
    let mut w = AddOn::load(dir, dpi, room)?;
    w.home = Some(dir.to_path_buf());
    Ok(w)
}

/// For the bar: a widget newly handed over, and whether the one showing should close.
pub(crate) fn take() -> (Option<AddOn>, bool) {
    let new = SHOWN.lock().ok().and_then(|mut s| s.take());
    (new, CLOSE.swap(false, Ordering::SeqCst))
}

/// The installed manifest of the widget `name` (its version in use). None when it isn't installed,
/// or Projord revoked or withdrew it.
pub fn installed(name: &str) -> Option<(PathBuf, Manifest)> {
    let dir = crate::updates::widget_dir(name)?;
    let m: Manifest = serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).ok()?).ok()?;
    (m.name == name).then_some((dir, m))
}

/// The permissions an installed widget's manifest declares (permissions.rs ids), Can interrupt
/// included when it declares alerts.
pub fn declared_permissions(name: &str) -> Vec<&'static str> {
    let Some((_, m)) = installed(name) else { return vec![] };
    let mut out = crate::permissions::of_widget(&m.inputs, &m.outputs);
    if m.interrupt.is_some() {
        out.insert(0, crate::permissions::CAN_INTERRUPT);
    }
    out
}

/// The alerts an installed widget declares, by id.
pub fn declared_alerts(name: &str) -> Vec<String> {
    installed(name).and_then(|(_, m)| m.interrupt).map(|i| i.alerts.into_iter().map(|a| a.id).collect()).unwrap_or_default()
}

/// The sound an installed widget's alert plays: its own file, checked against its signed SHA-256.
pub fn alert_sound(name: &str, alert: &str) -> Option<Vec<u8>> {
    let (dir, m) = installed(name)?;
    let file = m.interrupt?.alerts.into_iter().find(|a| a.id == alert)?.sound;
    let r = m.assets.iter().find(|f| f.file == file)?;
    let b = std::fs::read(dir.join(&r.file)).ok()?;
    (manifest::sha256_hex(&b) == r.sha256.to_lowercase()).then_some(b)
}

/// Installs (the first time) or updates, and starts, the downloaded widget `name`, refusing
/// anything not trusted. For the code that shows it (games).
pub fn open(name: &str, dpi: f32, room: f32) -> Result<AddOn> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        bail!("{name} isn't a widget's name");
    }
    // Recorded as an item (items.rs) before anything is written: its folder takes its versions,
    // its saved state and anything else of it, so removing it leaves nothing.
    crate::items::path(&format!("widget:{name}"), crate::items::Kind::Widget, name, &format!("widgets/{name}"))?;
    let dir = crate::updates::widget(name)?;
    started(&dir, dpi, room)
}

#[cfg(test)]
mod tests {
    use super::manifest::tests::folder;
    use super::sandbox::tests::{wasm, DRAWS};
    use super::*;

    fn at() -> At {
        At { t: 0.0, room: 600.0, reduce: false }
    }

    #[test]
    fn a_widget_draws_in_the_bubble() {
        let dir = folder(&wasm(DRAWS), "1.0.0", &["draw", "say"]);
        let mut w = AddOn::load(&dir, 1.0, 600.0).unwrap();
        w.step(0.0);
        assert_eq!(w.size(), (280.0, 160.0));
        assert_eq!(w.take_said(), vec!["hi".to_string()]);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        w.paint(30.0, 25.0, &at(), &mut c, &mut a, 1.0);
        assert!(a > 0.99, "inside its rect: {a}");
        assert_eq!(c, sandbox::colour(6));
        let (mut c, mut a) = ([0.0; 3], 0.0);
        w.paint(200.0, 150.0, &at(), &mut c, &mut a, 1.0);
        assert!(a < 0.01);
        // Narrower room: it shrinks to fit, never past the room.
        let w = AddOn::load(&dir, 2.0, 300.0).unwrap();
        assert!((w.size().0 - 300.0).abs() < 0.01);
    }

    /// A widget stops when it crashes or runs over, and Pano says so; it draws nothing after.
    #[test]
    fn a_crash_stops_it_and_pano_says_so() {
        let crash = r#"(module (memory (export "memory") 1) (func (export "frame") (param f32) unreachable))"#;
        let dir = folder(&wasm(crash), "1.0.0", &["draw"]);
        let mut w = AddOn::load(&dir, 1.0, 600.0).unwrap();
        w.step(0.0);
        assert!(!w.running());
        assert_eq!(w.take_said(), vec![STOPPED.to_string()]);
        assert_eq!(w.size(), (0.0, 0.0));
    }

    /// A list revoking a running widget stops it at its next frame; an older list never replaces a
    /// Installing fetches the manifest, checks its signature before anything else, then the files
    /// Panoram decides on each output: a line said at most every few seconds, an event kept as
    /// data, its state written to its own file and handed back the next time it starts.
    #[test]
    fn panoram_decides_what_its_outputs_do() {
        // Each frame: says "hi", reports a move, saves "7h".
        let w = r#"(module (import "pano" "emit" (func $e (param i32 i32 i32 i32) (result i32))) (memory (export "memory") 1)
            (data (i32.const 0) "sayhimove7hsave")
            (global (export "got") (mut i32) (i32.const 0))
            (func (export "alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "data") (param i32 i32 i32 i32) (global.set 0 (local.get 3)))
            (func (export "frame") (param f32)
              (drop (call $e (i32.const 0) (i32.const 3) (i32.const 3) (i32.const 2)))
              (drop (call $e (i32.const 5) (i32.const 4) (i32.const 9) (i32.const 2)))
              (drop (call $e (i32.const 11) (i32.const 4) (i32.const 9) (i32.const 2)))))"#;
        let dir = folder(&wasm(w), "1.0.0", &["say", "move", "save", "saved"]);
        let mut a = AddOn::load(&dir, 1.0, 600.0).unwrap();
        a.step(0.0);
        a.step(0.5);
        a.step(SAY_EVERY + 0.1);
        assert_eq!(a.take_said(), vec!["hi".to_string(), "hi".to_string()], "not every frame");
        assert_eq!(a.events, vec!["7h"; 3]);
        assert_eq!(std::fs::read(dir.parent().unwrap().join("saved.bin")).unwrap(), b"7h");
        // Next start: its saved state comes back as an input.
        let a = AddOn::load(&dir, 1.0, 600.0).unwrap();
        let sb = a.sandbox.as_ref().unwrap();
        assert!(sb.host().refused.is_empty());
        let _ = std::fs::remove_file(dir.parent().unwrap().join("saved.bin"));
    }

    /// Removed through the one list while it's in the bubble: it closes first, every file of it
    /// Removed through the one list while it's in the bubble: it closes first, and every file of
    /// it and its saved state go.
    #[test]
    fn removing_a_widget_closes_it_and_leaves_nothing() {
        use crate::items::{self, Kind as ItemKind};
        let src = folder(&wasm(DRAWS), "1.0.0", &["draw", "save"]);
        let data = items::tests::folder();
        items::path_in(&data, "widget:sketch", ItemKind::Widget, "sketch", "widgets/sketch").unwrap();
        let dir = data.join("widgets/sketch/1");
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["manifest.json", "w.wasm", "paper.bin"] {
            std::fs::copy(src.join(f), dir.join(f)).unwrap();
        }
        std::fs::write(dir.parent().unwrap().join("saved.bin"), b"a game in progress").unwrap();
        show(AddOn::load(&dir, 1.0, 600.0).unwrap());
        assert!(showing("sketch"));
        let undo = |i: &items::Item| -> Result<()> {
            close_named(i.id.trim_start_matches("widget:"));
            Ok(())
        };
        items::remove_in(&data, "widget:sketch", &undo).unwrap();
        assert!(!showing("sketch"), "closed first");
        assert!(take().0.is_none(), "not handed to the bar after");
        assert!(!data.join("widgets/sketch").exists(), "its files and saved state are gone");
        assert!(items::list_in(&data).is_empty());
        close();
    }
}

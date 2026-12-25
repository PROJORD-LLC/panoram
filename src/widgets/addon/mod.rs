//! Downloaded widgets (owner, Dec 23, 2026): a widget whose code isn't in the app. It installs the
//! first time it's used, as a connector does, signed by Projord and run in a sandbox, so Panoram
//! stays small and a widget can't reach anything Panoram doesn't hand it.
//!
//! - [`manifest`]: what's trusted. Projord's signature over the manifest, every file's SHA-256,
//!   expiry, minimum Panoram version, no rollback, the revocation list.
//! - [`sandbox`]: how it runs. A WebAssembly interpreter with no WASI. A widget is isolated:
//!   Panoram hands it inputs and reads its outputs, checked against what the manifest declared,
//!   and Panoram decides whether to act on each. It can't call tools, other widgets or anything of
//!   Panoram's. Capped memory and work per frame.
//! - [`AddOn`]: the widget in the bubble. It draws only shapes in the style set's colours and the
//!   one text style, inside its own rect. A crash or a limit hit stops this widget only, and Pano
//!   says so; a widget revoked while it runs is stopped too.
//!
//! The widgets built in (the list, the Wallet card, the player, the checkout) stay native code:
//! they're needed offline, or carry money and legal flows that mustn't depend on a download.
//!
//! Nothing in the app opens one yet: the first downloadable widget (the games) brings the tool the
//! main model calls to open it, and that tool's description comes from the open model (steer).
#![allow(dead_code)]

pub mod manifest;
pub mod sandbox;

use super::{At, Kind, Widget};
use crate::bar_style::{corner_for, look, LINE, TEXT_PX};
use crate::overlay::{layout, over, TextBlock};
use anyhow::{bail, Context, Result};
use manifest::{Manifest, Revoked, Trust};
use sandbox::{Declared, Output, Sandbox, Shape};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Where downloaded widgets come from: `<SOURCE>/<name>/manifest.json` and its files, and the
/// signed revocation list `<SOURCE>/revoked.json`.
pub const SOURCE: &str = "https://builds.projord.com/widgets"; // gate: an address; signed and checked below

/// What Pano says when a downloaded widget stops by itself.
pub const STOPPED: &str = "That widget stopped working, so I closed it.";

fn root() -> PathBuf {
    crate::config::app_dir().join("widgets")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// --- The revocation list ------------------------------------------------------------------------

/// The newest signed list seen, and a number that changes with it (running widgets check it).
static REVOKED: Mutex<Option<Revoked>> = Mutex::new(None);
static REVOKED_GEN: AtomicU64 = AtomicU64::new(0);

fn revoked_now() -> Revoked {
    REVOKED.lock().ok().and_then(|r| r.clone()).unwrap_or_default()
}

/// Takes a signed list in if it checks out and isn't older than the one held. Returns whether it
/// was taken.
pub fn take_revoked(list: &[u8], sig: &[u8], keys: &[(&str, &str)]) -> bool {
    let Some(r) = manifest::read_revoked(list, sig, keys) else { return false };
    let Ok(mut held) = REVOKED.lock() else { return false };
    if held.as_ref().is_some_and(|h| h.issued > r.issued) {
        return false;
    }
    *held = Some(r);
    REVOKED_GEN.fetch_add(1, Ordering::SeqCst);
    true
}

/// Reads the cached list, then Projord's current one (kept when it checks out).
pub fn refresh_revoked() {
    let dir = root();
    if let (Ok(l), Ok(s)) = (std::fs::read(dir.join("revoked.json")), std::fs::read(dir.join("revoked.sig"))) {
        take_revoked(&l, &s, manifest::KEYS);
    }
    let get = |name: &str| -> Option<Vec<u8>> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(6))).build().into();
        let mut res = agent.get(&format!("{SOURCE}/{name}")).call().ok()?; // gate: an address; the list is signed
        res.body_mut().with_config().limit(1 << 20).read_to_vec().ok()
    };
    if let (Some(l), Some(s)) = (get("revoked.json"), get("revoked.sig")) {
        if take_revoked(&l, &s, manifest::KEYS) {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("revoked.json"), &l);
            let _ = std::fs::write(dir.join("revoked.sig"), &s);
        }
    }
}

// --- Versions accepted (no rollback) ------------------------------------------------------------

fn versions_file(root: &Path) -> PathBuf {
    root.join("versions.json")
}

fn highest(root: &Path, name: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(versions_file(root)).ok()?).ok()?;
    v[name].as_str().map(str::to_string)
}

fn remember(root: &Path, m: &Manifest) {
    let mut v: serde_json::Value = std::fs::read(versions_file(root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| serde_json::json!({}));
    let newer = highest(root, &m.name).and_then(|h| manifest::version(&h)).is_none_or(|h| manifest::version(&m.version).is_some_and(|n| n > h));
    if newer {
        v[&m.name] = m.version.clone().into();
        let _ = std::fs::create_dir_all(root);
        let _ = std::fs::write(versions_file(root), v.to_string());
    }
}

// --- Installing ---------------------------------------------------------------------------------

/// Downloads `name`'s current version into `<root>/<name>/<version>/`: the manifest and its
/// signature first, checked before anything else is fetched, then its files through the one
/// downloader with the manifest's SHA-256s. Returns the folder.
pub fn install_from(source: &str, root: &Path, name: &str, keys: &[(&str, &str)]) -> Result<PathBuf> {
    let get = |file: &str| -> Result<Vec<u8>> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
        let mut res = agent.get(&format!("{source}/{name}/{file}")).call().with_context(|| format!("{file} didn't download"))?; // gate: an address; signed and checked
        Ok(res.body_mut().with_config().limit(1 << 20).read_to_vec()?)
    };
    let (bytes, sig) = (get("manifest.json")?, get("manifest.sig")?);
    let s: manifest::Signature = serde_json::from_slice(&sig).context("the signature file isn't readable")?;
    manifest::check_signature(&bytes, &s, keys)?;
    let m: Manifest = serde_json::from_slice(&bytes)?;
    if manifest::version(&m.version).is_none() || m.name != name {
        bail!("the manifest isn't {name}'s");
    }
    let dir = root.join(name).join(&m.version);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("manifest.json"), &bytes)?;
    std::fs::write(dir.join("manifest.sig"), &sig)?;
    let files: Vec<crate::fetch::File> = std::iter::once(&m.module).chain(&m.assets).map(|f| crate::fetch::File::new(&f.file, dir.join(&f.file), &f.sha256)).collect();
    if files.iter().any(|f| f.name.contains(['/', '\\']) || f.name.starts_with('.')) {
        bail!("a file name in the manifest isn't plain");
    }
    let src = format!("{source}/{name}");
    crate::fetch::get(&format!("the {name} widget"), &[src.as_str()], &files, &std::sync::atomic::AtomicBool::new(false), &|_| {})?;
    Ok(dir)
}

// --- The widget ---------------------------------------------------------------------------------

/// A downloaded widget in the bubble.
pub struct AddOn {
    pub manifest: Manifest,
    sandbox: Option<Sandbox>,
    shapes: Vec<Shape>,
    /// Its own text, laid out once per string.
    texts: HashMap<String, TextBlock>,
    pictures: Vec<Option<Arc<crate::widgets::Picture>>>,
    fitted: HashMap<(u32, usize, usize), crate::widgets::Fitted>,
    /// Its rect's scale: the display's, times how far it was shrunk to fit the room.
    scale: f32,
    revoked_gen: u64,
    key_id: String,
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
    pub fn load(dir: &Path, t: &Trust, dpi: f32, room: f32) -> Result<AddOn> {
        let m = manifest::verify(dir, t)?;
        let sig: manifest::Signature = serde_json::from_slice(&std::fs::read(dir.join("manifest.sig"))?)?;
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
        let sandbox = Sandbox::new(&module, Declared::of(&m), &assets, state.as_deref())?;
        let [w, _] = m.size;
        let fit = if w * dpi > room && w > 0.0 { room / (w * dpi) } else { 1.0 };
        Ok(AddOn {
            manifest: m,
            sandbox: Some(sandbox),
            shapes: vec![],
            texts: HashMap::new(),
            pictures,
            fitted: HashMap::new(),
            scale: dpi * fit,
            revoked_gen: REVOKED_GEN.load(Ordering::SeqCst),
            key_id: sig.key_id,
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

    /// Runs one frame of it. Stops it on any error or limit, or when it's been revoked.
    pub fn step(&mut self, t: f32) {
        let gen = REVOKED_GEN.load(Ordering::SeqCst);
        if gen != self.revoked_gen {
            self.revoked_gen = gen;
            if revoked_now().revokes(&self.manifest, &self.key_id) {
                self.stop("revoked");
                return;
            }
        }
        let Some(s) = self.sandbox.as_mut() else { return };
        match s.frame(t) {
            Ok(shapes) => {
                self.shapes = shapes.to_vec();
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
        (self.manifest.size[0] * self.scale, self.manifest.size[1] * self.scale)
    }

    /// Its shapes, in order, clipped to its own rect.
    fn paint(&self, x: f32, y: f32, _at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let (w, h) = self.size();
        if x < 0.0 || y < 0.0 || x >= w || y >= h {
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

    /// It's asked for a frame each time the bar draws while it runs.
    fn moving(&self, _reduce: bool) -> bool {
        self.running()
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

/// Starts an installed widget from its folder, checked as at any start (signature, revocation,
/// versions), fetching nothing.
pub fn open_installed(name: &str, dpi: f32, room: f32) -> Result<AddOn> {
    let (dir, _) = installed(name).ok_or_else(|| anyhow::anyhow!("{name} isn't installed"))?;
    let root = root();
    let revoked = revoked_now();
    let high = highest(&root, name);
    let t = Trust { keys: manifest::KEYS, revoked: &revoked, highest: high.as_deref(), now: now(), panoram: env!("CARGO_PKG_VERSION") };
    AddOn::load(&dir, &t, dpi, room)
}

/// For the bar: a widget newly handed over, and whether the one showing should close.
pub(crate) fn take() -> (Option<AddOn>, bool) {
    let new = SHOWN.lock().ok().and_then(|mut s| s.take());
    (new, CLOSE.swap(false, Ordering::SeqCst))
}

/// The installed manifest of the widget `name` (its newest accepted version), as signed. None when
/// it isn't installed.
pub fn installed(name: &str) -> Option<(PathBuf, Manifest)> {
    let root = root();
    let dir = root.join(name).join(highest(&root, name)?);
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

/// Installs (the first time) and starts the downloaded widget `name`, with the current
/// revocation list, refusing anything not trusted. For the code that shows it (games).
pub fn open(name: &str, dpi: f32, room: f32) -> Result<AddOn> {
    refresh_revoked();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        bail!("{name} isn't a widget's name");
    }
    // Recorded as an item (items.rs) before anything is written: its folder takes its versions,
    // its saved state and anything else of it, so removing it leaves nothing.
    crate::items::path(&format!("widget:{name}"), crate::items::Kind::Widget, name, &format!("widgets/{name}"))?;
    let root = root();
    let dir = install_from(SOURCE, &root, name, manifest::KEYS)?; // gate: an address; signed and checked
    let revoked = revoked_now();
    let high = highest(&root, name);
    let t = Trust { keys: manifest::KEYS, revoked: &revoked, highest: high.as_deref(), now: now(), panoram: env!("CARGO_PKG_VERSION") };
    let w = AddOn::load(&dir, &t, dpi, room)?;
    remember(&root, &w.manifest);
    Ok(w)
}

#[cfg(test)]
mod tests {
    use super::manifest::tests::{folder, Signer};
    use super::sandbox::tests::{wasm, DRAWS};
    use super::*;

    fn trust<'a>(keys: &'a [(&'a str, &'a str)], revoked: &'a Revoked) -> Trust<'a> {
        Trust { keys, revoked, highest: None, now: 1_800_000_000, panoram: "1.0.0" }
    }

    fn at() -> At {
        At { t: 0.0, room: 600.0, reduce: false }
    }

    #[test]
    fn a_signed_widget_draws_in_the_bubble() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let dir = folder(&s, &wasm(DRAWS), "1.0.0", &["draw", "say"]);
        let mut w = AddOn::load(&dir, &trust(&keys, &Revoked::default()) , 1.0, 600.0).unwrap();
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
        let w = AddOn::load(&dir, &trust(&keys, &Revoked::default()) , 2.0, 300.0).unwrap();
        assert!((w.size().0 - 300.0).abs() < 0.01);
    }

    /// A widget stops when it crashes or runs over, and Pano says so; it draws nothing after.
    #[test]
    fn a_crash_stops_it_and_pano_says_so() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let crash = r#"(module (memory (export "memory") 1) (func (export "frame") (param f32) unreachable))"#;
        let dir = folder(&s, &wasm(crash), "1.0.0", &["draw"]);
        let mut w = AddOn::load(&dir, &trust(&keys, &Revoked::default()) , 1.0, 600.0).unwrap();
        w.step(0.0);
        assert!(!w.running());
        assert_eq!(w.take_said(), vec![STOPPED.to_string()]);
        assert_eq!(w.size(), (0.0, 0.0));
    }

    /// A list revoking a running widget stops it at its next frame; an older list never replaces a
    /// newer one, and an unsigned one is ignored.
    #[test]
    fn a_revoked_widget_is_stopped_while_it_runs() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let dir = folder(&s, &wasm(DRAWS), "1.0.0", &["draw"]);
        let mut w = AddOn::load(&dir, &trust(&keys, &Revoked::default()) , 1.0, 600.0).unwrap();
        w.step(0.0);
        assert!(w.running());
        let list = |issued: u64, names: &[&str]| {
            serde_json::to_vec(&Revoked { issued, widgets: names.iter().map(|n| manifest::RevokedWidget { name: n.to_string(), version: String::new() }).collect(), keys: vec![] }).unwrap()
        };
        let other = Signer::new("w1");
        assert!(!take_revoked(&list(10, &["sketch"]), &other.sign(&list(10, &["sketch"])), &keys), "unsigned by Projord");
        assert!(take_revoked(&list(10, &["sketch"]), &s.sign(&list(10, &["sketch"])), &keys));
        assert!(!take_revoked(&list(9, &[]), &s.sign(&list(9, &[])), &keys), "older");
        w.step(1.0);
        assert!(!w.running());
        // And it doesn't start again.
        assert!(AddOn::load(&dir, &trust(&keys, &revoked_now()) , 1.0, 600.0).is_err());
        assert!(take_revoked(&list(11, &[]), &s.sign(&list(11, &[])), &keys));
    }

    /// Installing fetches the manifest, checks its signature before anything else, then the files
    /// by the manifest's SHA-256s; a file served wrong is never used.
    #[test]
    fn installing_checks_before_and_after() {
        use std::collections::HashMap;
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let src = folder(&s, &wasm(DRAWS), "1.0.0", &["draw"]);
        let file = |n: &str| std::fs::read(src.join(n)).unwrap();
        let mut served: HashMap<String, Vec<u8>> = ["manifest.json", "manifest.sig", "w.wasm", "paper.bin"].iter().map(|n| (format!("/sketch/{n}"), file(n))).collect();
        let server = crate::fetch::tests::serve(served.clone());
        let root = crate::fetch::tests::temp();
        let dir = install_from(&server.url, &root, "sketch", &keys).unwrap();
        assert!(AddOn::load(&dir, &trust(&keys, &Revoked::default()) , 1.0, 600.0).is_ok());
        // Signed by someone else: nothing past the manifest is fetched.
        let other = Signer::new("w1");
        served.insert("/sketch/manifest.sig".into(), other.sign(&file("manifest.json")));
        let server = crate::fetch::tests::serve(served.clone());
        assert!(install_from(&server.url, &crate::fetch::tests::temp(), "sketch", &keys).is_err());
        assert!(!server.hits.lock().unwrap().iter().any(|h| h.ends_with("w.wasm")));
        // A module swapped on the server: refused by its SHA-256.
        served.insert("/sketch/manifest.sig".into(), file("manifest.sig"));
        served.insert("/sketch/w.wasm".into(), b"\0asm\x01\0\0\0".to_vec());
        let server = crate::fetch::tests::serve(served);
        assert!(install_from(&server.url, &crate::fetch::tests::temp(), "sketch", &keys).is_err());
    }

    /// Panoram decides on each output: a line said at most every few seconds, an event kept as
    /// data, its state written to its own file and handed back the next time it starts.
    #[test]
    fn panoram_decides_what_its_outputs_do() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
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
        let dir = folder(&s, &wasm(w), "1.0.0", &["say", "move", "save", "saved"]);
        let mut a = AddOn::load(&dir, &trust(&keys, &Revoked::default()), 1.0, 600.0).unwrap();
        a.step(0.0);
        a.step(0.5);
        a.step(SAY_EVERY + 0.1);
        assert_eq!(a.take_said(), vec!["hi".to_string(), "hi".to_string()], "not every frame");
        assert_eq!(a.events, vec!["7h"; 3]);
        assert_eq!(std::fs::read(dir.parent().unwrap().join("saved.bin")).unwrap(), b"7h");
        // Next start: its saved state comes back as an input.
        let a = AddOn::load(&dir, &trust(&keys, &Revoked::default()), 1.0, 600.0).unwrap();
        let sb = a.sandbox.as_ref().unwrap();
        assert!(sb.host().refused.is_empty());
        let _ = std::fs::remove_file(dir.parent().unwrap().join("saved.bin"));
    }

    /// Removed through the one list while it's in the bubble: it closes first, every file of it
    /// and its saved state go, and asked for again it downloads fresh.
    #[test]
    fn removing_a_widget_closes_it_and_a_new_install_downloads_again() {
        use crate::items::{self, Kind as ItemKind};
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let src = folder(&s, &wasm(DRAWS), "1.0.0", &["draw", "save"]);
        let file = |n: &str| std::fs::read(src.join(n)).unwrap();
        let served: std::collections::HashMap<String, Vec<u8>> = ["manifest.json", "manifest.sig", "w.wasm", "paper.bin"].iter().map(|n| (format!("/sketch/{n}"), file(n))).collect();
        let server = crate::fetch::tests::serve(served);
        let data = items::tests::folder();
        let install = || {
            items::path_in(&data, "widget:sketch", ItemKind::Widget, "sketch", "widgets/sketch").unwrap();
            install_from(&server.url, &data.join("widgets"), "sketch", &keys).unwrap()
        };
        let dir = install();
        std::fs::write(dir.parent().unwrap().join("saved.bin"), b"a game in progress").unwrap();
        let w = AddOn::load(&dir, &trust(&keys, &Revoked::default()), 1.0, 600.0).unwrap();
        show(w);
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
        let hits = server.hits.lock().unwrap().iter().filter(|h| h.ends_with("w.wasm")).count();
        let dir = install();
        assert!(dir.join("w.wasm").exists());
        assert_eq!(server.hits.lock().unwrap().iter().filter(|h| h.ends_with("w.wasm")).count(), hits + 1, "downloaded fresh");
        close();
    }

    #[test]
    fn versions_only_go_up() {
        let root = crate::fetch::tests::temp();
        let m = |v: &str| Manifest {
            name: "sketch".into(),
            version: v.into(),
            min_panoram: "0.1.0".into(),
            expires: 1,
            module: manifest::FileRef { file: "w.wasm".into(), sha256: String::new() },
            assets: vec![],
            inputs: vec![],
            outputs: vec![],
            size: [1.0, 1.0],
            interrupt: None,
        };
        remember(&root, &m("1.2.0"));
        remember(&root, &m("1.1.0"));
        assert_eq!(highest(&root, "sketch").as_deref(), Some("1.2.0"));
    }
}

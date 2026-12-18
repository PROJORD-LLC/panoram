//! Learned skills: models trained in the cloud (training/) on Training Program recordings of a
//! program, which play it by themselves. Panoram downloads the one for the program in front when
//! there is one, and when the AI hands the game over (the autoplay tool) the model plays on this
//! computer, many times a second, with no AI calls, until the user says stop.
//!
//! A skill is one safetensors file: a ResNet-18 that turns each frame into features, and a small
//! network that decides from the last few frames' features and where the cursor is. Its manifest
//! (key names, frame size, pace) is in the file's metadata. Each frame goes through the ResNet
//! once and its features are kept, so a step costs one ResNet pass.

use anyhow::{anyhow, bail, Context, Result};
use candle_core::{DType, Device, Module, Tensor, D};
use candle_nn::{Func, Linear, VarBuilder};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The kind of network this Panoram runs (the trainer's model.ARCH).
const ARCH: u32 = 2;
/// Check for a newer model at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub arch: u32,
    pub program: String,
    pub version: u32,
    pub keys: Vec<String>,
    pub buttons: Vec<String>,
    pub move_edges: Vec<f32>,
    /// Movement in the data is per this many milliseconds.
    pub move_per_ms: f32,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    /// The usual time between frames in the recordings it learned from.
    pub step_ms: u64,
}

/// The program name as the trainer files it: lowercase ASCII words joined by "-".
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let t: String = out.trim_matches('-').chars().take(40).collect();
    let t = t.trim_end_matches('-').to_string();
    if t.is_empty() {
        "app".into()
    } else {
        t
    }
}

fn folder(slug: &str) -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("Panoram").join("skills").join(slug))
}

/// The manifest in a skill file's safetensors header, if it's a kind this Panoram runs.
fn manifest(bytes: &[u8]) -> Result<Manifest> {
    let n = u64::from_le_bytes(bytes.get(..8).ok_or_else(|| anyhow!("not a model file"))?.try_into()?) as usize;
    let header: serde_json::Value = serde_json::from_slice(bytes.get(8..8 + n).ok_or_else(|| anyhow!("not a model file"))?)?;
    let text = header["__metadata__"]["panoram"].as_str().ok_or_else(|| anyhow!("not a Panoram model"))?;
    let m: Manifest = serde_json::from_str(text)?;
    if m.arch != ARCH {
        bail!("made for another version of Panoram");
    }
    Ok(m)
}

/// Last check per program: when, and the file it found (None: there's no skill).
static CHECKED: Mutex<Vec<(String, Instant, Option<PathBuf>)>> = Mutex::new(Vec::new());

/// The skill file for a program, downloading it or a newer version when there is one. Uses the
/// copy already here if the service can't be reached.
pub fn fetch(slug: &str) -> Option<PathBuf> {
    if let Ok(c) = CHECKED.lock() {
        if let Some((_, at, found)) = c.iter().find(|(s, ..)| s == slug) {
            if at.elapsed() < CHECK_EVERY {
                return found.clone();
            }
        }
    }
    let found = download(slug).unwrap_or_else(|e| {
        crate::logs::append("skill", &format!("{slug}: {e:#}"));
        let path = folder(slug)?.join("model.bin");
        path.exists().then_some(path)
    });
    let found = found.filter(|p| std::fs::read(p).ok().is_some_and(|b| manifest(&b).is_ok()));
    if let Ok(mut c) = CHECKED.lock() {
        c.retain(|(s, ..)| s != slug);
        c.push((slug.to_string(), Instant::now(), found.clone()));
    }
    found
}

fn download(slug: &str) -> Result<Option<PathBuf>> {
    let dir = folder(slug).ok_or_else(|| anyhow!("no data folder"))?;
    let path = dir.join("model.bin");
    let tag_path = dir.join("etag");
    let tag = std::fs::read_to_string(&tag_path).ok().filter(|_| path.exists());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into();
    let mut req = agent.get(format!("{}/v1/skills/{slug}", crate::tester::SERVICE));
    if let Some(t) = &tag {
        req = req.header("if-none-match", t.trim());
    }
    let mut res = req.call()?;
    match res.status().as_u16() {
        304 => Ok(Some(path)),
        404 => Ok(None),
        200 => {
            let etag = res.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
            let body = res.body_mut().with_config().limit(512 * 1024 * 1024).read_to_vec()?;
            manifest(&body)?;
            std::fs::create_dir_all(&dir)?;
            let part = dir.join("model.part");
            std::fs::write(&part, &body)?;
            std::fs::rename(&part, &path)?;
            if let Some(e) = etag {
                std::fs::write(&tag_path, e)?;
            }
            Ok(Some(path))
        }
        s => bail!("the service answered {s}"),
    }
}

/// The network, on the CPU.
pub struct Net {
    pub manifest: Manifest,
    backbone: Func<'static>,
    trunk1: Linear,
    trunk2: Linear,
    key: Linear,
    button: Linear,
    dx: Linear,
    dy: Linear,
    wheel: Linear,
    mean: Tensor,
    std: Tensor,
    history: Vec<Tensor>,
}

/// What the model does this step.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub keys: Vec<String>,
    pub buttons: Vec<String>,
    /// Mouse movement in the recordings' units, per `move_per_ms`.
    pub dx: f32,
    pub dy: f32,
    /// -1 (toward the user), 0 or 1.
    pub wheel: i32,
}

impl Net {
    pub fn load(path: &std::path::Path) -> Result<Net> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let manifest = manifest(&bytes)?;
        let dev = Device::Cpu;
        let vb = VarBuilder::from_buffered_safetensors(bytes, DType::F32, &dev)?;
        let feats = 512;
        let hidden = vb.get_unchecked_dtype("trunk2.weight", DType::F32)?.dim(0)?;
        let lin = |name: &str, i: usize, o: usize| candle_nn::linear(i, o, vb.pp(name));
        Ok(Net {
            backbone: candle_transformers::models::resnet::resnet18_no_final_layer(vb.pp("backbone"))?,
            trunk1: lin("trunk1", manifest.frames * feats + 2, hidden)?,
            trunk2: lin("trunk2", hidden, hidden)?,
            key: lin("key", hidden, manifest.keys.len().max(1))?,
            button: lin("button", hidden, manifest.buttons.len())?,
            dx: lin("dx", hidden, manifest.move_edges.len() + 1)?,
            dy: lin("dy", hidden, manifest.move_edges.len() + 1)?,
            wheel: lin("wheel", hidden, 3)?,
            mean: Tensor::new(&[0.485f32, 0.456, 0.406], &dev)?.reshape((1, 3, 1, 1))?,
            std: Tensor::new(&[0.229f32, 0.224, 0.225], &dev)?.reshape((1, 3, 1, 1))?,
            manifest,
            history: Vec::new(),
        })
    }

    /// Forget earlier frames (after a pause): the next frame starts a new stack.
    pub fn reset(&mut self) {
        self.history.clear();
    }

    /// One step: `rgb` is the newest frame (width x height x 3), `cursor` where the cursor is in
    /// the window (0-1), if it's showing.
    pub fn step(&mut self, rgb: &[u8], cursor: Option<[f64; 2]>) -> Result<Step> {
        let m = &self.manifest;
        let (w, h) = (m.width as usize, m.height as usize);
        if rgb.len() != w * h * 3 {
            bail!("frame is {} bytes, not {w}x{h}", rgb.len());
        }
        let x = Tensor::from_slice(rgb, (h, w, 3), &Device::Cpu)?
            .permute((2, 0, 1))?
            .to_dtype(DType::F32)?
            .affine(1.0 / 255.0, 0.0)?
            .unsqueeze(0)?;
        let x = x.broadcast_sub(&self.mean)?.broadcast_div(&self.std)?;
        let f = self.backbone.forward(&x)?; // (1, 512)
        // Before there are enough frames, the first one stands in for the older ones, as in training.
        if self.history.is_empty() {
            self.history = vec![f.clone(); m.frames];
        } else {
            self.history.remove(0);
            self.history.push(f);
        }
        let c = cursor.map(|c| [c[0] as f32, c[1] as f32]).unwrap_or([-1.0, -1.0]);
        let z = Tensor::cat(&[Tensor::cat(&self.history, 1)?, Tensor::new(&[c], &Device::Cpu)?], 1)?;
        let z = self.trunk2.forward(&self.trunk1.forward(&z)?.relu()?)?.relu()?;
        let on = |l: &Linear, names: &[String]| -> Result<Vec<String>> {
            let v: Vec<f32> = l.forward(&z)?.squeeze(0)?.to_vec1()?;
            Ok(v.iter().zip(names).filter(|(x, _)| **x > 0.0).map(|(_, n)| n.clone()).collect())
        };
        let pick = |l: &Linear| -> Result<usize> { Ok(l.forward(&z)?.argmax(D::Minus1)?.squeeze(0)?.to_scalar::<u32>()? as usize) };
        let center = |bin: usize| move_value(&m.move_edges, bin);
        Ok(Step {
            keys: on(&self.key, &m.keys)?,
            buttons: on(&self.button, &m.buttons)?,
            dx: center(pick(&self.dx)?),
            dy: center(pick(&self.dy)?),
            wheel: pick(&self.wheel)? as i32 - 1,
        })
    }
}

/// For checking a model against the trainer: runs it on raw frames (n x height x width x 3
/// bytes, cursor at the center) and prints each step's decision as JSON, then the time per step.
pub fn check(model: &str, frames: &str) -> Result<String> {
    let mut net = Net::load(std::path::Path::new(model))?;
    let (w, h) = (net.manifest.width as usize, net.manifest.height as usize);
    let raw = std::fs::read(frames)?;
    let mut out = String::new();
    let started = Instant::now();
    let n = raw.len() / (w * h * 3);
    for f in raw.chunks_exact(w * h * 3) {
        let s = net.step(f, Some([0.5, 0.5]))?;
        out.push_str(&serde_json::json!({ "keys": s.keys, "buttons": s.buttons, "dx": s.dx, "dy": s.dy, "wheel": s.wheel }).to_string());
        out.push('\n');
    }
    out.push_str(&format!("{:.1} ms a step over {n} steps", started.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64));
    Ok(out)
}

/// A typical movement for a bin: the middle of its edges (the outer bins go half as far again).
fn move_value(edges: &[f32], bin: usize) -> f32 {
    let n = edges.len();
    match bin {
        0 => edges[0] * 1.5,
        b if b >= n => edges[n - 1] * 1.5,
        b => {
            let (lo, hi) = (edges[b - 1], edges[b]);
            if lo < 0.0 && hi > 0.0 {
                0.0
            } else {
                (lo + hi) / 2.0
            }
        }
    }
}

/// The program in front, its display name and whether Panoram has a learned skill for it.
pub fn for_front() -> Option<(String, PathBuf)> {
    let name = imp::front_program()?;
    let path = fetch(&slug(&name))?;
    Some((name, path))
}

/// Plays the program in front with its skill until `cancel` is set. Keys and buttons are let go
/// whenever it pauses (the game isn't in front) and when it stops.
pub fn play(path: &std::path::Path, cancel: &std::sync::atomic::AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<()> {
    imp::play(path, cancel, ui)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::recorder::{app_name, client_rect, cursor_in, exe_path, title, Grabber};
    use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    pub fn front_program() -> Option<String> {
        let h = unsafe { GetForegroundWindow() };
        if h.is_null() {
            return None;
        }
        let pid = std::process::id();
        let mut owner = 0u32;
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, &mut owner) };
        if owner == pid {
            return None;
        }
        let name = app_name(exe_path(h).as_deref(), &title(h));
        (!name.trim().is_empty()).then_some(name)
    }

    fn key(name: &str) -> Option<Key> {
        // Never the Windows key or anything unnamed.
        if name.starts_with("vk") {
            return None;
        }
        let one = match name {
            "capslock" => "caps_lock",
            other => other,
        };
        crate::hands::parse_combo(one).ok().filter(|k| k.len() == 1).map(|k| k[0])
    }

    fn button(name: &str) -> Option<Button> {
        Some(match name {
            "left" => Button::Left,
            "right" => Button::Right,
            "middle" => Button::Middle,
            "back" => Button::Back,
            "forward" => Button::Forward,
            _ => return None,
        })
    }

    struct Held {
        keys: HashSet<String>,
        buttons: HashSet<String>,
    }

    impl Held {
        fn apply(&mut self, enigo: &mut Enigo, keys: &[String], buttons: &[String]) {
            let want: HashSet<String> = keys.iter().filter(|k| key(k).is_some()).cloned().collect();
            for k in self.keys.difference(&want) {
                let _ = enigo.key(key(k).unwrap(), Direction::Release);
            }
            for k in want.difference(&self.keys) {
                let _ = enigo.key(key(k).unwrap(), Direction::Press);
            }
            self.keys = want;
            let want: HashSet<String> = buttons.iter().filter(|b| button(b).is_some()).cloned().collect();
            for b in self.buttons.difference(&want) {
                let _ = enigo.button(button(b).unwrap(), Direction::Release);
            }
            for b in want.difference(&self.buttons) {
                let _ = enigo.button(button(b).unwrap(), Direction::Press);
            }
            self.buttons = want;
        }

        fn release(&mut self, enigo: &mut Enigo) {
            self.apply(enigo, &[], &[]);
        }
    }

    pub fn play(path: &std::path::Path, cancel: &AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<()> {
        let mut net = Net::load(path)?;
        let m = net.manifest.clone();
        let target = unsafe { GetForegroundWindow() };
        let mut enigo = Enigo::new(&Settings::default()).map_err(|e| anyhow!("can't use the keyboard and mouse: {e}"))?;
        let mut held = Held { keys: HashSet::new(), buttons: HashSet::new() };
        let mut grabber = Grabber::new();
        let step = Duration::from_millis(m.step_ms.clamp(33, 250));
        ui.log(format!("Learned model: {} v{}, a step every {} ms", m.program, m.version, step.as_millis()));
        let (mut steps, mut slow, mut last) = (0u64, 0u64, Instant::now());
        let mut paused = false;
        while !cancel.load(Ordering::Relaxed) {
            let started = Instant::now();
            let front = unsafe { GetForegroundWindow() } == target;
            let rect = if front { client_rect(target) } else { None };
            let Some(rect) = rect else {
                // The game isn't in front: let go of everything and wait for it.
                if !paused {
                    held.release(&mut enigo);
                    net.reset();
                    paused = true;
                    ui.status("Paused: the game isn't in front · say \"stop\" to end");
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            if paused {
                paused = false;
                ui.status("Playing with the learned model · say \"stop\" to end");
            }
            let Some((rgb, _)) = grabber.grab(rect, m.width, m.height) else {
                std::thread::sleep(step);
                continue;
            };
            let s = net.step(&rgb, cursor_in(rect))?;
            held.apply(&mut enigo, &s.keys, &s.buttons);
            // Movement is learned per `move_per_ms`; scaled to the time this step really took.
            let k = last.elapsed().as_millis().clamp(10, 500) as f32 / m.move_per_ms;
            last = Instant::now();
            let (dx, dy) = ((s.dx * k).round() as i32, (s.dy * k).round() as i32);
            if dx != 0 || dy != 0 {
                let _ = enigo.move_mouse(dx, dy, Coordinate::Rel);
            }
            if s.wheel != 0 {
                // The recordings count a wheel turn toward the user as negative.
                let _ = enigo.scroll(-s.wheel, Axis::Vertical);
            }
            steps += 1;
            let took = started.elapsed();
            if took > step {
                slow += 1;
            } else {
                std::thread::sleep(step - took);
            }
        }
        held.release(&mut enigo);
        ui.log(format!("Learned model stopped after {steps} steps ({slow} slower than {} ms)", step.as_millis()));
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn front_program() -> Option<String> {
        None
    }

    pub fn play(_: &std::path::Path, _: &std::sync::atomic::AtomicBool, _: &crate::ui_state::UiHandle) -> Result<()> {
        bail!("learned models only play on Windows for now")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_the_trainer() {
        assert_eq!(slug("Terraria"), "terraria");
        assert_eq!(slug("  Hollow Knight: Silksong!"), "hollow-knight-silksong");
        assert_eq!(slug("日本"), "app");
    }

    #[test]
    fn movement_bins() {
        let e = [-64.0, -24.0, -8.0, -3.0, -0.5, 0.5, 3.0, 8.0, 24.0, 64.0];
        assert_eq!(move_value(&e, 5), 0.0);
        assert_eq!(move_value(&e, 0), -96.0);
        assert_eq!(move_value(&e, 10), 96.0);
        assert_eq!(move_value(&e, 6), 1.75);
    }
}

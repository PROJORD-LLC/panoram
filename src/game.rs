//! projord-game: one fast model that plays any game, steered by the main model.
//!
//! The main model reads the screen, picks the next goal and calls `autoplay` with a short
//! instruction and how long to try. projord-game then plays on this computer with no AI calls: a
//! step every 50 ms from the newest frame, each step giving the next few sub-steps 10 ms apart, so
//! a key or mouse change can go out every 10 ms. It hands back on events, never on a timer of its
//! own. Open-ended play (no `secs`) goes on until the person takes over or says stop, the game
//! leaves the front (play ends at once, so no key reaches another window), or play fails; menus, maps, inventories and death screens are played like the
//! rest of the game, and loading screens are waited through (owner, Dec 27, 2026). A task with an
//! end also hands back when its time is up, the screen stops changing or loading lasts past
//! [`LOADING`], so the main model can judge whether it's done.
//! agent.rs then gives the main model one screenshot and the reason.
//!
//! The model is an ONNX graph run by Panoram's engine (neural/), with the instruction turned into
//! numbers once per instruction ([`instruction`]). It isn't in Panoram's download: it arrives the
//! first time someone asks Pano to play, through the signed model updates (updates.rs
//! `PROJORD_GAME`), and a newer version goes into use only when play next starts. Nothing here waits on
//! a download or a signature while it plays.
//!
//! When a step with the model here takes too long (measured while the game runs, [`fast_enough`]),
//! it plays from Projord's servers instead (game_remote.rs): frames go out, the model's outputs come
//! back, and the keys, mouse, gap filler and hand-backs stay here, through the same door checks.
//!
//! A game that anti-cheat watches is played only after the person's spoken yes
//! (door::ask_to_play_watched), once per game per task; a no holds for the task.

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How a model file starts (the trainer's pack, as for per-program skills).
const MAGIC: &[u8] = b"PANORAM-ONNX1\n";
/// The kind of network this Panoram runs for projord-game.
pub const ARCH: u32 = 4;
/// The instruction's numbers (projord-ai pano_train/game/instruction.py).
pub const TEXT_DIM: usize = 768;
/// The previous sub-step as the model takes it: keys, buttons, left/right bin, up/down bin.
const LAST_DIM: usize = 64;
/// The screen unchanged this long: hand back.
const UNCHANGED: Duration = Duration::from_secs(4);
/// A loading screen is waited through for up to this long.
const LOADING: Duration = Duration::from_secs(30);
/// A window in the game that could buy or send (a checkout or a chat) this long: hand back.
const AWAY: Duration = Duration::from_secs(10);
/// The longest one autoplay call plays.
pub const MAX_SECONDS: f64 = 600.0;
/// Playing from Projord's servers: with no new answer for this many steps the mouse stops, and
/// for this many everything is let go.
const GAP_MOVE: u32 = 3;
const GAP_RELEASE: u32 = 5;
/// No answer from Projord's servers for this long while frames go out: the connection is broken.
const LOST: Duration = Duration::from_secs(5);
/// A step here may take this share of the step time; slower, and play goes to Projord's servers.
const HERE_SHARE: f64 = 0.6;
/// Steps timed to measure this computer (after the first, which fills the earlier frames).
const TIMED_STEPS: usize = 12;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest {
    pub arch: u32,
    pub version: u64,
    /// How the instruction is read: "hashed-v1", or "none" for a model that takes none.
    #[serde(default)]
    pub instruction: String,
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    pub row: usize,
    pub step_ms: u64,
    pub chunk: usize,
    pub chunk_ms: u64,
    pub move_per_ms: f32,
    pub keys: Vec<String>,
    pub buttons: Vec<String>,
    pub x_values: Vec<f32>,
    pub y_values: Vec<f32>,
    #[serde(default)]
    pub states: Vec<String>,
    /// How movement was scaled in training; its `default` turns a bin's value back into pixels.
    #[serde(default)]
    pub move_scale: serde_json::Value,
    /// How freely the mouse bins are sampled (1 when not given, 0 = always the likeliest).
    #[serde(default)]
    pub temperature: Option<f32>,
    /// How each look's answer becomes input with what played before it, as the trainer measured it
    /// (projord-ai student.choose_decoding). A model without one plays with [`Decoding::default`]:
    /// a fresh mouse draw and a fresh "over 50%" for every key each step.
    #[serde(default)]
    pub decoding: Option<Decoding>,
}

/// Decoding settings, in the trainer's terms (projord-ai student.py "Decoding").
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Decoding {
    /// The mouse bin playing stays unless the newly drawn bin's chance beats it by more than this
    /// (natural log of their ratio); none: every step's draw plays.
    #[serde(default)]
    pub mouse_hold: Option<f32>,
    /// A key or button not held goes down when its logit is above this.
    #[serde(default)]
    pub press: f32,
    /// One held stays down until its logit is at or below this.
    #[serde(default)]
    pub release: f32,
}

/// What played before the next look, which the decoding carries on from: the mouse bins and the
/// keys and buttons held in the last sub-step. Empty at the start of play and after a pause.
#[derive(Clone, Debug, Default)]
pub struct Playing {
    bins: Option<(usize, usize)>,
    keys: Vec<bool>,
    buttons: Vec<bool>,
}

impl Manifest {
    /// Whether this Panoram can run a model with this manifest (here, or from Projord's servers).
    pub fn check(&self) -> Result<()> {
        if self.arch != ARCH {
            bail!("made for another version of Panoram");
        }
        let sizes = [self.keys.len(), self.buttons.len(), self.x_values.len(), self.y_values.len()];
        if self.chunk == 0 || self.width == 0 || self.height == 0 || sizes.contains(&0) || sizes.iter().sum::<usize>() != LAST_DIM {
            bail!("the game model's manifest doesn't fit this Panoram");
        }
        Ok(())
    }

    fn scale(&self) -> f32 {
        self.move_scale.get("default").and_then(|v| v.as_f64()).filter(|v| *v > 0.0).map_or(1.0, |v| v as f32)
    }
}

/// A projord-game file's manifest and graph.
fn split(bytes: &[u8]) -> Result<(Manifest, &[u8])> {
    let bad = || anyhow!("not a game model");
    let rest = bytes.strip_prefix(MAGIC).ok_or_else(bad)?;
    let n = u32::from_le_bytes(rest.get(..4).ok_or_else(bad)?.try_into()?) as usize;
    let m: Manifest = serde_json::from_slice(rest.get(4..4 + n).ok_or_else(bad)?)?;
    m.check()?;
    Ok((m, &rest[4 + n..]))
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// The instruction as projord-game's numbers, with no model: each word and each pair of
/// neighbouring words hashed into one of 768 places with a sign, scaled to length 1. Empty is all
/// zeros (no instruction). The trainer's instruction.py does the same.
pub fn instruction(text: &str) -> Vec<f32> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let mut v = vec![0f32; TEXT_DIM];
    let feats = words.iter().map(|w| format!("w:{w}")).chain(words.windows(2).map(|p| format!("b:{} {}", p[0], p[1])));
    for f in feats {
        let h = fnv1a(f.as_bytes());
        v[(h % TEXT_DIM as u64) as usize] += if h >> 63 == 1 { -1.0 } else { 1.0 };
    }
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

/// One 10 ms sub-step: what's held, and the mouse movement in pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubStep {
    pub keys: Vec<String>,
    pub buttons: Vec<String>,
    pub dx: f32,
    pub dy: f32,
}

/// One step's decision: its sub-steps, and the screen the game-state check sees (an index into
/// the manifest's states), when the model has that check.
#[derive(Clone, Debug, Default)]
pub struct Decision {
    pub steps: Vec<SubStep>,
    pub state: Option<usize>,
    /// The mouse moves fast in this step: as fast as the Training Program counts a busy moment
    /// (tester/thin.rs), so play looks again at the next frame.
    pub fast: bool,
}

/// A small, fast random source for sampling the mouse bins.
struct Rng(u64);

impl Rng {
    fn seeded() -> Rng {
        Rng(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1)
    }
}

/// Turns outputs from Projord's servers into decisions, as [`Net`] does for the model run here.
pub struct Picker(Rng, Playing);

impl Picker {
    pub fn new() -> Picker {
        Picker(Rng::seeded(), Playing::default())
    }

    pub fn decide(&mut self, m: &Manifest, out: &HashMap<String, Vec<f32>>) -> Result<Decision> {
        decide(m, out, &mut self.0, &mut self.1).map(|(d, _)| d)
    }

    /// Play starts afresh (after a pause): nothing played before to carry on from.
    pub fn reset(&mut self) {
        self.1 = Playing::default();
    }
}

impl Rng {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// A bin from logits: sampled at `temperature`, or the likeliest at 0.
fn pick(logits: &[f32], temperature: f32, rng: &mut Rng) -> usize {
    let best = logits.iter().enumerate().fold((0, f32::MIN), |b, (i, x)| if *x > b.1 { (i, *x) } else { b });
    if temperature <= 0.0 {
        return best.0;
    }
    let w: Vec<f32> = logits.iter().map(|x| ((x - best.1) / temperature).exp()).collect();
    let mut r = rng.unit() * w.iter().sum::<f32>();
    for (i, x) in w.iter().enumerate() {
        if r < *x {
            return i;
        }
        r -= x;
    }
    best.0
}

/// One bin for a whole step from its sub-steps' logits (`per` numbers each): each sub-step's
/// chances at `temperature`, averaged, then one draw (the likeliest at 0), held for every sub-step.
/// Drawing each 10 ms sub-step on its own shook the view up to 100 times a second; one draw a step
/// turns about as often as a player does (measured Dec 29, 2026). The trainer scores and trains
/// with the same choice (projord-ai student.chosen_bins). With `hold`, the bin playing (`cur`)
/// stays unless the drawn one is clearly likelier ([`hold_bin`]).
fn pick_step(logits: &[f32], per: usize, temperature: f32, rng: &mut Rng, cur: Option<usize>, hold: Option<f32>) -> usize {
    let mean = step_chances(logits, per, temperature);
    // pick() on log chances is a draw in proportion to the chances themselves at temperature 1.
    let logs: Vec<f32> = mean.iter().map(|x| x.max(1e-12).ln()).collect();
    let cand = pick(&logs, if temperature <= 0.0 { 0.0 } else { 1.0 }, rng);
    hold_bin(&mean, cand, cur, hold)
}

/// The step's chances per bin: each sub-step's at `temperature` (1 at 0), averaged.
fn step_chances(logits: &[f32], per: usize, temperature: f32) -> Vec<f32> {
    let n = logits.len() / per.max(1);
    let mut mean = vec![0f32; per];
    for s in logits.chunks(per).take(n) {
        let t = if temperature <= 0.0 { 1.0 } else { temperature };
        let top = s.iter().cloned().fold(f32::MIN, f32::max);
        let w: Vec<f32> = s.iter().map(|x| ((x - top) / t).exp()).collect();
        let sum: f32 = w.iter().sum();
        for (m, x) in mean.iter_mut().zip(&w) {
            *m += x / sum / n as f32;
        }
    }
    mean
}

/// "Hold unless clearly different" (projord-ai student.hold_bin): the drawn bin `cand` plays
/// unless a bin is playing and the log of cand's chance over its chance is at most `hold`.
fn hold_bin(chances: &[f32], cand: usize, cur: Option<usize>, hold: Option<f32>) -> usize {
    match (cur, hold) {
        (Some(c), Some(h)) if c != cand && c < chances.len() => {
            if chances[cand].max(1e-12).ln() - chances[c].max(1e-12).ln() <= h { c } else { cand }
        }
        _ => cand,
    }
}

/// Whether a key is down after a sub-step (projord-ai student.hold_keys): one held stays down while
/// its logit is above `release`, one not held goes down when it's above `press`.
fn pressed(logit: f32, was: bool, d: &Decoding) -> bool {
    if was { logit > d.release } else { logit > d.press }
}

/// Names held in one sub-step (index 0 is "nothing"; a name listed twice, like shift, once).
fn held(v: &[bool], names: &[String]) -> Vec<String> {
    let mut on: Vec<String> = v.iter().zip(names).skip(1).filter(|(x, n)| **x && !n.is_empty()).map(|(_, n)| n.clone()).collect();
    on.sort();
    on.dedup();
    on
}

/// Turns the network's outputs into a decision, and each sub-step as a "last" input (what a look
/// 50 ms later is fed when that sub-step was playing then, as the trainer builds it). `was` is what
/// played before, which the manifest's decoding carries on from; it's left as this decision ends.
fn decide(m: &Manifest, out: &HashMap<String, Vec<f32>>, rng: &mut Rng, was: &mut Playing) -> Result<(Decision, Vec<Vec<f32>>)> {
    let get = |name: &str, per: usize| -> Result<&Vec<f32>> {
        let v = out.get(name).ok_or_else(|| anyhow!("the game model has no {name} output"))?;
        if v.len() != m.chunk * per {
            bail!("the game model's {name} output is {} numbers, not {}", v.len(), m.chunk * per);
        }
        Ok(v)
    };
    let (nk, nb, nx, ny) = (m.keys.len(), m.buttons.len(), m.x_values.len(), m.y_values.len());
    let (keys, buttons, dx, dy) = (get("keys", nk)?, get("buttons", nb)?, get("dx", nx)?, get("dy", ny)?);
    let t = m.temperature.unwrap_or(1.0);
    // A bin's value is movement per `move_per_ms` in training's common scale: back to pixels for
    // one sub-step.
    let k = m.chunk_ms as f32 / m.move_per_ms.max(1.0) / m.scale();
    let mut steps = Vec::with_capacity(m.chunk);
    let mut lasts = Vec::with_capacity(m.chunk);
    let dec = m.decoding.clone().unwrap_or_default();
    let (cx, cy) = (was.bins.map(|b| b.0), was.bins.map(|b| b.1));
    let (xb, yb) = (pick_step(&dx, nx, t, rng, cx, dec.mouse_hold), pick_step(&dy, ny, t, rng, cy, dec.mouse_hold));
    was.bins = Some((xb, yb));
    was.keys.resize(nk, false);
    was.buttons.resize(nb, false);
    for j in 0..m.chunk {
        let kv = &keys[j * nk..(j + 1) * nk];
        let bv = &buttons[j * nb..(j + 1) * nb];
        for (i, x) in kv.iter().enumerate() {
            was.keys[i] = i > 0 && pressed(*x, was.keys[i], &dec);
        }
        for (i, x) in bv.iter().enumerate() {
            was.buttons[i] = i > 0 && pressed(*x, was.buttons[i], &dec);
        }
        let mut last = vec![0f32; LAST_DIM];
        for (i, on) in was.keys.iter().enumerate() {
            last[i] = *on as u8 as f32;
        }
        for (i, on) in was.buttons.iter().enumerate() {
            last[nk + i] = *on as u8 as f32;
        }
        last[nk + nb + xb] = 1.0;
        last[nk + nb + nx + yb] = 1.0;
        lasts.push(last);
        steps.push(SubStep { keys: held(&was.keys, &m.keys), buttons: held(&was.buttons, &m.buttons), dx: m.x_values[xb] * k, dy: m.y_values[yb] * k });
    }
    let state = match out.get("state") {
        Some(v) if !m.states.is_empty() && v.len() == m.states.len() => Some(pick(v, 0.0, rng)),
        _ => None,
    };
    let fast = (m.x_values[xb].abs() as f64).max(m.y_values[yb].abs() as f64) >= crate::tester::thin::FAST_MOUSE;
    Ok((Decision { steps, state, fast }, lasts))
}

/// The network, run by Panoram's engine.
pub struct Net {
    pub manifest: Manifest,
    engine: crate::neural::Engine,
    /// Earlier frames' rows, with when each was taken (ms): a look reads the newest at or before
    /// each step_ms back, as the trainer does (student.history), however often play looks.
    history: std::collections::VecDeque<(f64, Vec<f32>)>,
    /// Each look's plan as "last" rows per sub-step, from when it was made: a look is fed the
    /// sub-step that was playing step_ms before it (student.before), a newer plan replacing the
    /// rest of an older one.
    plans: std::collections::VecDeque<(f64, Vec<Vec<f32>>)>,
    /// The clock [`Net::step`] keeps for callers with no time of their own: a step_ms a call.
    clock: f64,
    said: Option<String>,
    text: Vec<f32>,
    rng: Rng,
    /// What played before the next look (the decoding carries on from it).
    playing: Playing,
}

impl Net {
    pub fn load(path: &Path) -> Result<Net> {
        let bytes = crate::own_models::read(path).with_context(|| format!("reading {}", path.display()))?;
        let (manifest, graph) = split(&bytes)?;
        let engine = crate::neural::Engine::load(graph)?;
        Ok(Net { manifest, engine, history: Default::default(), plans: Default::default(), clock: 0.0, said: None, text: vec![0.0; TEXT_DIM], rng: Rng::seeded(), playing: Playing::default() })
    }

    pub fn describe(&self) -> String {
        self.engine.describe()
    }

    /// A new instruction: its numbers are worked out here, once, not every step.
    pub fn set_instruction(&mut self, text: &str) {
        if self.said.as_deref() != Some(text) {
            self.said = Some(text.to_string());
            self.text = if self.manifest.instruction == "none" { vec![0.0; TEXT_DIM] } else { instruction(text) };
        }
    }

    /// Forgets earlier frames and the last action (a new start, or after a pause).
    pub fn reset(&mut self) {
        self.history.clear();
        self.plans.clear();
        self.clock = 0.0;
        self.playing = Playing::default();
    }

    fn run(&mut self, rgb: &[u8], past: &[f32], last: &[f32]) -> Result<HashMap<String, Vec<f32>>> {
        self.engine.run_pictures(&[("frame", rgb)], &[("past", past), ("instruction", &self.text), ("last", last)])
    }

    /// One step from the newest frame (width x height x 3 bytes), step_ms after the one before.
    pub fn step(&mut self, rgb: &[u8]) -> Result<Decision> {
        let at = if self.history.is_empty() { 0.0 } else { self.clock + self.manifest.step_ms as f64 };
        self.step_at(rgb, at)
    }

    /// One look at the newest frame, taken at `at` (ms, on any clock that only goes forward).
    pub fn step_at(&mut self, rgb: &[u8], at: f64) -> Result<Decision> {
        let (w, h, frames, row) = (self.manifest.width, self.manifest.height, self.manifest.frames, self.manifest.row);
        if rgb.len() != (w * h * 3) as usize {
            bail!("frame is {} bytes, not {w}x{h}", rgb.len());
        }
        self.clock = at;
        let step = self.manifest.step_ms as f64;
        let keep = frames.saturating_sub(1);
        let row_of = |out: &HashMap<String, Vec<f32>>| out.get("row").filter(|r| r.len() == row).cloned().ok_or_else(|| anyhow!("the game model has no row output of {row}"));
        // At the start the first frame stands in for the earlier ones.
        if self.history.is_empty() && keep > 0 {
            let out = self.run(rgb, &vec![0.0; keep * row], &vec![0.0; LAST_DIM])?;
            self.history.push_back((at, row_of(&out)?));
        }
        let mut past = Vec::with_capacity(keep * row);
        for k in (1..=keep).rev() {
            let back = at - step * k as f64 + 1e-6;
            let r = self.history.iter().rev().find(|(t, _)| *t <= back).or(self.history.front()).map(|(_, r)| r.clone()).unwrap_or_default();
            past.extend(r);
        }
        let last = earlier_plan(&self.plans, at - step, self.manifest.chunk_ms as f64);
        let out = self.run(rgb, &past, &last)?;
        if keep > 0 {
            if self.history.back().is_some_and(|(t, _)| *t >= at) {
                self.history.pop_back();
            }
            self.history.push_back((at, row_of(&out)?));
            // The newest row at or before the oldest look back stays; older ones go.
            let oldest = at - step * keep as f64;
            while self.history.len() > 1 && self.history[1].0 <= oldest {
                self.history.pop_front();
            }
        }
        let (d, lasts) = decide(&self.manifest, &out, &mut self.rng, &mut self.playing)?;
        self.plans.push_back((at, lasts));
        while self.plans.len() > 1 && self.plans[1].0 <= at - step {
            self.plans.pop_front();
        }
        Ok(d)
    }
}

/// The "last" row for a look whose time minus step_ms is `at`: the sub-step of the newest plan made
/// at or before `at` that was playing then; zeros when no plan is that old (play just started).
fn earlier_plan(plans: &std::collections::VecDeque<(f64, Vec<Vec<f32>>)>, at: f64, chunk_ms: f64) -> Vec<f32> {
    match plans.iter().rev().find(|(t, _)| *t <= at + 1e-6) {
        Some((t, rows)) if !rows.is_empty() => {
            let j = (((at - t) / chunk_ms.max(1.0)).floor().max(0.0) as usize).min(rows.len() - 1);
            rows[j].clone()
        }
        _ => vec![0.0; LAST_DIM],
    }
}

/// The most looks a second play takes (the screen stream's rate): the trainer's looks are never
/// closer than this either (projord-ai convert.LOOK_MIN_MS).
const LOOKS_A_SECOND: u32 = 120;

/// The kind of network the gap filler is.
pub const FILLER_ARCH: u32 = 5;

#[derive(Clone, Debug, Deserialize)]
pub struct FillerManifest {
    pub arch: u32,
    pub version: u64,
    pub chunk: usize,
    pub chunk_ms: u64,
    pub recent: usize,
    pub view: usize,
}

/// projord-game's gap filler: a tiny network run on the processor between projord-game's steps.
/// Each time something happens (a new frame on screen, a sub-step's tick) it gives the mouse's
/// speed until the next one, carrying on the chunk projord-game chose; it never picks keys or a
/// new action, and the next step's decision replaces whatever it was doing.
pub struct Filler {
    pub manifest: FillerManifest,
    engine: crate::neural::Engine,
}

impl Filler {
    pub fn load(path: &Path) -> Result<Filler> {
        let bytes = crate::own_models::read(path).with_context(|| format!("reading {}", path.display()))?;
        let bad = || anyhow!("not a gap filler");
        let rest = bytes.strip_prefix(MAGIC).ok_or_else(bad)?;
        let n = u32::from_le_bytes(rest.get(..4).ok_or_else(bad)?.try_into()?) as usize;
        let manifest: FillerManifest = serde_json::from_slice(rest.get(4..4 + n).ok_or_else(bad)?)?;
        if manifest.arch != FILLER_ARCH || manifest.chunk == 0 || manifest.chunk_ms == 0 {
            bail!("the gap filler doesn't fit this Panoram");
        }
        let engine = crate::neural::Engine::load_cpu(&rest[4 + n..])?;
        Ok(Filler { manifest, engine })
    }

    pub fn describe(&self) -> String {
        self.engine.describe()
    }

    /// The mouse's speed in pixels a millisecond. `plan`: the chunk's sub-steps as pixels a
    /// millisecond; `since_step`, `since_move`: milliseconds since the step began and since the
    /// last move; `recent`: the last moves (pixels a millisecond, oldest first); `view`: the
    /// screen's change since the step's frame (zeros when not measured).
    pub fn speed(&mut self, plan: &[(f32, f32)], since_step: f32, since_move: f32, recent: &[(f32, f32)], view: &[f32]) -> Result<(f32, f32)> {
        let m = &self.manifest;
        let mut p = vec![0f32; m.chunk * 2];
        for (i, (x, y)) in plan.iter().take(m.chunk).enumerate() {
            p[2 * i] = *x;
            p[2 * i + 1] = *y;
        }
        let mut r = vec![0f32; m.recent * 2];
        let skip = m.recent.saturating_sub(recent.len());
        for (i, (x, y)) in recent.iter().rev().take(m.recent).rev().enumerate() {
            r[2 * (skip + i)] = *x;
            r[2 * (skip + i) + 1] = *y;
        }
        let mut v = vec![0f32; m.view * m.view];
        for (o, x) in v.iter_mut().zip(view) {
            *o = *x;
        }
        let at = [since_step / 50.0, since_move / 50.0];
        let out = self.engine.run_pictures(&[], &[("plan", &p), ("at", &at), ("recent", &r), ("view", &v)])?;
        match out.get("move").map(|v| v.as_slice()) {
            Some([x, y]) if x.is_finite() && y.is_finite() => Ok((*x, *y)),
            _ => bail!("the gap filler gave no move"),
        }
    }
}

/// The gap filler in use, loaded once like the model.
static FILLER: Mutex<Option<(PathBuf, Filler)>> = Mutex::new(None);

/// The gap filler's file, if it's on this computer; a new version is taken here with the model's.
pub fn filler() -> Option<PathBuf> {
    crate::updates::file(&crate::updates::PROJORD_GAME_FILLER, "filler.bin")
}

/// The game projord-game is playing now, and what it was told to do.
static NOW: Mutex<Option<(String, String)>> = Mutex::new(None);

/// While projord-game plays: the game and its instruction, so a question asked meanwhile is
/// answered knowing them (engine.rs).
pub fn now_playing() -> Option<String> {
    let now = NOW.lock().ok()?;
    now.as_ref().map(|(game, said)| if said.is_empty() { game.clone() } else { format!("{game}, told \"{said}\"") })
}

/// Clears [`NOW`] when play ends, however it ends.
struct Now;

impl Now {
    fn start(game: &str, said: &str) -> Now {
        if let Ok(mut n) = NOW.lock() {
            *n = Some((game.to_string(), said.to_string()));
        }
        Now
    }
}

impl Drop for Now {
    fn drop(&mut self) {
        if let Ok(mut n) = NOW.lock() {
            *n = None;
        }
    }
}

/// The model in use, loaded once and kept between autoplay calls; a new file loads again.
static LOADED: Mutex<Option<(PathBuf, Net)>> = Mutex::new(None);

/// The model file in use, if projord-game is on this computer. A newly downloaded version is
/// taken here, at the start of play, never during it.
pub fn model() -> Option<PathBuf> {
    crate::updates::take(&crate::updates::PROJORD_GAME);
    crate::updates::take(&crate::updates::PROJORD_GAME_FILLER);
    crate::updates::file(&crate::updates::PROJORD_GAME, "model.bin")
}

/// Why play handed back.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    TimeUp,
    /// The user's new words for this task (task_tell): the main model reads them and steers.
    Told,
    Unchanged,
    Screen(String),
    NotInFront,
    Stopped,
    TookOver,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct HandBack {
    pub why: Why,
    pub played: Duration,
    pub steps: u64,
    /// Steps that took longer than the step time.
    pub slow: u64,
    /// Where it played, when that's worth saying (Projord's servers, or here although slow).
    pub place: String,
}

impl HandBack {
    /// What happened, for the main model.
    pub fn words(&self) -> String {
        let why = match &self.why {
            Why::TimeUp => "the time you gave is up".to_string(),
            Why::Told => "new words came for this task".to_string(),
            Why::Unchanged => format!("the screen stopped changing for {} s", UNCHANGED.as_secs()),
            Why::Screen(s) => format!("its game-state check saw a {s} screen"),
            Why::NotInFront => "the game left the front".to_string(),
            Why::Stopped => "the user stopped it".to_string(),
            Why::TookOver => "the user took over the keyboard or mouse".to_string(),
            Why::Failed(e) => format!("it failed: {e}"),
        };
        let place = if self.place.is_empty() { String::new() } else { format!(" {}", self.place) };
        format!("projord-game played for {:.1} s and handed back: {why}.{place}", self.played.as_secs_f64())
    }
}

/// The game to play: its window, process id, file name and display name.
pub struct Target {
    pub window: crate::tester::os::Wid,
    pub pid: u32,
    pub stem: String,
    pub name: String,
}

/// The window in front as the game to play, when it isn't Panoram's own.
pub fn target() -> Option<Target> {
    use crate::tester::os;
    let w = os::front();
    if w == 0 {
        return None;
    }
    let pid = os::pid(w);
    if pid == std::process::id() {
        return None;
    }
    let exe = os::exe_path(w);
    let name = os::app_name(exe.as_deref(), &os::title(w));
    Some(Target { window: w, pid, stem: os::stem(exe.as_deref()), name })
}

/// Per task: games the person answered about playing although anti-cheat watches them (process
/// id, yes).
static WATCHED: crate::lanes::Scoped<Vec<(u32, bool)>> = crate::lanes::Scoped::new();

/// Whether projord-game may play this game. Anti-cheat found means asking first, once per game
/// per task; Err says why not.
pub fn may_play(t: &Target) -> Result<()> {
    let Some(found) = crate::ingame::anti_cheat_in(t.pid, &t.stem) else { return Ok(()) };
    if let Some(yes) = WATCHED.with(|w| w.iter().find(|(p, _)| *p == t.pid).map(|(_, y)| *y)) {
        return if yes { Ok(()) } else { Err(anyhow!("the user said no to playing {} with its anti-cheat ({found})", t.name)) };
    }
    let asked = crate::door::ask_to_play_watched(&t.name, &found);
    WATCHED.with(|w| w.push((t.pid, asked.is_ok())));
    asked
}

/// A step's time with the model here, measured once per model version and engine while a game
/// runs (the game shares the card), and measured again after play here ran slow.
static MEASURED: Mutex<Option<(u64, String, Duration)>> = Mutex::new(None);

/// Whether a step that takes `took` is quick enough to play here: within [`HERE_SHARE`] of the
/// step, leaving the rest for taking the frame and pressing.
pub fn fast_enough(took: Duration, step_ms: u64) -> bool {
    took.as_secs_f64() * 1000.0 <= HERE_SHARE * step_ms as f64
}

/// The middle of [`TIMED_STEPS`] step times with the model here, on a made-up frame.
fn time_steps(net: &mut Net) -> Result<Duration> {
    let (w, h) = (net.manifest.width as usize, net.manifest.height as usize);
    let rgb: Vec<u8> = (0..w * h * 3).map(|i| ((i * 31) % 251) as u8).collect();
    net.reset();
    net.step(&rgb)?;
    let mut took = Vec::with_capacity(TIMED_STEPS);
    for _ in 0..TIMED_STEPS {
        let t = Instant::now();
        net.step(&rgb)?;
        took.push(t.elapsed());
    }
    net.reset();
    took.sort();
    Ok(took[took.len() / 2])
}

/// This computer's step time for `net`, from the last measurement when it still applies.
fn step_time(net: &mut Net, ui: &crate::ui_state::UiHandle) -> Option<Duration> {
    let engine = net.describe();
    let mut slot = MEASURED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((v, e, took)) = slot.as_ref() {
        if *v == net.manifest.version && *e == engine {
            return Some(*took);
        }
    }
    let took = time_steps(net).ok()?;
    ui.log(format!("projord-game: a step takes {:.1} ms on the {engine} (the step is {} ms)", took.as_secs_f64() * 1000.0, net.manifest.step_ms));
    *slot = Some((net.manifest.version, engine, took));
    Some(took)
}

/// Plays the game `t` with projord-game following `instruction`, for up to `secs` seconds when
/// given (a task with an end) or with no limit (open-ended play), until a hand-back event. Keys
/// and buttons are let go whenever it pauses and when it ends.
///
/// Where it plays comes from a measurement: when a step with the model here takes too long, it
/// plays from Projord's servers (game_remote.rs) with a signed-in account and usage or
/// credits left; when they can't be used, it plays here anyway and says why.
pub fn play(path: &Path, instruction: &str, secs: Option<f64>, t: &Target, cancel: &AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<HandBack> {
    if !crate::input_gate::allowed() {
        bail!("the keyboard and mouse aren't used under tests");
    }
    let mut slot = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_none_or(|(p, _)| p != path) {
        *slot = None;
        let net = Net::load(path)?;
        ui.log(format!("projord-game v{} runs on the {}", net.manifest.version, net.describe()));
        *slot = Some((path.to_path_buf(), net));
    }
    let Some((_, net)) = slot.as_mut() else { bail!("projord-game didn't load") };
    // The gap filler, when it's here and loads; without it the chunk plays as chosen.
    let mut gap = FILLER.lock().unwrap_or_else(|e| e.into_inner());
    match filler() {
        Some(f) if gap.as_ref().is_none_or(|(p, _)| *p != f) => {
            *gap = Filler::load(&f).ok().map(|x| (f, x));
            if let Some((_, x)) = gap.as_ref() {
                ui.log(format!("projord-game's gap filler v{} runs on the {}", x.manifest.version, x.describe()));
            }
        }
        None => *gap = None,
        _ => {}
    }
    net.reset();
    net.set_instruction(instruction);
    // The game keeps the card awake; what it presses is its own (actor.rs) and the Training
    // Program leaves it out.
    let _playing = crate::neural::awake::Playing::start();
    let _marked = crate::skill::Marked::new(instruction);
    let _now = Now::start(&t.name, instruction);
    // Each step names the version that played it (the trainer learns from a take-over only when
    // it's the version being improved).
    let actor = crate::actor::for_skill_version("projord-game", net.manifest.version);
    let acting = crate::actor::acting(actor.clone());
    if let Some(task) = crate::actor::running_task() {
        crate::actor::note_task_actor(task, &actor);
    }
    let secs = secs.map(|s| s.clamp(1.0, MAX_SECONDS));
    let took = step_time(net, ui);
    let mut place = String::new();
    let remote = match took {
        Some(took) if !fast_enough(took, net.manifest.step_ms) => match crate::game_remote::Remote::open(instruction) {
            Ok(r) => {
                ui.log(format!("projord-game plays from Projord's servers ({}), v{}", r.cloud(), r.manifest.version));
                acting.set(crate::actor::for_skill_version("projord-game", r.manifest.version));
                Some(r)
            }
            Err(e) => {
                ui.log(format!("projord-game can't play from Projord's servers: {e:#}"));
                place = format!(
                    "It played on this computer, where a step takes {:.0} ms of the {} ms it has, because it couldn't play from Projord's servers: {e:#}.",
                    took.as_secs_f64() * 1000.0,
                    net.manifest.step_ms
                );
                None
            }
        },
        _ => None,
    };
    let out = match remote {
        Some(mut r) => {
            let out = imp::run_remote(&mut r, gap.as_mut().map(|(_, f)| f), secs, t, cancel, ui);
            r.finish();
            out.map(|b| HandBack { place: "It played from Projord's servers, since this computer's graphics card is too slow for it.".into(), ..b })
        }
        None => {
            let out = imp::run(net, gap.as_mut().map(|(_, f)| f), secs, t, cancel, ui);
            // Play here ran slow (the game took more of the card than when measured): measured
            // again next time.
            if out.as_ref().is_ok_and(|b| b.steps >= 20 && b.slow * 4 > b.steps) {
                *MEASURED.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            out.map(|b| HandBack { place, ..b })
        }
    };
    drop(acting);
    out
}

/// What changes from the keys `held` to the keys a sub-step wants down: (keys to let go, keys to
/// put down), each sorted. A key in both stays down untouched, so a hold is one key-down however
/// many sub-steps it lasts, and keys held stay down while others go down and up beside them (hold
/// W and tap space; hold shift while pressing A). A tap is a key down for a sub-step or two.
pub(crate) fn key_changes(held: &std::collections::HashSet<String>, want: &std::collections::HashSet<String>) -> (Vec<String>, Vec<String>) {
    let mut up: Vec<String> = held.difference(want).cloned().collect();
    let mut down: Vec<String> = want.difference(held).cloned().collect();
    up.sort();
    down.sort();
    (up, down)
}

mod imp {
    use super::*;
    use crate::tester::os;
    use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse};
    use std::collections::HashSet;

    fn key(name: &str) -> Option<Key> {
        if !crate::skill::key_allowed(name) {
            return None;
        }
        crate::hands::parse_combo(name).ok().filter(|k| k.len() == 1).map(|k| k[0])
    }

    fn button(name: &str) -> Option<Button> {
        Some(match name {
            "left" => Button::Left,
            "right" => Button::Right,
            "middle" => Button::Middle,
            _ => return None,
        })
    }

    /// What's held now, so only changes are sent.
    #[derive(Default)]
    struct Held {
        keys: HashSet<String>,
        buttons: HashSet<String>,
    }

    impl Held {
        /// Whether a look starts a busy moment: its plan changes what's held now, or what's held
        /// changes from one sub-step to the next (tester/thin.rs's busy step, for the model's play).
        fn changes(&self, d: &Decision) -> bool {
            let as_set = |v: &[String]| v.iter().cloned().collect::<HashSet<String>>();
            let mut before = (self.keys.clone(), self.buttons.clone());
            for s in &d.steps {
                let now = (as_set(&s.keys), as_set(&s.buttons));
                if now != before {
                    return true;
                }
                before = now;
            }
            false
        }

        fn apply(&mut self, enigo: &mut Enigo, keys: &[String], buttons: &[String]) {
            let mut want: HashSet<String> = keys.iter().filter(|k| key(k).is_some()).cloned().collect();
            crate::skill::drop_window_shortcuts(&mut want);
            let (up, down) = key_changes(&self.keys, &want);
            for k in &up {
                let _ = enigo.key(key(k).unwrap(), Direction::Release);
                self.keys.remove(k);
            }
            // A new key goes down only where the door lets a model press (door::fast_key_press_ok):
            // never into a password field, nor where a click would buy or send. Keys already held
            // stay held; a refused one is tried again at the next sub-step.
            if !down.is_empty() && crate::door::fast_key_press_ok(enigo.location().ok()) {
                for k in down {
                    let _ = enigo.key(key(&k).unwrap(), Direction::Press);
                    self.keys.insert(k);
                }
            }
            let want: HashSet<String> = buttons.iter().filter(|b| button(b).is_some()).cloned().collect();
            for b in self.buttons.difference(&want) {
                let _ = enigo.button(button(b).unwrap(), Direction::Release);
            }
            let mut kept: HashSet<String> = self.buttons.intersection(&want).cloned().collect();
            let new: Vec<&String> = want.difference(&self.buttons).collect();
            // A click lands only where door::fast_press_ok allows (never on a purchase button).
            if !new.is_empty() && enigo.location().ok().is_some_and(crate::door::fast_press_ok) {
                for b in new {
                    let _ = enigo.button(button(b).unwrap(), Direction::Press);
                    kept.insert(b.clone());
                }
            }
            self.buttons = kept;
        }

        fn release(&mut self, enigo: &mut Enigo) {
            self.apply(enigo, &[], &[]);
        }
    }

    /// Mouse movement at a speed, sent as whole pixels with the rest carried over.
    struct Mover {
        carry: (f32, f32),
        at: Instant,
        /// The speeds sent, as pixels a millisecond, newest last, for the gap filler.
        recent: Vec<(f32, f32)>,
    }

    impl Mover {
        /// Moves the mouse at `speed` (pixels a millisecond) for the time since the last move, at
        /// most `longest` milliseconds' worth.
        fn go(&mut self, speed: (f32, f32), longest: f32, enigo: &mut Enigo) {
            let dt = (self.at.elapsed().as_secs_f32() * 1000.0).min(longest);
            self.at = Instant::now();
            if dt <= 0.0 {
                return;
            }
            self.carry.0 += speed.0 * dt;
            self.carry.1 += speed.1 * dt;
            let (mx, my) = (self.carry.0.trunc() as i32, self.carry.1.trunc() as i32);
            if mx != 0 || my != 0 {
                self.carry.0 -= mx as f32;
                self.carry.1 -= my as f32;
                let _ = enigo.move_mouse(mx, my, Coordinate::Rel);
            }
            self.recent.push(speed);
            if self.recent.len() > 16 {
                self.recent.remove(0);
            }
        }
    }

    /// Waits until `at` (the sub-step clock); false when stopped.
    fn until(at: Instant, cancel: &AtomicBool) -> bool {
        let now = Instant::now();
        if at > now {
            std::thread::sleep(at - now);
        }
        !cancel.load(Ordering::Relaxed)
    }

    /// What both ways of playing watch the same way: the game's window, the screen changing, and
    /// the model's game-state check.
    struct Watch {
        /// The window's title as last judged, and whether it reads as a checkout, payment, mail or
        /// chat window (a browser game's tab can turn into one). Judged again only when it changes.
        judged: Option<(String, bool)>,
        seen: Option<Vec<u8>>,
        changed_at: Instant,
        /// When the current loading screen began.
        loading: Option<Instant>,
        away: Option<Instant>,
        /// Open-ended play: a still screen or a long load never hands back.
        open: bool,
    }

    /// What one decision's game-state check means for play.
    enum Screen {
        Play,
        /// A loading screen not yet long enough to hand back: keys let go, play waits.
        Wait,
        Back(Why),
    }

    impl Watch {
        fn new(open: bool) -> Watch {
            Watch { judged: None, seen: None, changed_at: Instant::now(), loading: None, away: None, open }
        }

        /// The game's picture area when it's in front and its window can't buy or send; else None
        /// and whether that's because the window reads as one that could.
        fn rect(&mut self, t: &Target) -> (Option<os::Rect>, bool) {
            let front = os::front() == t.window;
            let careful = front && {
                let title = os::title(t.window);
                if self.judged.as_ref().is_none_or(|(was, _)| *was != title) {
                    let window = format!("{} \u{2014} {title}", t.name);
                    self.judged = Some((title, crate::screen_guard::player_blocked(&window).is_some()));
                }
                self.judged.as_ref().is_some_and(|(_, b)| *b)
            };
            (if front && !careful { os::client_rect(t.window) } else { None }, careful)
        }

        /// The game isn't in front: hands back at once, so no key can reach another window
        /// (owner, Dec 28, 2026). Its window reads as a checkout or a chat: pauses, and hands back
        /// once that has lasted [`AWAY`].
        fn paused(&mut self, careful: bool, ui: &crate::ui_state::UiHandle) -> Option<Why> {
            if !careful {
                return Some(Why::NotInFront);
            }
            let since = *self.away.get_or_insert_with(|| {
                ui.status("Paused: this window could buy or send · stop me anytime");
                Instant::now()
            });
            (since.elapsed() >= AWAY).then_some(Why::NotInFront)
        }

        fn playing(&mut self, ui: &crate::ui_state::UiHandle) {
            if self.away.take().is_some() {
                ui.status("Playing · stop me anytime");
                self.changed_at = Instant::now();
            }
        }

        /// A new frame: in a task with an end, hands back once the screen hasn't changed for
        /// [`UNCHANGED`].
        fn frame(&mut self, rgb: &[u8]) -> Option<Why> {
            match &self.seen {
                Some(p) if crate::recorder::change(p, rgb) < 1.5 => (!self.open && self.changed_at.elapsed() >= UNCHANGED).then_some(Why::Unchanged),
                _ => {
                    self.changed_at = Instant::now();
                    self.seen = Some(rgb.to_vec());
                    None
                }
            }
        }

        /// The game-state check: a loading screen is waited through with the keys let go (in a task
        /// with an end, for up to [`LOADING`]); every other screen (menus, maps, inventories, death)
        /// is played.
        fn screen(&mut self, d: &Decision, m: &Manifest) -> Screen {
            let Some(s) = d.state.filter(|s| m.states.get(*s).is_some_and(|n| n == "loading")) else {
                self.loading = None;
                return Screen::Play;
            };
            let since = *self.loading.get_or_insert_with(Instant::now);
            if !self.open && since.elapsed() >= LOADING {
                Screen::Back(Why::Screen(m.states[s].clone()))
            } else {
                Screen::Wait
            }
        }
    }

    /// Why play stopped when asked to or taken over.
    fn stopped() -> Why {
        if crate::takeover::taking_over() {
            Why::TookOver
        } else {
            Why::Stopped
        }
    }

    /// Plays the model here. It looks at the screen every step_ms while play is calm, and at every
    /// new frame while it's busy (owner, Dec 29, 2026: more pictures where play is busy): from a
    /// look that changes what's held, presses something or moves the mouse fast, until AFTER_MS
    /// after the last such look, as the Training Program keeps every frame around busy moments
    /// (tester/thin.rs) and the trainer learns a look at each. Each look's plan replaces the rest
    /// of the one before. Looks are never closer than twice the time one takes, so a slow
    /// computer looks less often, never falls behind. Between looks, each new frame runs the gap
    /// filler once.
    pub fn run(net: &mut Net, mut filler: Option<&mut Filler>, secs: Option<f64>, t: &Target, cancel: &AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<HandBack> {
        if !crate::input_gate::allowed() {
            bail!("the keyboard and mouse aren't used under tests");
        }
        let m = net.manifest.clone();
        let mut enigo = Enigo::new(&crate::actor::enigo_settings()).map_err(|e| anyhow!("can't use the keyboard and mouse: {e}"))?;
        let mut held = Held::default();
        let mut grabber = crate::recorder::Grabber::at(LOOKS_A_SECOND);
        let step = Duration::from_millis(m.step_ms.clamp(10, 250));
        let sub = Duration::from_millis(m.chunk_ms.clamp(1, 250));
        let after = Duration::from_secs_f64(crate::tester::thin::AFTER_MS / 1000.0);
        let started = Instant::now();
        let end = secs.map(|s| started + Duration::from_secs_f64(s));
        let (mut steps, mut slow) = (0u64, 0u64);
        let mut mover = Mover { carry: (0.0, 0.0), at: Instant::now(), recent: vec![] };
        let mut watch = Watch::new(secs.is_none());
        let mut busy_until = Instant::now();
        ui.status("Playing · stop me anytime");
        let why = loop {
            if cancel.load(Ordering::Relaxed) {
                break stopped();
            }
            if end.is_some_and(|e| Instant::now() >= e) {
                break Why::TimeUp;
            }
            if crate::lanes::told_waiting() {
                break Why::Told;
            }
            let (rect, careful) = watch.rect(t);
            let Some(rect) = rect else {
                // Let go of everything and wait.
                held.release(&mut enigo);
                if let Some(why) = watch.paused(careful, ui) {
                    break why;
                }
                // Woken by the screen's next picture, or a fifth of a second.
                if !grabber.wait(Duration::from_millis(200)) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                grabber.skip();
                net.reset();
                continue;
            };
            watch.playing(ui);
            let Some((rgb, _)) = grabber.grab(rect, m.width, m.height) else {
                if !grabber.wait(step) {
                    std::thread::sleep(sub);
                }
                continue;
            };
            if let Some(why) = watch.frame(&rgb) {
                break why;
            }
            let began = Instant::now();
            let d = match net.step_at(&rgb, started.elapsed().as_secs_f64() * 1000.0) {
                Ok(d) => d,
                Err(e) => break Why::Failed(format!("{e:#}")),
            };
            let gap = (began.elapsed() * 2).max(Duration::from_millis(1));
            steps += 1;
            match watch.screen(&d, &m) {
                Screen::Back(why) => break why,
                Screen::Wait => {
                    held.release(&mut enigo);
                    until(began + step, cancel);
                    grabber.skip();
                    continue;
                }
                Screen::Play => {}
            }
            if d.fast || held.changes(&d) {
                busy_until = Instant::now() + after;
            }
            // The plan's movement as pixels a millisecond. Without the gap filler the mouse moves
            // at the plan's even speed: recordings log movement about once per video frame, so the
            // sub-steps come in bursts that would look jerky if sent as they are.
            let ms = m.chunk_ms.max(1) as f32;
            let plan: Vec<(f32, f32)> = d.steps.iter().map(|s| (s.dx / ms, s.dy / ms)).collect();
            let n = plan.len().max(1) as f32;
            let even = (plan.iter().map(|p| p.0).sum::<f32>() / n, plan.iter().map(|p| p.1).sum::<f32>() / n);
            let mut speed = even;
            // Each sub-step at its own tick, then the step's end. In between, each new frame is
            // taken once: while busy (and a look's twice its time since) it ends the plan for the
            // next look; otherwise it runs the gap filler, which sets the speed until the next.
            let mut look_again = false;
            'plan: for j in 0..=d.steps.len() {
                let tick = began + sub * j as u32;
                loop {
                    let now = Instant::now();
                    if now >= tick || cancel.load(Ordering::Relaxed) || !grabber.wait(tick - now) {
                        break;
                    }
                    if Instant::now() < busy_until && began.elapsed() >= gap {
                        look_again = true;
                        break 'plan;
                    }
                    grabber.skip();
                    if let Some(f) = filler.as_deref_mut() {
                        let since_step = began.elapsed().as_secs_f32() * 1000.0;
                        let since_move = mover.at.elapsed().as_secs_f32() * 1000.0;
                        if let Ok(v) = f.speed(&plan, since_step, since_move, &mover.recent, &[]) {
                            mover.go(speed, ms * 2.0, &mut enigo);
                            speed = v;
                        }
                    }
                }
                if !until(tick, cancel) {
                    break 'plan;
                }
                // With no screen stream (Linux copies each frame), busy play looks again at a tick.
                if j > 0 && !grabber.streaming() && Instant::now() < busy_until && began.elapsed() >= gap {
                    look_again = true;
                    break 'plan;
                }
                let Some(s) = d.steps.get(j) else { break };
                held.apply(&mut enigo, &s.keys, &s.buttons);
                mover.go(speed, ms * 2.0, &mut enigo);
                if let Some(f) = filler.as_deref_mut() {
                    let since_step = began.elapsed().as_secs_f32() * 1000.0;
                    speed = f.speed(&plan, since_step, 0.0, &mover.recent, &[]).unwrap_or(even);
                }
            }
            if !look_again && began.elapsed() > step + sub {
                slow += 1;
            }
        };
        held.release(&mut enigo);
        let back = HandBack { why, played: started.elapsed(), steps, slow, place: String::new() };
        ui.log(format!("projord-game: {} ({} steps, {} slower than {} ms)", back.words(), back.steps, back.slow, step.as_millis()));
        Ok(back)
    }

    /// The chunk being played from an answer of Projord's servers.
    struct Chunk {
        d: Decision,
        plan: Vec<(f32, f32)>,
        even: (f32, f32),
        began: Instant,
        /// The next sub-step to play.
        j: usize,
    }

    /// Plays from Projord's servers. A frame goes out every step without waiting for the answer
    /// to the one before (the round trip is longer than a step), and each answer's sub-steps play
    /// from the moment it arrives, the newest answer replacing any older one. Between answers the
    /// last keys stay held and the gap filler carries the mouse on for up to [`GAP_MOVE`] steps;
    /// with no answer for [`GAP_RELEASE`] steps everything is let go. A broken connection is
    /// opened again once; then play hands back.
    pub fn run_remote(remote: &mut crate::game_remote::Remote, mut filler: Option<&mut Filler>, secs: Option<f64>, t: &Target, cancel: &AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<HandBack> {
        if !crate::input_gate::allowed() {
            bail!("the keyboard and mouse aren't used under tests");
        }
        let mut enigo = Enigo::new(&crate::actor::enigo_settings()).map_err(|e| anyhow!("can't use the keyboard and mouse: {e}"))?;
        let mut held = Held::default();
        let mut grabber = crate::recorder::Grabber::at(120);
        let started = Instant::now();
        let end = secs.map(|s| started + Duration::from_secs_f64(s));
        let (mut steps, mut slow) = (0u64, 0u64);
        let mut mover = Mover { carry: (0.0, 0.0), at: Instant::now(), recent: vec![] };
        let mut watch = Watch::new(secs.is_none());
        let mut send_at = Instant::now();
        let mut chunk: Option<Chunk> = None;
        let mut answered = Instant::now();
        let mut reconnected = false;
        ui.status("Playing · stop me anytime");
        let mut m = remote.manifest.clone();
        let why = 'play: loop {
            // A server reached again may run another version.
            if remote.manifest.version != m.version {
                m = remote.manifest.clone();
            }
            let step = Duration::from_millis(m.step_ms.clamp(10, 250));
            let sub = Duration::from_millis(m.chunk_ms.clamp(1, 250));
            let ms = m.chunk_ms.max(1) as f32;
            if cancel.load(Ordering::Relaxed) {
                break stopped();
            }
            if end.is_some_and(|e| Instant::now() >= e) {
                break Why::TimeUp;
            }
            if crate::lanes::told_waiting() {
                break Why::Told;
            }
            let mut failed: Option<anyhow::Error> = None;
            if Instant::now() >= send_at {
                let (rect, careful) = watch.rect(t);
                let Some(rect) = rect else {
                    held.release(&mut enigo);
                    chunk = None;
                    if let Some(why) = watch.paused(careful, ui) {
                        break why;
                    }
                    if !grabber.wait(Duration::from_millis(200)) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    remote.reset();
                    send_at = Instant::now();
                    answered = Instant::now();
                    continue;
                };
                watch.playing(ui);
                let Some((rgb, _)) = grabber.grab(rect, m.width, m.height) else {
                    if !grabber.wait(step) {
                        std::thread::sleep(sub);
                    }
                    continue;
                };
                if let Some(why) = watch.frame(&rgb) {
                    break why;
                }
                if let Err(e) = remote.send(&rgb) {
                    failed = Some(e);
                }
                send_at += step;
                if Instant::now() > send_at {
                    slow += 1;
                    send_at = Instant::now() + step;
                }
            }
            // Waits on the connection until the next thing to do: the chunk's next sub-step, the
            // gap's next move, or the next frame.
            let tick = match &chunk {
                Some(c) if c.j < c.d.steps.len() => c.began + sub * c.j as u32,
                Some(_) => mover.at + sub,
                None => send_at,
            };
            if failed.is_none() {
                match remote.wait(send_at.min(tick)) {
                    Ok(Some(d)) => {
                        steps += 1;
                        answered = Instant::now();
                        match watch.screen(&d, &m) {
                            Screen::Back(why) => break why,
                            Screen::Wait => {
                                held.release(&mut enigo);
                                chunk = None;
                            }
                            Screen::Play => {
                                let plan: Vec<(f32, f32)> = d.steps.iter().map(|s| (s.dx / ms, s.dy / ms)).collect();
                                let n = plan.len().max(1) as f32;
                                let even = (plan.iter().map(|p| p.0).sum::<f32>() / n, plan.iter().map(|p| p.1).sum::<f32>() / n);
                                chunk = Some(Chunk { d, plan, even, began: Instant::now(), j: 0 });
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => failed = Some(e),
                }
            }
            // No answer for this long while frames go out: the connection is as good as broken.
            if failed.is_none() && answered.elapsed() >= LOST {
                failed = Some(anyhow!("Projord's game server stopped answering"));
            }
            if let Some(e) = failed {
                held.release(&mut enigo);
                chunk = None;
                // The server stopped play (the credits or the budget ran out): that's final, said as is.
                if let Some(why) = remote.stopped() {
                    break Why::Failed(why.to_string());
                }
                if reconnected || cancel.load(Ordering::Relaxed) {
                    break Why::Failed(format!("{e:#}"));
                }
                reconnected = true;
                ui.log(format!("projord-game: {e:#}; connecting again"));
                if let Err(e2) = remote.reconnect() {
                    break 'play Why::Failed(format!("{e:#}, and connecting again failed: {e2:#}"));
                }
                send_at = Instant::now();
                answered = Instant::now();
                continue;
            }
            // The chunk's sub-steps that are due, each at its own tick.
            let now = Instant::now();
            let active = chunk.as_ref().is_some_and(|c| c.j < c.d.steps.len());
            if let (true, Some(c)) = (active, chunk.as_mut()) {
                while c.j < c.d.steps.len() && c.began + sub * c.j as u32 <= now {
                    let s = &c.d.steps[c.j];
                    held.apply(&mut enigo, &s.keys, &s.buttons);
                    let speed = match filler.as_deref_mut() {
                        Some(f) => f.speed(&c.plan, c.began.elapsed().as_secs_f32() * 1000.0, 0.0, &mover.recent, &[]).unwrap_or(c.even),
                        None => c.even,
                    };
                    mover.go(speed, ms * 2.0, &mut enigo);
                    c.j += 1;
                }
            } else if let (Some(c), true) = (chunk.as_ref(), now >= tick) {
                // Between answers: the last keys stay held and the gap filler carries the mouse on
                // for a little; after longer, everything is let go.
                let gap = now.duration_since(answered);
                if gap >= step * GAP_RELEASE {
                    held.release(&mut enigo);
                    chunk = None;
                } else {
                    let speed = match filler.as_deref_mut() {
                        Some(f) if gap < step * GAP_MOVE => f
                            .speed(&c.plan, c.began.elapsed().as_secs_f32() * 1000.0, mover.at.elapsed().as_secs_f32() * 1000.0, &mover.recent, &[])
                            .unwrap_or((0.0, 0.0)),
                        _ => (0.0, 0.0),
                    };
                    mover.go(speed, ms * 2.0, &mut enigo);
                }
            }
        };
        held.release(&mut enigo);
        let back = HandBack { why, played: started.elapsed(), steps, slow, place: String::new() };
        ui.log(format!(
            "projord-game on Projord's servers ({}): {} ({} answers, {} frames sent late)",
            remote.cloud(),
            back.words(),
            back.steps,
            back.slow
        ));
        Ok(back)
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        fn decision(state: usize) -> Decision {
            Decision { steps: vec![], state: Some(state), fast: false }
        }

        fn states() -> Manifest {
            let mut m = crate::game::tests::manifest();
            m.states = ["play", "menu", "map", "inventory", "death", "loading"].iter().map(|s| s.to_string()).collect();
            m
        }

        /// Menus, maps, inventories and death screens are played, whether play is open-ended or
        /// a task with an end (owner, Dec 27, 2026).
        #[test]
        fn every_screen_but_loading_is_played() {
            let m = states();
            for open in [true, false] {
                let mut w = Watch::new(open);
                for s in 0..5 {
                    assert!(matches!(w.screen(&decision(s), &m), Screen::Play), "{} (open {open})", m.states[s]);
                }
            }
        }

        /// A long load hands back only in a task with an end; open-ended play waits it out.
        #[test]
        fn open_ended_play_waits_out_a_long_load() {
            let m = states();
            for (open, back) in [(true, false), (false, true)] {
                let mut w = Watch::new(open);
                w.loading = Some(Instant::now() - LOADING - Duration::from_secs(1));
                let got = w.screen(&decision(5), &m);
                assert_eq!(matches!(got, Screen::Back(_)), back, "open {open}");
                assert!(back || matches!(got, Screen::Wait));
            }
        }

        /// A still screen hands back only in a task with an end.
        #[test]
        fn open_ended_play_goes_on_through_a_still_screen() {
            for (open, back) in [(true, false), (false, true)] {
                let mut w = Watch::new(open);
                let frame = vec![7u8; 8 * 8 * 3];
                assert!(w.frame(&frame).is_none());
                w.changed_at = Instant::now() - UNCHANGED - Duration::from_secs(1);
                assert_eq!(w.frame(&frame).is_some(), back, "open {open}");
            }
        }

        /// The game leaving the front ends play at once; a checkout or chat window pauses first.
        #[test]
        fn leaving_the_front_hands_back_at_once() {
            let ui = crate::ui_state::UiHandle::new(eframe::egui::Context::default());
            let mut w = Watch::new(true);
            assert!(matches!(w.paused(false, &ui), Some(Why::NotInFront)));
            let mut w = Watch::new(true);
            assert!(w.paused(true, &ui).is_none());
            w.away = Some(Instant::now() - AWAY - Duration::from_secs(1));
            assert!(w.paused(true, &ui).is_some());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruction_numbers_match_the_trainer() {
        // projord-ai pano_train/game/instruction.py gives these for the same sentence.
        let v = instruction("Chop the tree on the left!");
        let want = [(221, -0.27735), (284, 0.27735), (343, -0.5547), (404, -0.27735), (525, 0.27735), (546, -0.27735), (547, 0.27735), (694, -0.27735), (709, 0.27735), (744, 0.27735)];
        let got: Vec<(usize, f32)> = v.iter().enumerate().filter(|(_, x)| **x != 0.0).map(|(i, x)| (i, *x)).collect();
        assert_eq!(got.len(), want.len(), "{got:?}");
        for ((gi, gx), (wi, wx)) in got.iter().zip(want) {
            assert_eq!(*gi, wi);
            assert!((gx - wx).abs() < 1e-4, "{gi}: {gx} vs {wx}");
        }
        assert_eq!(fnv1a(b"w:chop"), 1771943046743053800);
        assert!(instruction("").iter().all(|x| *x == 0.0), "no instruction is all zeros");
        assert!(instruction("  !? ").iter().all(|x| *x == 0.0));
    }

    pub(super) fn manifest() -> Manifest {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Manifest {
            arch: 4,
            version: 1,
            instruction: "hashed-v1".into(),
            width: 8,
            height: 8,
            frames: 1,
            row: 4,
            step_ms: 50,
            chunk: 5,
            chunk_ms: 10,
            move_per_ms: 50.0,
            keys: names(&["", "space", "1", "2", "3", "4", "a", "d", "e", "f", "q", "w", "s", "z", "down", "up", "left", "right", "shift", "shift"]),
            buttons: names(&["", "left", "right", "middle"]),
            x_values: vec![-501., -322., -110., -61., -38., -24., -15., -9., -5., -2., -1., 0., 1., 2., 5., 9., 15., 24., 38., 61., 110., 322., 501.],
            y_values: vec![-151., -87., -18., -10., -6., -4., -2., -1., 0., 1., 2., 4., 6., 10., 18., 87., 151.],
            states: names(&["play", "menu"]),
            move_scale: serde_json::json!({ "default": 2.0 }),
            temperature: Some(0.0),
            decoding: None,
        }
    }

    /// Press and hold are told apart, and keys are held while others are pressed: holding W
    /// through every sub-step sends one key-down and one key-up, a tap of space beside it goes
    /// down and up without touching W, and shift stays down while A is tapped.
    #[test]
    fn held_keys_stay_down_while_others_are_pressed() {
        let steps: [&[&str]; 8] = [&["w"], &["w", "space"], &["w"], &["shift", "w"], &["a", "shift", "w"], &["shift", "w"], &["w"], &[]];
        let mut held = std::collections::HashSet::new();
        let mut log = Vec::new();
        for want in steps {
            let want: std::collections::HashSet<String> = want.iter().map(|k| k.to_string()).collect();
            let (up, down) = key_changes(&held, &want);
            log.extend(up.iter().map(|k| format!("{k} up")));
            log.extend(down.iter().map(|k| format!("{k} down")));
            held = want;
        }
        assert_eq!(log, ["w down", "space down", "space up", "shift down", "a down", "a up", "shift up", "w up"]);
    }

    #[test]
    fn a_decision_reads_every_sub_step() {
        let m = manifest();
        let c = m.chunk;
        let mut keys = vec![-1f32; c * 20];
        keys[11] = 3.0; // w, sub-step 0
        keys[18] = 1.0; // shift, its first place
        keys[19] = 1.0; // and its second: held once
        keys[20 + 19] = 1.0; // shift by its second place alone, sub-step 1
        let mut buttons = vec![-1f32; c * 4];
        buttons[4 + 1] = 2.0; // left button, sub-step 1
        let mut dx = vec![0f32; c * 23];
        dx[14] = 9.0; // +5 per 50 ms, sub-step 0
        let mut dy = vec![0f32; c * 17];
        dy[8] = 9.0; // no up/down
        let out: HashMap<String, Vec<f32>> = [("keys", keys), ("buttons", buttons), ("dx", dx), ("dy", dy), ("state", vec![0.1, 2.0])].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let (d, lasts) = decide(&m, &out, &mut Rng(7), &mut Playing::default()).unwrap();
        let last = &lasts[0];
        assert_eq!(d.steps.len(), 5);
        assert_eq!(d.steps[0].keys, vec!["shift".to_string(), "w".to_string()]);
        assert_eq!(d.steps[1].keys, vec!["shift".to_string()]);
        assert_eq!(d.steps[1].buttons, vec!["left".to_string()]);
        // 5 per 50 ms, divided by the scale 2, over a 10 ms sub-step.
        assert!((d.steps[0].dx - 0.5).abs() < 1e-6, "{}", d.steps[0].dx);
        assert_eq!(d.steps[0].dy, 0.0);
        assert_eq!(d.state, Some(1));
        assert_eq!(last.len(), LAST_DIM);
        assert_eq!((last[11], last[18], last[19]), (1.0, 1.0, 1.0), "last keeps both shift places as the trainer does");
        assert_eq!(last[20 + 4 + 14], 1.0, "the left/right bin of sub-step 0");
        assert_eq!(last[20 + 4 + 23 + 8], 1.0, "the up/down bin of sub-step 0");
        assert_eq!(last.iter().sum::<f32>(), 5.0);
    }

    /// A look is fed the sub-step its plans were playing 50 ms before it, a newer plan replacing
    /// the rest of an older one (the trainer's student.before): look 0 at 0 ms, look 1 at 30 ms;
    /// a look at 70 ms gets look 0's third sub-step (20 ms), one at 90 ms look 1's first.
    #[test]
    fn a_look_gets_the_sub_step_playing_50_ms_before_it() {
        let row = |i: usize| { let mut v = vec![0f32; LAST_DIM]; v[i] = 1.0; v };
        let plans: std::collections::VecDeque<(f64, Vec<Vec<f32>>)> =
            [(0.0, (0..5).map(row).collect()), (30.0, (10..15).map(row).collect())].into_iter().collect();
        assert_eq!(earlier_plan(&plans, 70.0 - 50.0, 10.0), row(2));
        assert_eq!(earlier_plan(&plans, 90.0 - 50.0, 10.0), row(11));
        assert_eq!(earlier_plan(&plans, 10.0 - 50.0, 10.0), vec![0f32; LAST_DIM], "nothing 50 ms back yet");
    }

    /// One mouse draw a step, held for all its sub-steps (measured Dec 29, 2026: a draw per 10 ms
    /// sub-step shook the view about 13 times a second against a player's 1).
    #[test]
    fn the_mouse_is_drawn_once_a_step() {
        let mut m = manifest();
        m.temperature = Some(1.0);
        let c = m.chunk;
        let out: HashMap<String, Vec<f32>> = [("keys", vec![-1f32; c * 20]), ("buttons", vec![-1f32; c * 4]), ("dx", vec![0f32; c * 23]),
            ("dy", vec![0f32; c * 17]), ("state", vec![0.1, 2.0])].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let mut rng = Rng(11);
        let mut differ = 0;
        for _ in 0..50 {
            let (d, _) = decide(&m, &out, &mut rng, &mut Playing::default()).unwrap();
            assert!(d.steps.iter().all(|s| s.dx == d.steps[0].dx && s.dy == d.steps[0].dy), "every sub-step moves alike");
            let (e, _) = decide(&m, &out, &mut rng, &mut Playing::default()).unwrap();
            differ += (e.steps[0].dx != d.steps[0].dx) as u32;
        }
        assert!(differ > 25, "still a draw: even chances give different steps ({differ} of 50)");
    }

    /// The trainer decodes the same way: projord-ai test_round.py `test_decoding_matches_panorams_game_rs`
    /// has these numbers.
    #[test]
    fn decoding_matches_the_trainer() {
        let lg = [0.0f32, 1.0, 0.5, -1.0, 0.2, 0.8, 1.5, -0.5];
        let p = step_chances(&lg, 4, 1.0);
        let draw = |u: f32| {
            let logs: Vec<f32> = p.iter().map(|x| x.max(1e-12).ln()).collect();
            // pick()'s draw with a fixed u, as the trainer's `draw`.
            let w: Vec<f32> = logs.iter().map(|x| (x - logs.iter().cloned().fold(f32::MIN, f32::max)).exp()).collect();
            let mut left = u * w.iter().sum::<f32>();
            w.iter().position(|x| { let hit = left < *x; left -= x; hit }).unwrap_or(0)
        };
        for (cur, hold, u, want) in [(Some(1), Some(0.5), 0.95, 1), (None, Some(0.5), 0.95, 3), (Some(1), None, 0.95, 3), (Some(3), Some(0.5), 0.3, 1),
            (Some(2), Some(0.0), 0.3, 2), (Some(0), Some(0.5), 0.3, 1)] {
            assert_eq!(hold_bin(&p, draw(u), cur, hold), want, "{cur:?} {hold:?} {u}");
        }
        assert_eq!(pick_step(&lg, 4, 0.0, &mut Rng(1), None, None), 2, "the likeliest at temperature 0");
        let d = Decoding { mouse_hold: None, press: -0.6931, release: -2.3979 };
        let mut was = false;
        let got: Vec<bool> = [-1.2f32, 0.3, -0.4, -1.5, 0.8].iter().map(|x| { was = pressed(*x, was, &d); was }).collect();
        assert_eq!(got, [false, true, true, true, true]);
        let mut was = true;
        let today: Vec<bool> = [-1.2f32, 0.3, -0.4, -1.5, 0.8].iter().map(|x| { was = pressed(*x, was, &Decoding::default()); was }).collect();
        assert_eq!(today, [false, true, false, false, true], "no decoding: a fresh over-50% each sub-step");
    }

    /// A model whose manifest has no decoding plays exactly as before it existed: the same draws
    /// from the same random numbers, keys down only over 50%, whatever played before.
    #[test]
    fn a_manifest_without_decoding_plays_as_before() {
        let mut m = manifest();
        m.temperature = Some(1.0);
        let parsed: Decoding = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, Decoding::default());
        let c = m.chunk;
        let mut keys = vec![-1f32; c * 20];
        keys[11] = 0.5; // w over 50% in sub-step 0 only
        keys[20 + 11] = -0.2;
        let out: HashMap<String, Vec<f32>> = [("keys", keys), ("buttons", vec![-1f32; c * 4]), ("dx", (0..c * 23).map(|i| (i % 7) as f32 * 0.3).collect()),
            ("dy", vec![0f32; c * 17])].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let (mut a, mut b) = (Rng(5), Rng(5));
        let mut playing = Playing::default();
        for _ in 0..20 {
            let (d, _) = decide(&m, &out, &mut a, &mut playing).unwrap();
            // Today's choice, worked out the old way.
            let xb = pick_step(&out["dx"], 23, 1.0, &mut b, None, None);
            let _ = pick_step(&out["dy"], 17, 1.0, &mut b, None, None);
            assert_eq!(d.steps[0].dx, m.x_values[xb] * (m.chunk_ms as f32 / m.move_per_ms / 2.0));
            assert_eq!(d.steps[0].keys, vec!["w".to_string()]);
            assert!(d.steps[1].keys.is_empty());
        }
    }

    /// With a measured decoding, a key goes down like a player's and stays down through a dip, and
    /// the mouse keeps its direction while the new look is unsure.
    #[test]
    fn a_measured_decoding_holds_keys_and_the_mouse() {
        let mut m = manifest();
        m.temperature = Some(1.0);
        m.decoding = Some(Decoding { mouse_hold: Some(0.6931), press: -0.6931, release: -1.3863 });
        let c = m.chunk;
        let look = |w: f32, right: f32| -> HashMap<String, Vec<f32>> {
            let mut keys = vec![-5f32; c * 20];
            let mut dx = vec![0f32; c * 23];
            for j in 0..c {
                keys[j * 20 + 11] = w;
                dx[j * 23 + 14] = right; // +5
            }
            [("keys", keys), ("buttons", vec![-5f32; c * 4]), ("dx", dx), ("dy", vec![0f32; c * 17])].into_iter().map(|(k, v)| (k.to_string(), v)).collect()
        };
        let mut playing = Playing::default();
        let mut rng = Rng(3);
        for _ in 0..10 {
            rng.unit(); // past the seed's first, nearly-zero numbers
        }
        // Sure: W down (a 1-in-3 chance is enough to press) and the mouse to the right.
        let (d, _) = decide(&m, &look(-0.5, 30.0), &mut rng, &mut playing).unwrap();
        assert!(d.steps.iter().all(|s| s.keys == ["w"]));
        let right = d.steps[0].dx;
        assert!(right > 0.0);
        // Unsure: W dips under 1 in 3 but stays above 1 in 5, and the mouse's chances spread evenly.
        for _ in 0..20 {
            let (d, _) = decide(&m, &look(-1.0, 0.0), &mut rng, &mut playing).unwrap();
            assert!(d.steps.iter().all(|s| s.keys == ["w"]), "a held key stays down through a dip");
            assert_eq!(d.steps[0].dx, right, "no bin is twice as likely as the one playing: it stays");
        }
        let (d, _) = decide(&m, &look(-3.0, 0.0), &mut rng, &mut playing).unwrap();
        assert!(d.steps.iter().all(|s| s.keys.is_empty()), "let go once it's unlikely");
    }

    #[test]
    fn a_wrong_sized_output_is_an_error_not_a_guess() {
        let out: HashMap<String, Vec<f32>> = [("keys", vec![0f32; 3])].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        assert!(decide(&manifest(), &out, &mut Rng(1), &mut Playing::default()).is_err());
    }

    /// Times a real file in Panoram's engine: PANORAM_GAME_FILE=<model.bin> cargo test --profile
    /// quick game::tests::times_a_real_file -- --ignored --nocapture
    #[test]
    #[ignore]
    fn times_a_real_file() {
        let path = std::env::var("PANORAM_GAME_FILE").expect("set PANORAM_GAME_FILE");
        let mut net = Net::load(Path::new(&path)).unwrap();
        net.set_instruction("chop the tree on the left");
        let (w, h) = (net.manifest.width, net.manifest.height);
        let frame: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        let first = Instant::now();
        let d = net.step(&frame).unwrap();
        let first = first.elapsed();
        assert_eq!(d.steps.len(), net.manifest.chunk);
        let mut ms = vec![];
        for _ in 0..200 {
            let t = Instant::now();
            net.step(&frame).unwrap();
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("{} | first step {:.1} ms (fills the earlier frames) | median {:.2} ms, p95 {:.2} ms, max {:.2} ms over 200 steps", net.describe(), first.as_secs_f64() * 1000.0, ms[100], ms[190], ms[199]);
    }

    /// Times a real gap filler: PANORAM_FILLER_FILE=<filler.bin> cargo test --profile quick
    /// game::tests::times_a_real_filler -- --ignored --nocapture
    #[test]
    #[ignore]
    fn times_a_real_filler() {
        let path = std::env::var("PANORAM_FILLER_FILE").expect("set PANORAM_FILLER_FILE");
        let mut f = Filler::load(Path::new(&path)).unwrap();
        let plan = [(0.2, -0.1); 5];
        let recent = [(0.1, 0.0); 8];
        let mut us = vec![];
        for i in 0..2000 {
            let t = Instant::now();
            let v = f.speed(&plan, (i % 50) as f32, 3.0, &recent, &[]).unwrap();
            us.push(t.elapsed().as_secs_f64() * 1e6);
            assert!(v.0.is_finite());
        }
        us.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("{} | median {:.1} us, p95 {:.1} us, max {:.1} us over 2000 calls", f.describe(), us[1000], us[1900], us[1999]);
    }

    /// Where play goes comes from the measured step time against the model's own step, not a
    /// list of cards.
    #[test]
    fn a_slow_step_plays_from_projords_servers() {
        assert!(fast_enough(Duration::from_millis(10), 50));
        assert!(fast_enough(Duration::from_millis(30), 50));
        assert!(!fast_enough(Duration::from_millis(31), 50));
        assert!(!fast_enough(Duration::from_millis(45), 50));
        assert!(fast_enough(Duration::from_millis(45), 100));
    }

    #[test]
    fn a_hand_back_says_where_it_played() {
        let back = HandBack { why: Why::TimeUp, played: Duration::from_secs(3), steps: 60, slow: 0, place: String::new() };
        assert!(back.words().ends_with("the time you gave is up."));
        let back = HandBack { place: "It played from Projord's servers.".into(), ..back };
        assert!(back.words().ends_with("up. It played from Projord's servers."));
    }

    #[test]
    fn only_a_game_model_loads() {
        let m = manifest();
        let pack = |arch: u32| {
            let body = serde_json::json!({
                "arch": arch, "version": 1, "width": 8, "height": 8, "frames": 1, "row": 4, "step_ms": 50, "chunk": 5, "chunk_ms": 10,
                "move_per_ms": 50.0, "keys": m.keys, "buttons": m.buttons, "x_values": m.x_values, "y_values": m.y_values
            })
            .to_string();
            let mut file = MAGIC.to_vec();
            file.extend((body.len() as u32).to_le_bytes());
            file.extend(body.as_bytes());
            file.extend(b"graph");
            file
        };
        let file = pack(4);
        let (got, graph) = split(&file).unwrap();
        assert_eq!((got.arch, graph), (4, &b"graph"[..]));
        assert!(split(&pack(3)).is_err(), "a per-program skill isn't projord-game");
        assert!(split(MAGIC).is_err());
    }
}

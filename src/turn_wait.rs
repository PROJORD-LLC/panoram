//! When the person has finished speaking (plan AC, part 2), with no fixed silence: the wait comes
//! from three things, worked out again on each new stretch of silence in the microphone's sound.
//!
//! 1. The chance they've finished, from the sound itself (turn_end.rs `finished_chance`, asked
//!    again as the silence grows). Unknown counts as even. It costs 40 to 80 ms of the processor
//!    a time, so it's first asked once the silence is long enough for a chance this person's
//!    recent turns ended on to settle it (`Pauses::ask_from`), not on every brief dip in a word.
//! 2. This person's own pauses, learned on this computer: how long their mid-thought pauses last,
//!    against how often a silence was the end of what they said.
//! 3. What's going on: answering Pano's question, talking while a task runs or Pano speaks, or
//!    just talking; and whether this stretch of speech is short or long for them.
//!
//! **The rule.** At a silence `s` frames long, of the silences in this situation that lasted that
//! long, how many were ends and how many mid-thought pauses? A turn ends when ends are at least as
//! likely: `finished odds × ends ≥ mid-thought pauses lasting at least s`. People who finished stay
//! quiet, so every end lasts as long as the silence does; a mid-thought pause usually stops sooner.
//! The bar is even odds because ending too soon is cheap: when the person carries on, Pano gives
//! way and joins the words (give_way.rs), and that pause is learned as a mid-thought one.
//!
//! **No fixed bound.** The longer the silence, the fewer mid-thought pauses lasted that long, so
//! any chance above zero ends the turn in time: a chance of 0.02 still ends it within a few
//! seconds with only the starting point known. Past every pause kept for the situation, nothing is left on
//! the pause side and it ends whatever the chance says. The starting point's pauses run to
//! [`MAX_FRAMES`], so a chance of exactly zero is ended only by ears.rs's longest utterance.
//!
//! **Kept on this computer**: pauses.json holds counts of silence lengths and nothing of what was
//! said, locked like own_words.json with a key in the system's credential store (lock.rs, vault.rs).
//! Without the credential store it's kept in memory until Panoram closes. For Training Program
//! members who agreed to Training Terms that list it, the counts ([`counts`]) go with their pause
//! clips (tester/turn_clips.rs), which this judge cuts at each pause it decides on.
//!
//! **The starting point** is Projord's when it has sent one: `pauses-start.json`, rebuilt from
//! members' pause counts and shipped as a signed model update (updates.rs `TURN_WAIT`, taken at
//! the next start); otherwise the paper's below.

use crate::lock;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// ears.rs frames.
pub const FRAME_MS: usize = crate::ears::FRAME_MS;
/// The longest silence counted: ears.rs never keeps an utterance longer than this.
pub const MAX_FRAMES: usize = crate::ears::MAX_UTTERANCE_S * 1000 / FRAME_MS;

/// How many of their turns the learned counts mostly reflect, per situation: each new turn weighs
/// 1/MEMORY_TURNS of the counts, so a change in how someone talks shows within a day's use and an
/// odd day fades. The starting point fades the same way.
const MEMORY_TURNS: f32 = 100.0;
const DECAY: f32 = 1.0 - 1.0 / MEMORY_TURNS;

// The starting point, before anything is learned: Heldner & Edlund (2010), "Pauses, gaps and
// overlaps in conversations", Journal of Phonetics 38(4), 555-568, doi:10.1016/j.wocn.2010.08.002.
// HCRC Map Task Corpus (English), Table 7 and section 4.2: 12,002 pauses (silences within one
// speaker's speech, 180 ms or longer: shorter silences were bridged so stop consonants don't count);
// 56.0% of them longer than 500 ms and 27.7% longer than 1000 ms. Table 5: 8,915 gaps and 115
// no-gap-no-overlaps, the speaker changes where the first speaker's turn ended in silence. That
// gives about 1.33 mid-thought pauses for each turn that ended in silence. With nothing else known,
// the first turn ends after about 300 ms of silence (the test `starting_point_from_the_paper`).
const HE_PAUSES: f32 = 12_002.0;
const HE_ENDS_IN_SILENCE: f32 = 8_915.0 + 115.0;
const HE_PAUSE_MIN_MS: f64 = 180.0;
const HE_PAUSE_OVER_500: f64 = 0.560;
const HE_PAUSE_OVER_1000: f64 = 0.277;
/// The shortest silence that can end a turn: the shortest the paper counts as a pause at all.
/// Shorter silences are part of speech there (stop consonants, a breath between words), so the
/// counts say nothing about them, and the sound's chance was learned from turns cut at a pause, not
/// at one quiet frame. Before this, 86% of the owner's turns ended after a single 30 ms frame,
/// and "Close. / Yourself." was cut in two (Dec 31, 2026).
const SHORTEST_END_FRAMES: usize = (HE_PAUSE_MIN_MS as usize).div_ceil(FRAME_MS);

/// The starting point weighs as much as one turn of the person's own, the least that still gives
/// an answer on the first turn; their own turns take over from the second.
const SEED_TURNS: f32 = 1.0;

/// What's going on as a silence starts, for (3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Pano asked a question and this is likely the answer (answering.rs).
    Answer,
    /// A task is running or Pano is speaking: a short burst is often a stop.
    Busy,
    /// Anything else.
    Talk,
}

impl Kind {
    fn index(self) -> usize {
        match self {
            Kind::Talk => 0,
            Kind::Answer => 1,
            Kind::Busy => 2,
        }
    }
}

/// Counts for one situation: how many silences were ends, and how many mid-thought pauses lasted
/// each number of frames (`mid[k - 1]`: k frames).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Cell {
    ends: f32,
    mid: Vec<f32>,
}

/// This person's pauses: a cell per situation (kind × short or long for them), the share of
/// their turns followed by a new request before the answer was done, and how long their turns
/// usually are.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Pauses {
    cells: Vec<Cell>,
    /// Turns that ended (decayed count) and, of those, followed by a new request said over the
    /// answer (not a continuation).
    ends_all: f32,
    early_new: f32,
    /// The usual length of a turn: an average of ln(ms), None before the first.
    turn_ln: Option<f32>,
    /// How the sound's chance turns out for this person, by tenths of the chance: how many times
    /// a chance in that range came before an end, and how many before they carried on.
    #[serde(default = "calib_start")]
    calib: Vec<[f32; 2]>,
}

const CALIB_BINS: usize = 10;

/// The model's chance read with its measured split (`ears::FINISHED_FROM`) as even odds: the
/// starting point before this person's outcomes are known.
fn starting_chance(p: f32) -> f32 {
    let logit = |x: f32| (x / (1.0 - x)).ln();
    let q = p.clamp(1e-6, 1.0 - 1e-6);
    1.0 / (1.0 + (-(logit(q) - logit(crate::ears::FINISHED_FROM))).exp())
}

fn calib_start() -> Vec<[f32; 2]> {
    vec![[0.0; 2]; CALIB_BINS]
}

fn calib_bin(p: f32) -> usize {
    ((p.clamp(0.0, 1.0) * CALIB_BINS as f32) as usize).min(CALIB_BINS - 1)
}

const CELLS: usize = 6;

/// The cells' names, in order ([`Pauses::cell`]: kind, then short or long for this person).
pub const CELL_NAMES: [&str; CELLS] = ["talk-short", "talk-long", "answer-short", "answer-long", "busy-short", "busy-long"];

/// This computer's pause counts, numbers only, for Training Program members' pause clips
/// (tester/turn_clips.rs).
pub fn counts() -> serde_json::Value {
    let p = with(false, |m| m.pauses.clone());
    let mut v = serde_json::to_value(&p).unwrap_or_default();
    v["frame_ms"] = FRAME_MS.into();
    v["max_frames"] = MAX_FRAMES.into();
    v["cell_names"] = serde_json::json!(CELL_NAMES);
    v
}

impl Default for Pauses {
    fn default() -> Self {
        seed()
    }
}

/// The starting point: Projord's from members' pauses when it has sent one, else the paper's.
fn seed() -> Pauses {
    if cfg!(test) {
        return paper_seed();
    }
    static FROM_MEMBERS: std::sync::OnceLock<Option<Vec<Cell>>> = std::sync::OnceLock::new();
    let cells = FROM_MEMBERS.get_or_init(|| {
        crate::updates::take(&crate::updates::TURN_WAIT);
        let f = crate::updates::file(&crate::updates::TURN_WAIT, START_FILE)?;
        let cells = start_cells(&std::fs::read(f).ok()?);
        if cells.is_none() {
            crate::updates::refuse(&crate::updates::TURN_WAIT, &anyhow::anyhow!("its starting pauses don't read"));
        }
        cells
    });
    match cells {
        Some(c) => Pauses { cells: c.clone(), ..paper_seed() },
        None => paper_seed(),
    }
}

/// The file of starting pauses Projord sends (updates.rs `TURN_WAIT`).
pub const START_FILE: &str = "pauses-start.json";

/// The cells in a starting pauses file: `{"format":1, "frame_ms", "max_frames", "cells": [{"ends",
/// "mid"}; 6]}`, each weighed as one turn ([`SEED_TURNS`]). None unless every part fits.
pub fn start_cells(bytes: &[u8]) -> Option<Vec<Cell>> {
    #[derive(Deserialize)]
    struct Start {
        format: u32,
        frame_ms: usize,
        max_frames: usize,
        cells: Vec<Cell>,
    }
    let s: Start = serde_json::from_slice(bytes).ok()?;
    if s.format != 1 || s.frame_ms != FRAME_MS || s.max_frames != MAX_FRAMES || s.cells.len() != CELLS {
        return None;
    }
    let mut cells = s.cells;
    for c in cells.iter_mut() {
        if c.mid.len() != MAX_FRAMES || !(c.ends.is_finite() && c.ends > 0.0) || c.mid.iter().any(|m| !m.is_finite() || *m < 0.0) {
            return None;
        }
        let scale = SEED_TURNS / c.ends;
        c.ends = SEED_TURNS;
        c.mid.iter_mut().for_each(|m| *m *= scale);
    }
    Some(cells)
}

/// The paper's starting point: every situation starts from its pauses, as one turn's worth.
fn paper_seed() -> Pauses {
    let (mu, sigma) = fit_lognormal(HE_PAUSE_MIN_MS, HE_PAUSE_OVER_500, HE_PAUSE_OVER_1000);
    let min_frames = (HE_PAUSE_MIN_MS / FRAME_MS as f64).round() as usize;
    let surv = |ms: f64| q((ms.ln() - mu) / sigma);
    let mut mid = vec![0.0f32; MAX_FRAMES];
    for k in min_frames..=MAX_FRAMES {
        let lo = if k == min_frames { HE_PAUSE_MIN_MS } else { (k as f64 - 0.5) * FRAME_MS as f64 };
        let hi = if k == MAX_FRAMES { f64::INFINITY } else { (k as f64 + 0.5) * FRAME_MS as f64 };
        mid[k - 1] = (surv(lo) - if hi.is_finite() { surv(hi) } else { 0.0 }) as f32;
    }
    let total: f32 = mid.iter().sum();
    let per_turn = HE_PAUSES / HE_ENDS_IN_SILENCE * SEED_TURNS;
    mid.iter_mut().for_each(|m| *m *= per_turn / total);
    Pauses { cells: vec![Cell { ends: SEED_TURNS, mid }; CELLS], ends_all: 0.0, early_new: 0.0, turn_ln: None, calib: calib_start() }
}

/// The normal distribution's upper tail.
fn q(z: f64) -> f64 {
    0.5 * erfc(z / std::f64::consts::SQRT_2)
}

/// Complementary error function (Numerical Recipes' Chebyshev fit, error under 1.2e-7).
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let r = t * (-z * z - 1.265_512_23
        + t * (1.000_023_68
            + t * (0.374_091_96
                + t * (0.096_784_18 + t * (-0.186_288_06 + t * (0.278_868_07 + t * (-1.135_203_98 + t * (1.488_515_87 + t * (-0.822_152_23 + t * 0.170_872_77)))))))))
        .exp();
    if x >= 0.0 {
        r
    } else {
        2.0 - r
    }
}

/// The z where the upper tail is `p`.
fn q_inv(p: f64) -> f64 {
    let (mut lo, mut hi) = (-12.0, 12.0);
    for _ in 0..100 {
        let mid = (lo + hi) / 2.0;
        if q(mid) > p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

/// A log-normal (mu, sigma of ln ms) whose part above `min_ms` has the two published shares over
/// 500 and 1000 ms: refitted until the cut at `min_ms` is accounted for.
fn fit_lognormal(min_ms: f64, over_500: f64, over_1000: f64) -> (f64, f64) {
    let (mut mu, mut sigma) = (0.0, 1.0);
    let mut kept = 1.0;
    for _ in 0..50 {
        let (z5, z10) = (q_inv(over_500 * kept), q_inv(over_1000 * kept));
        sigma = (1000f64.ln() - 500f64.ln()) / (z10 - z5);
        mu = 500f64.ln() - z5 * sigma;
        kept = q((min_ms.ln() - mu) / sigma);
    }
    (mu, sigma)
}

impl Pauses {
    /// The cell for a kind of moment and this much speech so far: short or long for this person.
    fn cell(&self, kind: Kind, speech_ms: usize) -> usize {
        let long = match self.turn_ln {
            Some(usual) => (speech_ms.max(1) as f32).ln() > usual,
            None => true,
        };
        kind.index() * 2 + long as usize
    }

    /// Mid-thought pauses in `cell` that lasted at least `frames`.
    fn mid_at_least(&self, cell: usize, frames: usize) -> f32 {
        self.cells[cell].mid[frames.clamp(1, MAX_FRAMES) - 1..].iter().sum()
    }

    /// Whether a silence `frames` long in `cell` is the end of the turn, with these odds from
    /// the sound that they've finished (1 when unknown).
    pub fn ended(&self, cell: usize, frames: usize, finished_odds: f32) -> bool {
        if frames < SHORTEST_END_FRAMES {
            return false;
        }
        let still = self.mid_at_least(cell, frames);
        still <= 0.0 || finished_odds * self.cells[cell].ends >= still
    }

    /// A mid-thought pause `frames` long: they carried on.
    fn paused(&mut self, cell: usize, frames: usize) {
        self.cells[cell].mid[frames.clamp(1, MAX_FRAMES) - 1] += 1.0;
    }

    /// A turn ended in `cell` after `speech_ms` of speech.
    fn closed(&mut self, cell: usize, speech_ms: usize) {
        let c = &mut self.cells[cell];
        c.ends = c.ends * DECAY + 1.0;
        c.mid.iter_mut().for_each(|m| *m *= DECAY);
        self.ends_all = self.ends_all * DECAY + 1.0;
        self.early_new *= DECAY;
        self.calib.iter_mut().for_each(|b| b.iter_mut().for_each(|n| *n *= DECAY));
        let x = (speech_ms.max(1) as f32).ln();
        self.turn_ln = Some(self.turn_ln.map_or(x, |u| u * DECAY + x * (1.0 - DECAY)));
    }

    /// The sound's chance `p`, made true for this person: what chances in its range came before
    /// for them (ends against carrying on), with the model's own chance weighing as much as one
    /// of their outcomes, like the starting point. A give-way (they carried on after Pano acted)
    /// counts against the chance it acted on, so the same chance waits longer next time; chances
    /// heard in pauses that turned out to be ends raise it, so it waits less for nothing.
    pub fn calibrated(&self, p: f32) -> f32 {
        let [ends, carried] = self.calib[calib_bin(p)];
        (ends + SEED_TURNS * starting_chance(p)) / (ends + carried + SEED_TURNS)
    }

    /// A chance `p` was followed by an end (`ended`) or by more words.
    fn chance_was(&mut self, p: f32, ended: bool) {
        self.calib[calib_bin(p)][if ended { 0 } else { 1 }] += 1.0;
    }

    /// A chance `p` taken as an end was followed by more words after all.
    fn chance_carried_on(&mut self, p: f32) {
        let b = &mut self.calib[calib_bin(p)];
        b[0] = (b[0] - 1.0).max(0.0);
        b[1] += 1.0;
    }

    /// What was taken as an end in `cell` was a mid-thought pause `gap` frames long after all.
    fn continued(&mut self, cell: usize, gap: usize) {
        let c = &mut self.cells[cell];
        c.ends = (c.ends - 1.0).max(0.0);
        self.ends_all = (self.ends_all - 1.0).max(0.0);
        self.paused(cell, gap);
    }

    /// The share of turns followed by a new request said before the answer was done. Laplace's
    /// rule of succession: one in two before anything is known, the person's own share after.
    fn early_new_share(&self) -> f32 {
        (self.early_new + 1.0) / (self.ends_all + 2.0)
    }

    /// Whether words that came `gap` frames after a turn that ended in `cell`, while its answer
    /// was still being worked out or said, carry it on: a mid-thought pause at least this long,
    /// against an end followed by a new request (the share above), with the odds from the
    /// sound at the cut that they had finished.
    pub fn carries_on(&self, cell: usize, gap: usize, finished_odds: f32) -> bool {
        let mid = self.mid_at_least(cell, gap);
        mid > 0.0 && mid >= finished_odds * self.cells[cell].ends * self.early_new_share()
    }
}

impl Memory {
    /// The shortest silence in `cell` at which the chance from the sound could end the turn, if
    /// it were as sure as the surest it was at this person's recent ends: before that, asking
    /// can't change anything. With no recent ends known, from the first quiet frame.
    fn ask_from(&self, cell: usize) -> usize {
        let surest = self.closes.iter().map(|c| c.finished_odds).fold(None, |m: Option<f32>, o| Some(m.map_or(o, |m| m.max(o))));
        let Some(surest) = surest.filter(|o| o.is_finite()) else { return 1 };
        (1..=MAX_FRAMES).find(|&s| self.pauses.ended(cell, s, surest)).unwrap_or(MAX_FRAMES)
    }
}

/// A turn ears.rs closed, kept a little while for give_way.rs: found by when its last word ended
/// (`Timing::spoke_until`).
#[derive(Clone, Debug)]
struct Close {
    spoke_until: Instant,
    cell: usize,
    silence: usize,
    finished_odds: f32,
    /// The sound's own chance at the cut, before calibration.
    chance: Option<f32>,
    /// Frames from its last word to the next stretch of speech, once that came.
    resumed: Option<usize>,
    /// Waiting for the rest (ears.rs held it): the next speech carries it on.
    held: bool,
    /// Already counted as carried on or as followed by a new request.
    settled: bool,
}

struct Memory {
    pauses: Pauses,
    closes: VecDeque<Close>,
    key: Option<[u8; 32]>,
}

static MEMORY: Mutex<Option<Memory>> = Mutex::new(None);

thread_local! {
    /// Tests keep their pauses per thread, never in a file.
    static TEST_MEMORY: std::cell::RefCell<Option<Memory>> = const { std::cell::RefCell::new(None) };
}

fn with<T>(save: bool, f: impl FnOnce(&mut Memory) -> T) -> T {
    let fresh = || Memory { pauses: Pauses::default(), closes: VecDeque::new(), key: None };
    if cfg!(test) {
        return TEST_MEMORY.with(|m| f(m.borrow_mut().get_or_insert_with(fresh)));
    }
    let mut g = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(|| {
        let key = key(false);
        Memory { pauses: key.and_then(|k| read(&path(), &k)).unwrap_or_default(), closes: VecDeque::new(), key }
    });
    let out = f(m);
    if save {
        if m.key.is_none() {
            m.key = key(true);
        }
        if let Some(k) = m.key {
            write(&path(), &k, &m.pauses);
        }
    }
    out
}

/// Forgets every pause learned, the file and its key ("Delete my data"): waits start again
/// from the starting point.
pub fn forget_all() {
    if cfg!(test) {
        TEST_MEMORY.with(|m| *m.borrow_mut() = None);
        return;
    }
    let mut g = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(Memory { pauses: Pauses::default(), closes: VecDeque::new(), key: None });
    lock::shred(&path());
    lock::shred(&path().with_extension("part"));
    let _ = crate::vault::delete(KEY_ENTRY);
}

/// A turn closed after `silence` quiet frames, with these odds from the sound that it had
/// finished, and speech heard again `resumed` frames after its last word: for tests elsewhere.
#[cfg(test)]
pub fn close_for_test(spoke_until: Instant, speech_ms: usize, silence: usize, finished_odds: f32, resumed: usize) {
    with(true, |m| {
        let cell = m.pauses.cell(Kind::Talk, speech_ms);
        m.closes.push_back(Close { spoke_until, cell, silence, finished_odds, chance: None, resumed: Some(resumed), held: false, settled: false });
    });
}

/// Starts the tests' pauses again from the starting point.
#[cfg(test)]
pub fn reset_for_test() {
    TEST_MEMORY.with(|m| *m.borrow_mut() = None);
}

/// The credential store entry for the file's key.
const KEY_ENTRY: &str = "pauses-key";

#[derive(Serialize, Deserialize)]
struct OnDisk {
    locked: String,
}

pub fn path() -> PathBuf {
    crate::config::app_dir().join("pauses.json")
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn key(make: bool) -> Option<[u8; 32]> {
    let have = crate::vault::get(KEY_ENTRY).ok()?.and_then(|k| b64().decode(k.trim()).ok()?.try_into().ok());
    match have {
        Some(k) => Some(k),
        None if make => {
            let k = lock::new_key().ok()?;
            crate::vault::set(KEY_ENTRY, &b64().encode(k)).ok()?;
            Some(k)
        }
        None => None,
    }
}

fn read(at: &Path, k: &[u8; 32]) -> Option<Pauses> {
    let bytes = std::fs::read(at).ok()?;
    let d: OnDisk = serde_json::from_slice(&bytes).ok()?;
    let plain = lock::unlock_bytes(k, &b64().decode(d.locked).ok()?).ok()?;
    let p: Pauses = serde_json::from_slice(&plain).ok()?;
    (p.cells.len() == CELLS && p.cells.iter().all(|c| c.mid.len() == MAX_FRAMES) && p.calib.len() == CALIB_BINS).then_some(p)
}

fn write(at: &Path, k: &[u8; 32], p: &Pauses) {
    let Ok(plain) = serde_json::to_vec(p) else { return };
    let Ok(locked) = lock::lock_bytes(k, &plain) else { return };
    let Ok(text) = serde_json::to_vec(&OnDisk { locked: b64().encode(locked) }) else { return };
    if let Some(d) = at.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = at.with_extension("part");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, at);
    }
}

/// The chance the speaker has finished, from the sound (turn_end.rs): 16 kHz mono, the last 8 s
/// count. None when its model can't run.
pub fn finished_chance(samples: &[f32]) -> Option<f32> {
    crate::turn_end::finished_chance(samples)
}

/// Odds from a chance: unknown or unusable counts as even.
fn odds(p: Option<f32>) -> f32 {
    match p {
        Some(p) if p.is_finite() && p >= 1.0 => f32::INFINITY,
        Some(p) if p.is_finite() && p >= 0.0 => p / (1.0 - p),
        _ => 1.0,
    }
}

/// How long to keep, in the sound handed to `finished_chance`.
const CHANCE_WINDOW_S: usize = 8;

/// ears.rs's judge of when a turn ends, one per listening loop. Awake, it learns this person's
/// pauses; asleep (sleep.rs) it only reads them, since nothing heard asleep is kept.
pub struct Judge<'a> {
    learn: bool,
    rate: usize,
    chance: Box<dyn FnMut(&[f32]) -> Option<f32> + 'a>,
    kind: Box<dyn Fn() -> Kind + 'a>,
    /// This silence: when the chance was last asked, when next, and its odds.
    asked_at: usize,
    next_ask: usize,
    finished_odds: f32,
    /// The chance last asked in this silence, before calibration.
    chance_now: Option<f32>,
    /// Frames since the last turn closed, until speech starts again, and its silence then.
    after_close: Option<usize>,
    closed_silence: usize,
    /// Cuts a pause clip at each pause decided on, for a member's Training Program
    /// (tester/turn_clips.rs decides whether it's kept). On while learning.
    pub keep_clips: bool,
}

impl<'a> Judge<'a> {
    pub fn new(learn: bool, rate: usize, chance: impl FnMut(&[f32]) -> Option<f32> + 'a, kind: impl Fn() -> Kind + 'a) -> Self {
        Judge { learn, rate, chance: Box::new(chance), kind: Box::new(kind), asked_at: 0, next_ask: 1, finished_odds: 1.0, chance_now: None, after_close: None, closed_silence: 0, keep_clips: learn }
    }

    /// Listening for the name asleep: reads the pauses, learns nothing, keeps nothing.
    pub fn asleep(rate: usize) -> Self {
        Judge::new(false, rate, finished_chance, || Kind::Talk)
    }

    fn ms(&self, samples: usize) -> usize {
        samples * 1000 / self.rate.max(1)
    }

    fn ask(&mut self, silence: usize, speech: &[f32]) {
        let from = speech.len().saturating_sub(self.rate * CHANCE_WINDOW_S);
        let pcm16 = crate::ears::resample_to_16k(&speech[from..], self.rate);
        let p = (self.chance)(&pcm16);
        self.chance_now = p.filter(|p| p.is_finite());
        self.finished_odds = odds(self.chance_now.map(|p| with(false, |m| m.pauses.calibrated(p))));
        self.asked_at = silence;
        // Asked again each time the silence doubles: the sound changes most at its start.
        self.next_ask = silence.max(1) * 2;
    }

    /// Whether the turn ended after `silence` quiet frames at the end of `speech`. Asked on each
    /// quiet frame; the chance is asked on each new stretch of the silence (once it could matter,
    /// [`Memory::ask_from`], then each time the silence doubles) and always just before a turn is
    /// closed.
    pub fn ended(&mut self, silence: usize, speech: &[f32]) -> bool {
        let cell = with(false, |m| m.pauses.cell((self.kind)(), self.ms(speech.len())));
        if silence <= 1 {
            // A new silence: nothing known yet about how it sounds.
            self.finished_odds = 1.0;
            self.chance_now = None;
            self.asked_at = 0;
            self.next_ask = with(false, |m| m.ask_from(cell)).max(1);
        }
        if silence >= self.next_ask {
            self.ask(silence, speech);
        }
        let decide = |odds: f32| with(false, |m| m.pauses.ended(cell, silence, odds));
        if !decide(self.finished_odds) {
            return false;
        }
        if self.asked_at != silence {
            self.ask(silence, speech);
            return decide(self.finished_odds);
        }
        true
    }

    /// A pause clip for the silence of `silence` frames from `start` in `speech`, when one may be
    /// kept now.
    fn clip(&self, speech: &[f32], start: usize, end: usize, silence: usize, cell: usize) -> Option<crate::tester::turn_clips::Clip> {
        if !self.keep_clips {
            return None;
        }
        let program = crate::tester::turn_clips::wanted()?;
        let (pcm, pause_at) = crate::tester::turn_clips::cut(speech, self.rate, start, end);
        let kept_ms = (pcm.len() - pause_at) * 1000 / crate::tester::turn_clips::RATE;
        Some(crate::tester::turn_clips::Clip {
            t_unix_ms: chrono::Utc::now().timestamp_millis(),
            pcm,
            pause_at,
            silence_ms: (silence * FRAME_MS) as u32,
            kept_silence_ms: kept_ms as u32,
            asked_ms: self.chance_now.map(|_| (self.asked_at * FRAME_MS) as u32),
            chance: self.chance_now,
            cell: CELL_NAMES[cell],
            program,
            how: None,
        })
    }

    /// Voice came back after `silence` quiet frames in `speech` (the utterance so far, ending with
    /// the frame that has the voice): a mid-thought pause.
    pub fn resumed(&mut self, silence: usize, speech: &[f32]) {
        self.next_ask = 1;
        let speech_samples = speech.len();
        if self.keep_clips && silence * FRAME_MS >= crate::tester::turn_clips::MIN_PAUSE_MS {
            let frame = self.rate * FRAME_MS / 1000;
            let end = speech.len().saturating_sub(frame);
            let cell = with(false, |m| m.pauses.cell((self.kind)(), self.ms(end)));
            if let Some(c) = self.clip(speech, end.saturating_sub(silence * frame), end, silence, cell) {
                crate::tester::turn_clips::pause(c);
            }
        }
        if self.learn {
            let ms = self.ms(speech_samples);
            let heard = self.chance_now.take();
            with(false, |m| {
                let cell = m.pauses.cell((self.kind)(), ms);
                m.pauses.paused(cell, silence);
                // The sound's chance in this pause came before more words.
                if let Some(p) = heard {
                    m.pauses.chance_was(p, false);
                }
            });
        }
    }

    /// The turn closed after `silence` quiet frames at the end of `speech`; its last word ended at
    /// `spoke_until`.
    pub fn closed(&mut self, silence: usize, speech: &[f32], spoke_until: Instant) {
        self.next_ask = 1;
        self.after_close = Some(0);
        self.closed_silence = silence;
        let speech_samples = speech.len();
        if self.keep_clips {
            let frame = self.rate * FRAME_MS / 1000;
            let start = speech.len().saturating_sub(silence * frame);
            let cell = with(false, |m| m.pauses.cell((self.kind)(), self.ms(start)));
            let end = self.clip(speech, start, speech.len(), silence, cell);
            crate::tester::turn_clips::closed(end, spoke_until);
        }
        if !self.learn {
            return;
        }
        let ms = self.ms(speech_samples);
        let kind = (self.kind)();
        let finished_odds = self.finished_odds;
        let chance = self.chance_now;
        if let Some(p) = chance {
            crate::logs::append("trace", &format!("turn ended after {} ms of silence; sounded finished: {:.0}% likely", silence * FRAME_MS, p * 100.0));
        }
        with(true, |m| {
            let cell = m.pauses.cell(kind, ms);
            m.pauses.closed(cell, ms);
            if let Some(p) = chance {
                m.pauses.chance_was(p, true);
            }
            m.closes.push_back(Close { spoke_until, cell, silence, finished_odds, chance, resumed: None, held: false, settled: false });
            while m.closes.len() > 8 {
                m.closes.pop_front();
            }
        });
    }

    /// The turn just closed is held for its rest (ears.rs): the next speech carries it on.
    pub fn held(&mut self) {
        if self.keep_clips {
            crate::tester::turn_clips::held();
        }
        if self.learn {
            with(false, |m| {
                if let Some(c) = m.closes.back_mut() {
                    c.held = true;
                }
            });
        }
    }

    /// Nothing more came for a held turn: it ended after all.
    pub fn held_ended(&mut self) {
        if self.keep_clips {
            crate::tester::turn_clips::held_ended();
        }
        if self.learn {
            with(false, |m| {
                if let Some(c) = m.closes.back_mut() {
                    c.held = false;
                }
            });
        }
    }

    /// The silence since the last close, in frames (the held turn's wait counts from its last word).
    pub fn quiet_since_close(&self) -> Option<usize> {
        Some(self.closed_silence + self.after_close?)
    }

    /// A quiet frame outside speech.
    pub fn quiet_frame(&mut self) {
        if let Some(n) = &mut self.after_close {
            *n += 1;
        }
    }

    /// Speech started again; its first voiced frame came `voiced_run` frames ago.
    pub fn started(&mut self, voiced_run: usize) {
        self.next_ask = 1;
        let Some(after) = self.after_close.take() else { return };
        if self.keep_clips {
            crate::tester::turn_clips::held_resumed();
        }
        if !self.learn {
            return;
        }
        with(true, |m| {
            let Some(c) = m.closes.back_mut() else { return };
            let gap = (c.silence + (after + 1).saturating_sub(voiced_run)).max(1);
            c.resumed = Some(gap);
            if c.held && !c.settled {
                c.settled = true;
                let (cell, chance) = (c.cell, c.chance);
                m.pauses.continued(cell, gap);
                if let Some(p) = chance {
                    m.pauses.chance_carried_on(p);
                }
            }
        });
    }
}

/// Whether words said after the turn whose last word ended at `spoke_until` carry it on (part 1,
/// give_way.rs): how soon they came against this person's mid-thought pauses, the chance at the
/// cut that they'd finished, and the share of their turns followed by a new request. False when
/// that turn isn't known or nothing was heard after it.
pub fn continues(spoke_until: Instant) -> bool {
    with(false, |m| {
        let Some(c) = m.closes.iter().find(|c| c.spoke_until == spoke_until) else { return false };
        let Some(gap) = c.resumed else { return false };
        m.pauses.carries_on(c.cell, gap, c.finished_odds)
    })
}

/// When speech came again after the turn whose last word ended at `spoke_until`, and whether
/// whether a silence that long carries a turn on by this person's learned pauses
/// ([`Pauses::carries_on`]) when the sound at the cut doesn't count against it: a piece of a
/// sentence can sound finished. None when that turn isn't known or nothing was heard after it.
pub fn resumed_after(spoke_until: Instant) -> Option<(Instant, bool)> {
    with(false, |m| {
        let c = m.closes.iter().find(|c| c.spoke_until == spoke_until)?;
        let gap = c.resumed?;
        let at = spoke_until + std::time::Duration::from_millis((gap * FRAME_MS) as u64);
        Some((at, m.pauses.carries_on(c.cell, gap, c.finished_odds.min(1.0))))
    })
}

/// The turn that ended at `spoke_until` was carried on: its silence was a mid-thought pause.
pub fn continued(spoke_until: Instant) {
    crate::tester::turn_clips::continued(spoke_until);
    with(true, |m| {
        let Some(c) = m.closes.iter_mut().find(|c| c.spoke_until == spoke_until && !c.settled) else { return };
        let Some(gap) = c.resumed else { return };
        c.settled = true;
        let (cell, chance) = (c.cell, c.chance);
        m.pauses.continued(cell, gap);
        if let Some(p) = chance {
            m.pauses.chance_carried_on(p);
        }
    });
}

/// The turn that ended at `spoke_until` was followed by a new request said before its answer
/// was done.
pub fn new_over_reply(spoke_until: Instant) {
    crate::tester::turn_clips::new_over_reply(spoke_until);
    with(true, |m| {
        let Some(c) = m.closes.iter_mut().find(|c| c.spoke_until == spoke_until && !c.settled) else { return };
        c.settled = true;
        m.pauses.early_new += 1.0;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many quiet frames a judge waits after `speech`, with `chance` from the sound.
    pub(crate) fn wait(kind: Kind, speech_ms: usize, chance: Option<f32>) -> usize {
        let speech = vec![0.0f32; 16 * speech_ms];
        let mut j = Judge::new(false, 16_000, move |_| chance, move || kind);
        (1..=MAX_FRAMES).find(|&s| j.ended(s, &speech)).unwrap_or(MAX_FRAMES + 1)
    }

    /// Projord's starting pauses read only when every part fits, each cell weighed as one turn.
    #[test]
    fn starting_pauses_from_members() {
        let cell = |ends: f32| serde_json::json!({"ends": ends, "mid": vec![0.002f32; MAX_FRAMES]});
        let file = |cells: Vec<serde_json::Value>, frame_ms: usize| {
            serde_json::to_vec(&serde_json::json!({"format": 1, "frame_ms": frame_ms, "max_frames": MAX_FRAMES, "members": 3, "cells": cells})).unwrap()
        };
        let cells = start_cells(&file(vec![cell(2.0); CELLS], FRAME_MS)).expect("reads");
        assert!(cells.iter().all(|c| c.ends == SEED_TURNS && (c.mid[0] - 0.001).abs() < 1e-6));
        assert!(start_cells(&file(vec![cell(1.0); CELLS - 1], FRAME_MS)).is_none(), "a cell missing");
        assert!(start_cells(&file(vec![cell(1.0); CELLS], 20)).is_none(), "other frames");
        assert!(start_cells(&file(vec![cell(0.0); CELLS], FRAME_MS)).is_none(), "no ends");
        assert!(start_cells(b"not json").is_none());
    }

    /// The counts sent with members' pause clips are numbers, in the shape projord-ai reads.
    #[test]
    fn counts_are_numbers_only() {
        reset_for_test();
        let c = counts();
        assert_eq!(c["cells"].as_array().unwrap().len(), CELLS);
        assert_eq!(c["cells"][0]["mid"].as_array().unwrap().len(), MAX_FRAMES);
        assert_eq!(c["max_frames"], MAX_FRAMES);
        assert_eq!(c["cell_names"][5], "busy-long");
    }

    /// The fit gives back the paper's shares, and with nothing else known the first turn ends
    /// after about 300 ms of silence: near the 360 ms ears.rs waited before, now derived.
    #[test]
    fn starting_point_from_the_paper() {
        let (mu, sigma) = fit_lognormal(HE_PAUSE_MIN_MS, HE_PAUSE_OVER_500, HE_PAUSE_OVER_1000);
        let kept = q((HE_PAUSE_MIN_MS.ln() - mu) / sigma);
        let share = |ms: f64| q((ms.ln() - mu) / sigma) / kept;
        assert!((share(500.0) - 0.560).abs() < 1e-3 && (share(1000.0) - 0.277).abs() < 1e-3, "{} {}", share(500.0), share(1000.0));
        reset_for_test();
        let ms = wait(Kind::Talk, 1500, None) * FRAME_MS;
        assert!((240..=390).contains(&ms), "{ms} ms");
        // Never inside the paper's shortest pause, where a stop consonant's silence falls.
        assert!(ms > HE_PAUSE_MIN_MS as usize);
    }

    /// The wait changes with the chance from the sound: sure they've finished, at once; sure
    /// they haven't, much longer; still never for ever.
    #[test]
    fn the_wait_follows_the_chance() {
        reset_for_test();
        let none = wait(Kind::Talk, 1500, None);
        let done = wait(Kind::Talk, 1500, Some(0.9));
        let open = wait(Kind::Talk, 1500, Some(0.2));
        let surely_open = wait(Kind::Talk, 1500, Some(0.02));
        assert!(done < none && none < open && open < surely_open, "{done} {none} {open} {surely_open}");
        assert_eq!(done, SHORTEST_END_FRAMES, "sure they've finished: at the shortest pause the paper counts");
        assert!(surely_open <= MAX_FRAMES, "a silent room doesn't wait for ever");
        assert!(surely_open * FRAME_MS < 8_000, "{surely_open}");
        assert!(wait(Kind::Talk, 1500, Some(0.0)) > MAX_FRAMES, "chance 0: only the longest utterance ends it");
    }

    /// Someone who pauses long mid-thought gets a longer wait; someone whose silences are nearly
    /// always ends gets a shorter one.
    #[test]
    fn the_wait_follows_their_own_pauses() {
        reset_for_test();
        let before = wait(Kind::Talk, 1500, None);
        let speech = vec![0.0f32; 16 * 1500];
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        for _ in 0..30 {
            // Two 600 ms mid-thought pauses a turn, then the end.
            j.resumed(20, &speech);
            j.resumed(20, &speech);
            j.closed(30, &speech, Instant::now());
        }
        let slow = wait(Kind::Talk, 1500, None);
        assert!(slow > before && slow * FRAME_MS > 600, "{before} -> {slow}");

        reset_for_test();
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        for _ in 0..30 {
            j.resumed(2, &speech);
            j.closed(8, &speech, Instant::now());
        }
        let quick = wait(Kind::Talk, 1500, None);
        assert!(quick < before && quick == SHORTEST_END_FRAMES, "{before} -> {quick}");
    }

    /// A lone stop while a task runs ends fast: sure from the sound at once, and from this
    /// person's own short bursts while busy (which had no mid-thought pauses) once they're
    /// known, while what they say at length still waits for its pauses.
    #[test]
    fn a_lone_stop_while_busy_ends_fast() {
        reset_for_test();
        assert_eq!(wait(Kind::Busy, 400, Some(0.95)), SHORTEST_END_FRAMES);
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Busy);
        let (short, long) = (vec![0.0f32; 16 * 400], vec![0.0f32; 16 * 4000]);
        for _ in 0..5 {
            for _ in 0..3 {
                j.resumed(12, &long);
            }
            j.closed(12, &long, Instant::now());
            j.closed(10, &short, Instant::now());
        }
        let stop = wait(Kind::Busy, 400, None);
        let talk = wait(Kind::Busy, 4000, None);
        assert!(stop == SHORTEST_END_FRAMES && talk > stop * 2, "stop {stop}, at length {talk}");
    }

    /// The chance is made true for this person: when Pano acted on a sure-sounding chance and
    /// they carried on, the same chance waits longer; when middling chances kept turning out to
    /// be ends, they wait less.
    #[test]
    fn the_chance_is_calibrated_to_the_person() {
        reset_for_test();
        let sure = wait(Kind::Talk, 1500, Some(0.9));
        let middling = wait(Kind::Talk, 1500, Some(0.35));
        with(false, |m| {
            for _ in 0..10 {
                m.pauses.chance_was(0.9, true);
                m.pauses.chance_carried_on(0.9);
                m.pauses.chance_was(0.35, true);
            }
        });
        assert!(with(false, |m| m.pauses.calibrated(0.9)) < 0.2);
        assert!(with(false, |m| m.pauses.calibrated(0.35)) > 0.9);
        assert!(wait(Kind::Talk, 1500, Some(0.9)) > sure, "acted too early before: waits longer");
        assert!(wait(Kind::Talk, 1500, Some(0.35)) < middling, "waited for nothing before: waits less");
    }

    /// Answers to Pano's questions keep their own counts.
    #[test]
    fn answers_learn_apart_from_talk() {
        reset_for_test();
        let speech = vec![0.0f32; 16 * 800];
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Answer);
        for _ in 0..10 {
            j.closed(10, &speech, Instant::now());
        }
        assert!(wait(Kind::Answer, 800, None) < wait(Kind::Talk, 800, None));
    }

    /// Words soon after a turn, while its answer is open, carry it on; long after, or after a
    /// person who often starts something new over Pano's answers, they don't.
    #[test]
    fn soon_after_is_carried_on() {
        reset_for_test();
        let speech = vec![0.0f32; 16 * 1500];
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        let first = Instant::now();
        j.closed(10, &speech, first);
        // 400 ms after the last word ("Open my budget sheet. [pause] And add March.").
        for _ in 0..3 {
            j.quiet_frame();
        }
        j.started(1);
        assert!(continues(first));
        continued(first);

        let second = first + std::time::Duration::from_secs(5);
        j.closed(10, &speech, second);
        for _ in 0..90 {
            j.quiet_frame();
        }
        j.started(1);
        assert!(!continues(second), "three seconds later: a new request");
        assert!(!continues(first + std::time::Duration::from_secs(9)), "unknown turn");
    }

    /// A carried-on turn is learned as a mid-thought pause, so the next wait is longer.
    #[test]
    fn a_carried_on_turn_lengthens_the_wait() {
        reset_for_test();
        let before = wait(Kind::Talk, 1500, None);
        let speech = vec![0.0f32; 16 * 1500];
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        for i in 0..6 {
            let at = Instant::now() + std::time::Duration::from_secs(i);
            j.closed(before, &speech, at);
            for _ in 0..10 {
                j.quiet_frame();
            }
            j.started(1);
            continued(at);
        }
        assert!(wait(Kind::Talk, 1500, None) > before);
        // "Delete my data" forgets it: the wait is the starting point again.
        forget_all();
        assert_eq!(wait(Kind::Talk, 1500, None), before);
    }
}

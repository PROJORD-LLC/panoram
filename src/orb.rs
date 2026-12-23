//! The orb's states (plan part P, approved in the mock-up on Dec 20, 2026). Colour alone says
//! little, so for a few states the orb changes shape, in smooth motion on the bar's spring:
//!
//! - **Downloading or uploading something long** (a model, a voice): six small orbs fan out on a
//!   circle and turn slowly, the big one shrunk into one of them; done, they merge back.
//! - **Searching the web**: the orb gets slightly smaller and one small orb circles it, passing
//!   behind it on the far side.
//! - **Usage under half**: the orb shrinks slightly and a ring shows what's left, green through
//!   orange to red (Projord's usage, or a service's own count on the user's key).
//! - **Speaking**: the edge ripples with Pano's own voice, and no waves roll out.
//! - **Working through steps**: a bright spot runs once round the inside for each step finished.
//! - **Waiting for your yes**: red, and still (no breath).
//! - **Using your mouse and keyboard** (control.rs): one mini bubble, the same as the download's,
//!   rides round the orb like a joystick, facing where Pano's pointer is on the screen. Clicks,
//!   keys and scrolling send the pointer's ripple (ripple.rs) through the bubble: a click from the
//!   mini bubble (a right-click from the opposite side, a double click twice), each key a small
//!   quick one, a scroll small ones on the side it scrolls to. While a button or key is held the
//!   mini bubble shrinks a little, and letting go ripples.
//! - **Retrying after an error**: orange, one small shake sideways.
//! - **Didn't catch that**: orange, one small nod (dips smaller and springs back).
//! - **No internet**: orange, slowly dimming and brightening.
//! - **Something lasting is done**: green, one soft pop.
//!
//! The rest of Panoram reports what's happening through the small functions at the top
//! ([`transfer`], [`searching`], [`speaking`], [`retrying`], [`unclear`], [`online`],
//! [`key_usage`]); the bar reads them once a frame ([`read`]). [`Orb`] keeps the motion and draws
//! the orb pixel by pixel inside the bar's own pass (overlay.rs), so it's the same on every
//! platform and costs only the pixels around the orb.

use crate::overlay::{mix, over, smoothstep};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TAU: f32 = std::f32::consts::TAU;
const PI: f32 = std::f32::consts::PI;

// --- What the rest of Panoram tells the orb ------------------------------------------------------

static TRANSFERS: AtomicUsize = AtomicUsize::new(0);
static SEARCHES: AtomicUsize = AtomicUsize::new(0);
static SPEAKING: AtomicU32 = AtomicU32::new(0);
static RETRIES: AtomicU64 = AtomicU64::new(0);
static UNCLEAR: AtomicU64 = AtomicU64::new(0);
static OFFLINE_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);
static KEY_USAGE: Mutex<Option<(f32, Instant)>> = Mutex::new(None);
static CONTROL: AtomicBool = AtomicBool::new(false);
/// Where Pano's pointer is (the bar's pixels), what its hands did lately, numbered, and the
/// newest number.
static POINTER: Mutex<Option<(f32, f32)>> = Mutex::new(None);
static HANDS: Mutex<std::collections::VecDeque<(u64, Hand)>> = Mutex::new(std::collections::VecDeque::new());
static HAND_SEQ: AtomicU64 = AtomicU64::new(0);
/// Hands kept for the bar to read (it reads every frame; more only while it's hidden).
const HANDS_KEPT: usize = 16;

/// "No internet" shows for at most this long after the last failed request (a later request
/// that works ends it sooner).
const OFFLINE_FOR: Duration = Duration::from_secs(120);

/// Holds a state on the orb until dropped.
#[must_use = "the state ends when this is dropped"]
pub struct Activity(&'static AtomicUsize);

impl Drop for Activity {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        crate::overlay::wake();
    }
}

fn hold(c: &'static AtomicUsize) -> Activity {
    c.fetch_add(1, Ordering::SeqCst);
    crate::overlay::wake();
    Activity(c)
}

/// Something known to take a while is downloading or uploading (a model, a voice): the orb splits
/// into six small orbs until the returned guard is dropped, and the bar stays up meanwhile. Any
/// long download can call it, the model on this computer's included.
pub fn transfer() -> Activity {
    hold(&TRANSFERS)
}

/// Pano is searching the web: one small orb circles the orb until the guard is dropped.
pub fn searching() -> Activity {
    hold(&SEARCHES)
}

/// Pano holds the mouse and keyboard (control.rs): the mini bubble shows round the orb until it
/// hands them back.
pub fn in_control(on: bool) {
    if CONTROL.swap(on, Ordering::SeqCst) != on {
        crate::overlay::wake();
    }
}

/// What Pano's hands just did, as the bubble shows it while Pano holds the mouse and keyboard.
/// Pano's own input reports it (hands.rs, player.rs); the system's pointer is never polled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hand {
    /// Pano's pointer is here, in the bar's pixels (physical pixels; on a Mac, points times the
    /// screen's scale): the mini bubble turns to face it.
    Pointer { x: f32, y: f32 },
    /// A click: one ripple from the mini bubble, two for a double click; a right-click's starts
    /// on the opposite side.
    Click { count: u8, right: bool },
    /// Keys pressed or characters typed: a small quick ripple each (a few at most).
    Keys(u32),
    /// A scroll this way (screen y down): small ripples on that side of the orb.
    Scroll { dx: f32, dy: f32 },
    /// A button or key held down (a drag, a game's keys): the mini bubble shrinks a little.
    Press,
    /// Let go: it grows back, with a ripple.
    Release,
}

/// Pano's hands did something (see [`Hand`]). Cheap: a lock and a push.
pub fn hand(h: Hand) {
    if let Hand::Pointer { x, y } = h {
        if x.is_finite() && y.is_finite() {
            if let Ok(mut p) = POINTER.lock() {
                *p = Some((x, y));
            }
        }
    } else if let Ok(mut q) = HANDS.lock() {
        let n = HAND_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        q.push_back((n, h));
        while q.len() > HANDS_KEPT {
            q.pop_front();
        }
    }
    if CONTROL.load(Ordering::Relaxed) {
        crate::overlay::wake();
    }
}

/// The hands numbered after `seen`, oldest first.
fn hands_since(seen: u64) -> Vec<Hand> {
    HANDS.lock().map(|q| q.iter().filter(|(n, _)| *n > seen).map(|(_, h)| *h).collect()).unwrap_or_default()
}

/// How loud Pano's voice is right now, 0 (silent) to 1, from the speakers' callback.
pub fn speaking(level: f32) {
    let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
    let was = f32::from_bits(SPEAKING.swap(level.to_bits(), Ordering::Relaxed));
    if was <= 0.0 && level > 0.0 {
        crate::overlay::wake();
    }
}

/// A level for [`speaking`] from the RMS of the samples just played: 40 dB above near-silence
/// is full.
pub fn level_of(rms: f32) -> f32 {
    if rms < 0.002 {
        0.0
    } else {
        (20.0 * (rms / 0.002).log10() / 40.0).clamp(0.0, 1.0)
    }
}

/// A request failed and is being tried again: one shake, orange for a moment.
pub fn retrying() {
    RETRIES.fetch_add(1, Ordering::Relaxed);
    crate::overlay::wake();
}

/// Pano didn't understand what was said (its words say so too): one nod.
pub fn unclear() {
    UNCLEAR.fetch_add(1, Ordering::Relaxed);
    crate::overlay::wake();
    // Heard too, before Pano asks again (chime.rs).
    crate::chime::play_before_words(crate::chime::Sound::HeardNothing);
}

/// A request reached its service (`true`), or couldn't connect (`false`). A failure checks in
/// the background whether anything on the internet answers (at most every 30 s), so one service
/// being down isn't shown as "no internet".
pub fn online(ok: bool) {
    if ok {
        let was = OFFLINE_SINCE.lock().ok().and_then(|mut s| s.take());
        if was.is_some() {
            crate::overlay::wake();
        }
        return;
    }
    {
        let Ok(mut last) = LAST_CHECK.lock() else { return };
        if last.is_some_and(|l| l.elapsed() < Duration::from_secs(30)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let _ = std::thread::Builder::new().name("online-check".into()).spawn(|| {
        let down = !crate::agreement::internet_works();
        if let Ok(mut s) = OFFLINE_SINCE.lock() {
            *s = down.then(Instant::now);
        }
        crate::overlay::wake();
    });
}

/// What's left of a service's own limit on the user's key (0 to 1), counted for `good_for`
/// (a per-minute rate limit is soon out of date; a credit balance lasts until the next reading).
pub fn key_usage(left: f32, good_for: Duration) {
    if !left.is_finite() {
        return;
    }
    if let Ok(mut k) = KEY_USAGE.lock() {
        *k = Some((left.clamp(0.0, 1.0), Instant::now() + good_for));
    }
    crate::overlay::wake();
}

/// What's left from a service's rate-limit headers on the user's own key: Anthropic's
/// `anthropic-ratelimit-tokens-*`, OpenAI's `x-ratelimit-*-tokens`. None when it sends neither.
pub fn rate_limit_left(header: &dyn Fn(&str) -> Option<String>) -> Option<f32> {
    let num = |n: &str| header(n).and_then(|v| v.trim().parse::<f64>().ok());
    let pairs = [
        ("anthropic-ratelimit-tokens-remaining", "anthropic-ratelimit-tokens-limit"),
        ("x-ratelimit-remaining-tokens", "x-ratelimit-limit-tokens"),
    ];
    pairs.iter().find_map(|(left, limit)| match (num(left), num(limit)) {
        (Some(l), Some(m)) if m > 0.0 => Some((l / m).clamp(0.0, 1.0) as f32),
        _ => None,
    })
}

/// Reads [`rate_limit_left`] into the ring, counted for a minute (the limits are per minute).
pub fn read_rate_limits(header: &dyn Fn(&str) -> Option<String>) {
    if let Some(left) = rate_limit_left(header) {
        key_usage(left, Duration::from_secs(60));
    }
}

/// What's left to show on the ring: the least of Projord's usage and the user's own service's.
pub fn usage_left() -> Option<f32> {
    let own = KEY_USAGE.lock().ok().and_then(|k| *k).filter(|(_, until)| Instant::now() < *until).map(|(f, _)| f);
    match (crate::projord::ring_fraction(), own) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A snapshot of the signals above, read by the bar once a frame.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Signals {
    pub transfer: bool,
    pub search: bool,
    pub speak: f32,
    /// How loud a clip Pano plays is (clip/), 0 to 1: the orb ripples with it too, but Pano's
    /// own voice takes over while it speaks.
    pub sound: f32,
    pub retries: u64,
    pub unclear: u64,
    pub offline: bool,
    /// Pano holds the mouse and keyboard ([`in_control`]), where its pointer is, and the number
    /// of its newest [`hand`].
    pub control: bool,
    pub pointer: Option<(f32, f32)>,
    pub hands: u64,
}

pub fn read() -> Signals {
    Signals {
        transfer: TRANSFERS.load(Ordering::SeqCst) > 0,
        search: SEARCHES.load(Ordering::SeqCst) > 0,
        speak: f32::from_bits(SPEAKING.load(Ordering::Relaxed)),
        sound: crate::clip::level(),
        retries: RETRIES.load(Ordering::Relaxed),
        unclear: UNCLEAR.load(Ordering::Relaxed),
        offline: OFFLINE_SINCE.lock().ok().and_then(|s| *s).is_some_and(|s| s.elapsed() < OFFLINE_FOR),
        control: CONTROL.load(Ordering::SeqCst),
        pointer: POINTER.lock().ok().and_then(|p| *p),
        hands: HAND_SEQ.load(Ordering::SeqCst),
    }
}

// --- Motion --------------------------------------------------------------------------------------

/// The bar's spring (stiffness 180, damping 0.8), in logical pixels or fractions.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spring {
    pub p: f32,
    pub v: f32,
}

impl Spring {
    pub(crate) const fn at(p: f32) -> Spring {
        Spring { p, v: 0.0 }
    }

    /// Toward `target`; `snap` (reduce motion) jumps straight there.
    pub(crate) fn step(&mut self, target: f32, dt: f32, snap: bool) {
        if snap {
            self.p = target;
            self.v = 0.0;
            return;
        }
        let (k, z) = (180.0f32, 0.8f32);
        let h = dt / 4.0;
        for _ in 0..4 {
            let a = k * (target - self.p) - 2.0 * z * k.sqrt() * self.v;
            self.v += a * h;
            self.p += self.v * h;
        }
    }

    pub(crate) fn moving(&self, target: f32, eps: f32) -> bool {
        (self.p - target).abs() > eps || self.v.abs() > eps * 10.0
    }
}

/// The usage ring: shown under half left, around an orb 17% smaller, 21 px from its centre,
/// 3 px wide.
const RING_FROM: f32 = 0.5;
pub(crate) const RING_SHRINK: f32 = 0.17;
pub(crate) const RING_R: f32 = 21.0;
pub(crate) const RING_W: f32 = 3.0;
pub(crate) const ORB_R: f32 = 16.0;
/// How long an event's motion runs (shake, nod, pop), and a finished step's spot.
const SHAKE: f32 = 0.18;
const NOD: f32 = 0.18;
const POP: f32 = 0.13;
const DOT: f32 = 0.9;
/// A small orb's radius (the download's six, and the mini bubble while Pano holds the mouse and
/// keyboard), at 100%.
const SMALL_R: f32 = 5.0;
/// How long the mini bubble takes to grow in or shrink away.
const HAND_FADE: f32 = 0.3;
/// Orange after a retry, for this long.
const RETRY_ORANGE: f32 = 2.6;

/// The orb's motion, advanced once a frame by the bar.
pub(crate) struct Orb {
    pub sig: Signals,
    synced: bool,
    transfer: Spring,
    rot: f32,
    search: Spring,
    ang: f32,
    speak: f32,
    /// The rim's colour sweep, turning faster while Pano speaks.
    sweep: f32,
    shake_at: f32,
    nod_at: f32,
    pop_at: f32,
    dot_at: f32,
    orange_until: f32,
    dx: Spring,
    scale: Spring,
    usage: Option<f32>,
    pub ring: Spring,
    pub ring_f: Spring,
    /// A retry, or "no internet", began since the bar last looked (for its words).
    retried: bool,
    went_offline: bool,
    /// The mini bubble while Pano holds the mouse and keyboard: how far it has grown in (0 to 1),
    /// its angle round the orb (unwrapped, so it turns the short way) and where it's turning to,
    /// and when Pano last clicked.
    hand_k: f32,
    hand_ang: Spring,
    hand_goal: f32,
    /// Held buttons or keys, and the mini bubble's size for it (1, or a little smaller held).
    held: u32,
    hand_size: Spring,
    /// Ripples running: when each starts, what started it, and how long it runs.
    ripples: Vec<Ripple>,
}

/// One ripple through the bubble ([`Orb::ripples`]).
#[derive(Clone, Copy, Debug)]
struct Ripple {
    at: f32,
    from: Origin,
    /// A key's small quick ripple, or a click's across the bubble.
    small: bool,
}

#[derive(Clone, Copy, Debug)]
enum Origin {
    /// The mini bubble.
    Hand,
    /// The side opposite it.
    Opposite,
    /// The orb's side this way (radians).
    Side(f32),
}

/// Most ripples kept at once, the gap between a double click's, a key's in a burst, and how
/// small the mini bubble gets while held.
const RIPPLES: usize = 12;
const CLICK_GAP: f32 = 0.1;
const KEY_GAP: f32 = 0.06;
const KEYS_SHOWN: u32 = 6;
const HELD_SIZE: f32 = 0.75;

impl Default for Orb {
    fn default() -> Self {
        Orb {
            sig: Signals::default(),
            synced: false,
            transfer: Spring::at(0.0),
            rot: 0.0,
            search: Spring::at(0.0),
            ang: 0.0,
            speak: 0.0,
            sweep: 0.0,
            shake_at: f32::NEG_INFINITY,
            nod_at: f32::NEG_INFINITY,
            pop_at: f32::NEG_INFINITY,
            dot_at: f32::NEG_INFINITY,
            orange_until: f32::NEG_INFINITY,
            dx: Spring::at(0.0),
            scale: Spring::at(1.0),
            usage: None,
            ring: Spring::at(0.0),
            ring_f: Spring::at(1.0),
            retried: false,
            went_offline: false,
            hand_k: 0.0,
            hand_ang: Spring::at(0.0),
            hand_goal: 0.0,
            held: 0,
            hand_size: Spring::at(1.0),
            ripples: Vec::new(),
        }
    }
}

impl Orb {
    /// New signals. Retries and "didn't catch that" from before the first look, or while the
    /// bar is hidden, don't replay later.
    pub fn set_signals(&mut self, s: Signals, t: f32, shown: bool) {
        if self.synced && shown {
            if s.retries != self.sig.retries {
                self.shake_at = t;
                self.orange_until = t + RETRY_ORANGE;
                self.retried = true;
            }
            if s.unclear != self.sig.unclear {
                self.nod_at = t;
            }
            if s.offline && !self.sig.offline {
                self.went_offline = true;
            }
            if s.hands != self.sig.hands && s.control {
                for h in hands_since(self.sig.hands) {
                    self.feed(h, t);
                }
            }
        }
        if !s.control {
            self.held = 0;
        }
        self.synced = true;
        self.sig = s;
    }

    pub fn set_usage(&mut self, left: Option<f32>) {
        self.usage = left.map(|f| f.clamp(0.0, 1.0));
    }

    /// A step finished (the next one started): a bright spot runs round once.
    pub fn step_done(&mut self, t: f32) {
        self.dot_at = t;
    }

    /// Something lasting is done (green): one soft pop.
    pub fn pop(&mut self, t: f32) {
        self.pop_at = t;
    }

    /// Whether a retry began since the last call.
    pub fn take_retried(&mut self) -> bool {
        std::mem::take(&mut self.retried)
    }

    /// Whether "no internet" began since the last call.
    pub fn take_went_offline(&mut self) -> bool {
        std::mem::take(&mut self.went_offline)
    }

    /// Keeps the bar up: something long is downloading, or the six are still merging.
    pub fn holds_open(&self) -> bool {
        self.sig.transfer || self.transfer.p > 0.02
    }

    /// Orange while the words' tone is normal: a retry just now, or no internet.
    pub fn wants_orange(&self, t: f32) -> bool {
        self.sig.offline || t < self.orange_until
    }

    fn ring_target(&self) -> (f32, f32) {
        match self.usage {
            Some(f) if f < RING_FROM => (1.0, f),
            Some(f) => (0.0, f),
            None => (0.0, self.ring_f.p),
        }
    }

    pub fn step(&mut self, dt: f32, t: f32, reduce: bool) {
        let s = self.sig;
        self.transfer.step(if s.transfer { 1.0 } else { 0.0 }, dt, reduce);
        self.search.step(if s.search { 1.0 } else { 0.0 }, dt, reduce);
        if !reduce {
            self.rot += dt * 0.55 * self.transfer.p.clamp(0.0, 1.0);
            self.ang += dt * 2.4;
        }
        // Pano's voice first; a clip's sound only while Pano is quiet, a little softer.
        let lvl = if s.speak > 0.01 { s.speak } else { s.sound * 0.7 };
        let k = if lvl > self.speak { 22.0 } else { 7.0 };
        self.speak += (lvl - self.speak) * (1.0 - (-k * dt).exp());
        if self.speak < 0.002 && lvl <= 0.0 {
            self.speak = 0.0;
        }
        self.sweep += dt * (0.8 + 1.4 * (self.speak * 4.0).min(1.0));
        let u = t - self.shake_at;
        let dx = if reduce || u >= SHAKE { 0.0 } else if u < 0.08 { 8.0 } else { -6.0 };
        self.dx.step(dx, dt, reduce);
        let sc = if reduce {
            1.0
        } else if t - self.nod_at < NOD {
            0.78
        } else if t - self.pop_at < POP {
            1.2
        } else {
            1.0
        };
        self.scale.step(sc, dt, reduce);
        let (ring, ring_f) = self.ring_target();
        self.ring.step(ring, dt, reduce);
        self.ring_f.step(ring_f, dt, reduce);
        let want = if s.control { 1.0 } else { 0.0 };
        self.hand_k = if self.hand_k < want { (self.hand_k + dt / HAND_FADE).min(1.0) } else { (self.hand_k - dt / HAND_FADE).max(0.0) };
        self.hand_ang.step(self.hand_goal, dt, reduce);
        self.hand_size.step(if self.held > 0 { HELD_SIZE } else { 1.0 }, dt, reduce);
        self.ripples.retain(|r| t - r.at < crate::ripple::life(r.small));
    }

    /// One thing Pano's hands did, at `t` (the bar's clock).
    pub(crate) fn feed(&mut self, h: Hand, t: f32) {
        let mut add = |at: f32, from: Origin, small: bool| {
            if self.ripples.len() >= RIPPLES {
                self.ripples.remove(0);
            }
            self.ripples.push(Ripple { at, from, small });
        };
        match h {
            Hand::Pointer { .. } => {}
            Hand::Click { count, right } => {
                for i in 0..count.clamp(1, 3) {
                    add(t + i as f32 * CLICK_GAP, if right { Origin::Opposite } else { Origin::Hand }, false);
                }
            }
            Hand::Keys(n) => {
                for i in 0..n.min(KEYS_SHOWN) {
                    add(t + i as f32 * KEY_GAP, Origin::Hand, true);
                }
            }
            Hand::Scroll { dx, dy } => {
                let a = if dx.hypot(dy) > 0.0 { dy.atan2(dx) } else { PI / 2.0 };
                add(t, Origin::Side(a), true);
                add(t + KEY_GAP, Origin::Side(a), true);
            }
            Hand::Press => self.held += 1,
            Hand::Release => {
                if self.held > 0 {
                    self.held -= 1;
                    add(t, Origin::Hand, false);
                }
            }
        }
    }

    /// Faces the mini bubble towards `angle` (radians, screen y down), turning the short way.
    /// While it isn't showing it's simply put there, so it appears facing the pointer.
    pub(crate) fn face(&mut self, angle: f32) {
        let mut turn = (angle - self.hand_goal) % TAU;
        if turn > PI {
            turn -= TAU;
        } else if turn < -PI {
            turn += TAU;
        }
        self.hand_goal += turn;
        if self.hand_k <= 0.0 {
            self.hand_ang = Spring::at(self.hand_goal);
        }
    }

    /// The mini bubble's centre round an orb resting at (`cx`, `cy`), while it shows.
    fn hand_at(&self, cx: f32, cy: f32, dpi: f32) -> Option<(f32, f32)> {
        (self.hand_k > 0.0).then(|| {
            let a = self.hand_ang.p;
            (cx + a.cos() * RING_R * dpi, cy + a.sin() * RING_R * dpi)
        })
    }

    /// The ripples running through the bubble at `t`, round an orb resting at (`cx`, `cy`): where
    /// each starts, how old it is, and whether it's a key's small one.
    pub fn ripples(&self, t: f32, cx: f32, cy: f32, dpi: f32) -> Vec<(f32, f32, f32, bool)> {
        let Some((hx, hy)) = self.hand_at(cx, cy, dpi) else { return Vec::new() };
        let r = RING_R * dpi;
        self.ripples
            .iter()
            .filter(|p| t >= p.at)
            .map(|p| {
                let (x, y) = match p.from {
                    Origin::Hand => (hx, hy),
                    Origin::Opposite => (2.0 * cx - hx, 2.0 * cy - hy),
                    Origin::Side(a) => (cx + a.cos() * r, cy + a.sin() * r),
                };
                (x, y, t - p.at, p.small)
            })
            .collect()
    }

    /// Whether the next frame would look different.
    pub fn animating(&self, t: f32, reduce: bool) -> bool {
        let (ring, ring_f) = self.ring_target();
        let s = self.sig;
        (s.transfer && !reduce)
            || self.transfer.moving(if s.transfer { 1.0 } else { 0.0 }, 0.002)
            || (s.search && !reduce)
            || self.search.moving(if s.search { 1.0 } else { 0.0 }, 0.002)
            || self.speak > 0.0
            || (!reduce && t - self.dot_at < DOT)
            || self.dx.moving(0.0, 0.05)
            || self.scale.moving(1.0, 0.002)
            || t - self.shake_at < SHAKE
            || t - self.nod_at < NOD
            || t - self.pop_at < POP
            || self.ring.moving(ring, 0.002)
            || self.ring_f.moving(ring_f, 0.001)
            || (s.offline && !reduce)
            || self.hand_k != if s.control { 1.0 } else { 0.0 }
            || (self.hand_k > 0.0 && self.hand_ang.moving(self.hand_goal, 0.002))
            || !self.ripples.is_empty()
            || self.hand_size.moving(if self.held > 0 { HELD_SIZE } else { 1.0 }, 0.002)
    }

    /// Works out this frame's orb once, for [`Frame::paint`] to use per pixel.
    pub fn frame(&self, l: &Look) -> Frame {
        let d = l.dpi;
        let t = l.t;
        let reduce = l.reduce;
        let listen = l.listen;
        let speak = if reduce { 0.0 } else { self.speak.min(1.0) };
        let (cx, cy) = (l.x, l.y);
        let k = self.transfer.p.max(0.0);
        let q = k.clamp(0.0, 1.15);
        let sk = self.search.p.max(0.0);
        let ring = self.ring.p.clamp(0.0, 1.2);
        // The main orb: its size from every state at once.
        let big = (16.0 - 11.0 * q).max(3.5) / 16.0;
        let r = ORB_R
            * d
            * l.breath
            * (1.0 + 0.12 * listen)
            * (1.0 + 0.05 * speak)
            * (1.0 - RING_SHRINK * self.ring.p.max(0.0))
            * (1.0 - 0.18 * sk.min(1.2))
            * self.scale.p.max(0.0)
            * big;
        let rr = 15.0 * k * d;
        let (mx, my) = (cx + self.dx.p * d + self.rot.cos() * rr, cy + self.rot.sin() * rr);
        let amp = if reduce || q > 0.5 { 0.0 } else { 0.018 + 0.06 * listen + 0.11 * speak };
        let p = l.pitch + (0.75 - l.pitch) * (speak * 4.0).min(1.0);
        let mut edge = [0f32; ANGLES];
        let mut sweep = [0f32; ANGLES];
        let mut wobble = [0f32; ANGLES];
        for i in 0..ANGLES {
            let th = i as f32 / ANGLES as f32 * TAU - PI;
            let w = 0.5 * (2.0 * th + t * 0.9).sin()
                + (1.0 - p) * (3.0 * th + t * 2.1).sin()
                + p * (6.0 * th - t * 3.4).sin()
                + 0.25 * p * (8.0 * th + t * 4.7).sin();
            edge[i] = r * (1.0 + amp * w);
            sweep[i] = 0.5 + 0.5 * (th + self.sweep).sin();
            wobble[i] = 1.0 + 0.04 * (4.0 * th + t * 2.3).sin();
        }
        let mut waves = [(0f32, 0f32, 0f32); 2];
        let mut n_waves = 0;
        for i in 0..2 {
            let life = 1.0 - (t * (0.7 + 0.5 * p) + i as f32 * 0.5).fract();
            let w = (r + 1.5 * d + (1.0 - life) * 10.0 * d, listen * life * life * 0.8, life);
            if w.1 > 0.01 {
                waves[n_waves] = w;
                n_waves += 1;
            }
        }
        // Small orbs: the download's five others (behind the big one), and the search's moon
        // (behind it on the far side of its orbit). Behind ones first in the list.
        let mut behind: Vec<Small> = Vec::with_capacity(6);
        let mut front: Vec<Small> = Vec::with_capacity(2);
        if k > 0.001 {
            let sm = SMALL_R * q.min(1.1) * d;
            let f = k.clamp(0.0, 1.05);
            for i in (1..=5).rev() {
                let a = self.rot + i as f32 * TAU / 6.0 * f;
                let br = if reduce { 1.0 } else { 1.0 + 0.07 * (TAU * t / 1.6 + i as f32 * 1.05).sin() };
                behind.push(Small { x: cx + a.cos() * rr, y: cy + a.sin() * rr, r: sm * br });
            }
        }
        if sk > 0.001 {
            let ds = self.ang.sin();
            let moon = Small {
                x: mx + self.ang.cos() * 21.0 * sk * d,
                y: my + ds * 7.0 * sk * d,
                r: (4.0 * sk * (1.0 + 0.15 * ds)).max(0.0) * d,
            };
            if ds < 0.0 { behind.push(moon) } else { front.push(moon) }
        }
        // Pano holds the mouse and keyboard: one small orb on the ring's circle, the way it last
        // moved the mouse, growing in and shrinking away.
        if let Some((x, y)) = self.hand_at(cx, cy, d) {
            front.push(Small { x, y, r: SMALL_R * smoothstep(0.0, 1.0, self.hand_k) * self.hand_size.p.max(0.0) * d });
        }
        let n_behind = behind.iter().filter(|s| s.r >= 0.4 * d).count();
        let mut smalls = [Small::default(); 7];
        let mut n_small = 0;
        for s in behind.iter().chain(front.iter()).filter(|s| s.r >= 0.4 * d).take(7) {
            smalls[n_small] = *s;
            n_small += 1;
        }
        let n_behind = n_behind.min(n_small);
        // A finished step: a bright spot once round the inside.
        let u = (t - self.dot_at) / DOT;
        let dot = (!reduce && (0.0..=1.0).contains(&u)).then(|| {
            let e = if u < 0.5 { 2.0 * u * u } else { 1.0 - 2.0 * (1.0 - u) * (1.0 - u) };
            let a = -PI / 2.0 + TAU * e;
            (mx + a.cos() * r * 0.74, my + a.sin() * r * 0.74, (PI * u).sin())
        });
        let alpha = if !self.sig.offline {
            1.0
        } else if reduce {
            0.8
        } else {
            0.55 + 0.45 * (0.5 + 0.5 * (TAU * t / 2.4).cos())
        };
        // The ring, round the orb's place.
        let ring_f = self.ring_f.p.clamp(0.0, 1.0);
        let ring_r = RING_R * d;
        let ring_half = RING_W / 2.0 * d;
        let sweep_end = ring_f * TAU;
        // Where anything is drawn: a box round it all.
        let mut reach = (mx - cx).hypot(my - cy) + r * (1.0 + 2.0 * amp) + 14.0 * d;
        if ring > 0.01 {
            reach = reach.max(ring_r + ring_half + d);
        }
        for s in &smalls[..n_small] {
            reach = reach.max((s.x - cx).hypot(s.y - cy) + s.r + 10.0 * d);
        }
        Frame {
            cx,
            cy,
            reach,
            mx,
            my,
            r,
            edge,
            sweep,
            wobble,
            glow: listen.max(speak * 0.3),
            listen,
            waves,
            n_waves,
            smalls,
            n_small,
            n_behind,
            dot,
            alpha,
            ring_a: ring.min(1.0),
            ring_f,
            ring_r,
            ring_half,
            ring_col: usage_colour(ring_f),
            sweep_end,
            cap: (ring_r * sweep_end.sin(), -ring_r * sweep_end.cos()),
            colors: l.colors,
            phase_cs: (self.sweep.cos(), self.sweep.sin()),
            dpi: d,
        }
    }
}

/// Directions the orb's edge is worked out for, once a frame.
const ANGLES: usize = 128;

/// What the bar knows that the orb's look depends on.
pub(crate) struct Look {
    /// The orb's resting centre on screen.
    pub x: f32,
    pub y: f32,
    pub dpi: f32,
    pub t: f32,
    pub colors: [[f32; 3]; 3],
    /// 1, or the busy breath.
    pub breath: f32,
    /// The user's voice level while listening (0 otherwise), and its pitch.
    pub listen: f32,
    pub pitch: f32,
    pub reduce: bool,
}

#[derive(Clone, Copy, Default, Debug)]
struct Small {
    x: f32,
    y: f32,
    r: f32,
}

/// One frame of the orb, ready to paint pixel by pixel.
pub(crate) struct Frame {
    cx: f32,
    cy: f32,
    reach: f32,
    mx: f32,
    my: f32,
    r: f32,
    edge: [f32; ANGLES],
    sweep: [f32; ANGLES],
    wobble: [f32; ANGLES],
    glow: f32,
    listen: f32,
    waves: [(f32, f32, f32); 2],
    n_waves: usize,
    smalls: [Small; 7],
    n_small: usize,
    n_behind: usize,
    dot: Option<(f32, f32, f32)>,
    alpha: f32,
    ring_a: f32,
    ring_f: f32,
    ring_r: f32,
    ring_half: f32,
    ring_col: [f32; 3],
    sweep_end: f32,
    cap: (f32, f32),
    colors: [[f32; 3]; 3],
    /// cos and sin of the rim sweep's phase.
    phase_cs: (f32, f32),
    dpi: f32,
}

impl Frame {
    /// The main orb's narrowest and widest radius this frame (app_icon.rs picks its moment by
    /// these).
    #[cfg(test)]
    pub fn edge_range(&self) -> (f32, f32) {
        self.edge.iter().fold((f32::MAX, 0.0), |(lo, hi), &e| (lo.min(e), hi.max(e)))
    }

    /// The main orb's radius, centre, and per direction its edge and rim sweep (app_icon.rs's
    /// SVG draws from these).
    #[cfg(test)]
    pub fn parts(&self) -> (f32, (f32, f32), &[f32], &[f32]) {
        (self.r, (self.mx, self.my), &self.edge, &self.sweep)
    }

    /// The main orb's edge in the direction (`ox`, `oy`) from its centre: the one [`Frame::paint`]
    /// uses (one of `ANGLES` steps) and the same edge smoothly between the steps, for drawing it
    /// far larger than the bar does (app_icon.rs).
    #[cfg(test)]
    pub fn edge_pair(&self, ox: f32, oy: f32) -> (f32, f32) {
        let p = (oy.atan2(ox) + PI) / TAU * ANGLES as f32;
        let k = (p as usize).min(ANGLES - 1);
        let f = p - k as f32;
        (self.edge[k], self.edge[k] + (self.edge[(k + 1) % ANGLES] - self.edge[k]) * f)
    }

    /// Paints the orb at (`bx`, `by`), in screen pixels of the unscaled bar, over colour `c`
    /// with alpha `a`. Returns at once for pixels away from it.
    #[inline]
    pub fn paint(&self, bx: f32, by: f32, cover: f32, c: &mut [f32; 3], a: &mut f32) {
        let (dx, dy) = (bx - self.cx, by - self.cy);
        if dx.abs() >= self.reach || dy.abs() >= self.reach {
            return;
        }
        let [c0, col, c2] = self.colors;
        let d = self.dpi;
        // The ring: a faint full track, and a round-ended arc from the top, clockwise, to
        // what's left.
        let od_c = dx.hypot(dy);
        if od_c >= self.reach {
            return;
        }
        // Only pixels on the ring's band can be on its track or arc (round ends included).
        if self.ring_a > 0.01 && (od_c - self.ring_r).abs() < self.ring_half + 0.5 {
            let od = od_c;
            let track = (self.ring_half + 0.5 - (od - self.ring_r).abs()).clamp(0.0, 1.0);
            if track > 0.0 {
                over(c, a, [255.0; 3], track * 0.14 * self.ring_a * cover);
            }
            if self.ring_f > 0.002 {
                let mut ang = dx.atan2(-dy);
                if ang < 0.0 {
                    ang += TAU;
                }
                let dist = if ang <= self.sweep_end {
                    (od - self.ring_r).abs()
                } else {
                    dx.hypot(dy + self.ring_r).min((dx - self.cap.0).hypot(dy - self.cap.1))
                };
                let arc = (self.ring_half + 0.5 - dist).clamp(0.0, 1.0);
                if arc > 0.0 {
                    over(c, a, self.ring_col, arc * self.ring_a * cover);
                }
            }
        }
        let cover = cover * self.alpha;
        for s in &self.smalls[..self.n_behind] {
            self.small(s, bx, by, cover, c, a);
        }
        // The main orb: bubbly, never a plain disc. Its edge ripples (with your voice's pitch
        // while you speak, with Pano's while it speaks), the light colour sweeps round its rim
        // with the third catching the other side, a shine sits top left, and while you speak
        // waves roll out from it.
        let (ox, oy) = (bx - self.mx, by - self.my);
        // Usually the orb sits at its place: its distance is the one worked out above.
        let od = if self.mx == self.cx && self.my == self.cy { od_c } else { ox.hypot(oy) };
        if od < self.r * 1.25 + 14.0 * d {
            let k = (((oy.atan2(ox) + PI) / TAU * ANGLES as f32) as usize).min(ANGLES - 1);
            let (re, u) = (self.edge[k], self.sweep[k]);
            if od > re {
                let g = (-(od - re) / ((3.0 + 6.0 * self.glow) * d)).exp() * (0.3 + 0.45 * self.glow);
                over(c, a, mix(col, c0, 0.3 + 0.5 * u), g * cover);
            }
            for &(rr, ra, life) in &self.waves[..self.n_waves] {
                let rr = rr * self.wobble[k];
                let w = (1.0 - (od - rr).abs() / ((0.8 + 1.2 * self.listen) * d)).clamp(0.0, 1.0);
                if w > 0.0 {
                    over(c, a, mix(c0, c2, 1.0 - life), w * ra * cover);
                }
            }
            let oc = (re - od + 0.5).clamp(0.0, 1.0);
            if oc > 0.0 {
                let hd = (ox + 0.35 * self.r).hypot(oy + 0.4 * self.r) / (0.55 * self.r).max(0.1);
                let mut bc = body(self.colors, od / re.max(1.0), u, hd);
                if let Some((sx, sy, sa)) = self.dot {
                    let f = (1.0 - (bx - sx).hypot(by - sy) / (5.0 * d)).max(0.0);
                    bc = mix(bc, [255.0; 3], f * 0.95 * sa);
                }
                over(c, a, bc, oc * 0.96 * cover);
            }
        }
        for s in &self.smalls[self.n_behind..self.n_small] {
            self.small(s, bx, by, cover, c, a);
        }
    }

    /// A small orb: the same light and colours, a round edge, a softer glow.
    #[inline]
    fn small(&self, s: &Small, bx: f32, by: f32, cover: f32, c: &mut [f32; 3], a: &mut f32) {
        let (dx, dy) = (bx - s.x, by - s.y);
        let reach = s.r + 10.0 * self.dpi;
        if dx.abs() >= reach || dy.abs() >= reach {
            return;
        }
        let od = dx.hypot(dy);
        let [c0, col, _] = self.colors;
        // The rim's sweep, sin(angle + phase), from the direction without an atan2.
        let u = 0.5 + 0.5 * (dy * self.phase_cs.0 + dx * self.phase_cs.1) / od.max(1e-3);
        if od > s.r {
            let g = (-(od - s.r) / (3.0 * self.dpi)).exp() * 0.3;
            over(c, a, mix(col, c0, 0.3 + 0.5 * u), g * cover);
        }
        let oc = (s.r - od + 0.5).clamp(0.0, 1.0);
        if oc > 0.0 {
            let bc = body(self.colors, od / s.r.max(0.5), u, (dx + 0.35 * s.r).hypot(dy + 0.4 * s.r) / (0.55 * s.r));
            over(c, a, bc, oc * 0.96 * cover);
        }
    }
}

/// The orb's body colour at `rel` of the way to its edge, with the rim's sweep at `u` and `hd`
/// the distance from the shine (in shine radii): deep core, the light colour round the rim, the
/// third on the other side, white shine top left.
#[inline]
fn body([c0, col, c2]: [[f32; 3]; 3], rel: f32, u: f32, hd: f32) -> [f32; 3] {
    let rel = rel.min(1.0);
    let mut bc = mix(col, c0, smoothstep(0.2, 1.0, rel) * (0.35 + 0.65 * u));
    bc = mix(bc, c2, smoothstep(0.5, 1.0, rel) * 0.75 * (1.0 - u));
    mix(bc, [255.0; 3], (1.0 - hd).max(0.0).powi(2) * 0.6)
}

// --- The ring's colour ---------------------------------------------------------------------------

/// The ring's colour for what's left: green at half, orange at a quarter, red at none, blended in
/// OKLCH so it stays bright between them (no muddy brown). The bar's own green, orange and red.
pub(crate) fn usage_colour(left: f32) -> [f32; 3] {
    let tone = crate::overlay::tone;
    let (green, orange, red) = (tone("plus")[1], tone("warning")[1], tone("stop")[1]);
    let f = left.clamp(0.0, 0.5);
    let (a, b, t) = if f < 0.25 { (red, orange, f / 0.25) } else { (orange, green, (f - 0.25) / 0.25) };
    let (p, q) = (oklch(a), oklch(b));
    let mut dh = q[2] - p[2];
    if dh > PI {
        dh -= TAU;
    }
    if dh < -PI {
        dh += TAU;
    }
    let (l, ch, h) = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + dh * t);
    from_oklab([l, ch * h.cos(), ch * h.sin()])
}

/// sRGB (0-255) to OKLCH: lightness, chroma, hue in radians.
pub(crate) fn oklch(c: [f32; 3]) -> [f32; 3] {
    let lin = |u: f32| {
        let u = u / 255.0;
        if u <= 0.04045 { u / 12.92 } else { ((u + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let lab = [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ];
    [lab[0], lab[1].hypot(lab[2]), lab[2].atan2(lab[1])]
}

/// OKLab to sRGB (0-255), clipped.
fn from_oklab(o: [f32; 3]) -> [f32; 3] {
    let l = (o[0] + 0.396_337_78 * o[1] + 0.215_803_76 * o[2]).powi(3);
    let m = (o[0] - 0.105_561_346 * o[1] - 0.063_854_17 * o[2]).powi(3);
    let s = (o[0] - 0.089_484_18 * o[1] - 1.291_485_5 * o[2]).powi(3);
    let unlin = |u: f32| {
        let u = u.clamp(0.0, 1.0);
        255.0 * if u <= 0.003_130_8 { 12.92 * u } else { 1.055 * u.powf(1.0 / 2.4) - 0.055 }
    };
    [
        unlin(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        unlin(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        unlin(-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_headers() {
        let h = |pairs: &'static [(&'static str, &'static str)]| {
            move |n: &str| pairs.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string())
        };
        let anthropic = h(&[("anthropic-ratelimit-tokens-remaining", "30000"), ("anthropic-ratelimit-tokens-limit", "80000")]);
        assert_eq!(rate_limit_left(&anthropic), Some(0.375));
        let openai = h(&[("x-ratelimit-remaining-tokens", "900"), ("x-ratelimit-limit-tokens", "1000")]);
        assert_eq!(rate_limit_left(&openai), Some(0.9));
        assert_eq!(rate_limit_left(&h(&[])), None);
        assert_eq!(rate_limit_left(&h(&[("x-ratelimit-remaining-tokens", "5"), ("x-ratelimit-limit-tokens", "0")])), None);
    }

    #[test]
    fn speaking_level_from_rms() {
        assert_eq!(level_of(0.0), 0.0);
        assert_eq!(level_of(0.001), 0.0);
        assert!((level_of(0.2) - 1.0).abs() < 1e-6);
        assert!(level_of(0.02) > 0.4 && level_of(0.02) < 0.6);
    }
}

/// Every state drawn by the real bar code, saved as PNGs when PANORAM_ORB_DIR is set, and the
/// bar's frame time in each (run with `--ignored --nocapture`).
#[cfg(test)]
mod shots {
    use super::Signals;
    use crate::meter::Reading;
    use crate::overlay::{Area, Bar};
    use crate::ui_state::{Shown, Tone};

    const AREA: Area = Area { l: 0.0, t: 0.0, r: 1920.0, b: 1032.0 };
    const DT: f32 = 1.0 / 60.0;
    const QUIET: Reading = Reading { level: 0.0, pitch: 0.4, active: false };
    const TALK: Reading = Reading { level: 0.6, pitch: 0.5, active: true };

    fn msg(id: u64, text: &str, tone: Tone, sources: &[&str]) -> Shown {
        Shown { id, text: text.into(), message: true, tone, sources: sources.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn status(id: u64, text: &str) -> Shown {
        Shown { id, text: text.into(), message: false, tone: Tone::Normal, ..Default::default() }
    }

    /// The wallpaper behind the bar in the pictures (and its frosted background).
    fn wall(x: i32, y: i32) -> [u8; 3] {
        let f = ((x as f32 / 1920.0) * 0.6 + (y as f32 / 1032.0) * 0.4).clamp(0.0, 1.0);
        let a = [29.0, 49.0, 87.0];
        let b = [11.0, 16.0, 27.0];
        let mut c = [0u8; 3];
        for k in 0..3 {
            c[k] = (a[k] + (b[k] - a[k]) * f) as u8;
        }
        // A light window on the right, as in the mock-up, so the frost shows.
        if x > 1000 && y > 30 {
            c = [233, 237, 242];
        }
        c
    }

    fn frost(bar: &mut Bar) {
        let Some((x0, y0, w, h)) = bar.frame_rect() else { return };
        let (gx, gy, gw, gh) = (x0 - 80, y0 - 80, w as usize + 160, h as usize + 160);
        let mut bg = vec![0u8; gw * gh * 4];
        for j in 0..gh {
            for i in 0..gw {
                let c = wall(gx + i as i32, gy + j as i32);
                let o = (j * gw + i) * 4;
                bg[o] = c[2];
                bg[o + 1] = c[1];
                bg[o + 2] = c[0];
                bg[o + 3] = 255;
            }
        }
        bar.set_backdrop(&bg, gw * 4, gx, gy, gw, gh);
    }

    fn save(bar: &mut Bar, name: &str) {
        let Ok(dir) = std::env::var("PANORAM_ORB_DIR") else { return };
        frost(bar);
        let Some((x0, y0, w, h)) = bar.frame_rect() else { return };
        let (w, h) = (w as usize, h as usize);
        let mut buf = vec![0u8; w * h * 4];
        bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
        let (pad_x, pad_y) = (40i32, 30i32);
        let (cw, ch) = (w as u32 + 2 * pad_x as u32, h as u32 + 2 * pad_y as u32);
        let (ox, oy) = (x0 - pad_x, y0 - pad_y);
        let mut img = image::RgbImage::from_fn(cw, ch, |i, j| image::Rgb(wall(ox + i as i32, oy + j as i32)));
        for j in 0..h {
            for i in 0..w {
                let k = (j * w + i) * 4;
                let a = buf[k + 3] as f32 / 255.0;
                let px = img.get_pixel_mut(i as u32 + pad_x as u32, j as u32 + pad_y as u32);
                for (c, s) in [(0, 2), (1, 1), (2, 0)] {
                    px.0[c] = (buf[k + s] as f32 + px.0[c] as f32 * (1.0 - a)).min(255.0) as u8;
                }
            }
        }
        std::fs::create_dir_all(&dir).unwrap();
        img.save(format!("{dir}/{name}.png")).unwrap();
    }

    fn run(bar: &mut Bar, secs: f32, voice: Reading, busy: bool, shown: &Shown, sig: Signals) {
        for _ in 0..(secs / DT).round() as usize {
            bar.set_signals(sig);
            bar.step(DT, voice, busy, shown);
        }
    }

    /// A bar opened by speech, then showing `shown`.
    fn opened(dpi: f32) -> Bar {
        let mut bar = Bar::new(dpi, AREA);
        run(&mut bar, 0.6, TALK, false, &Shown::default(), Signals::default());
        bar
    }

    fn icon(rgb: [u8; 3]) -> image::RgbaImage {
        // A made-up site icon: a coloured disc with a white bar, transparent corners.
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
    }

    /// Each state, in the real bar: the orb moves as approved, and the bar's words and icons
    /// sit where they should.
    #[test]
    fn every_state() {
        let d = 2.0;
        let none = Shown::default();
        let q = Signals::default();

        // Downloading: six small orbs, turning; then merging back into one.
        let mut bar = opened(d);
        let dl = Signals { transfer: true, ..q };
        let line = status(1, "Downloading Pano's voice 40%");
        run(&mut bar, 2.0, QUIET, false, &line, dl);
        assert!(bar.animating(), "the six keep turning");
        save(&mut bar, "01-downloading");
        run(&mut bar, 0.05, QUIET, false, &msg(2, "Pano's voice is ready", Tone::Normal, &[]), q);
        save(&mut bar, "02-download-done-merging");
        run(&mut bar, 1.5, QUIET, false, &msg(2, "Pano's voice is ready", Tone::Normal, &[]), q);
        assert!(!bar.orb.holds_open(), "merged back");

        // Downloading keeps the bar up with nothing else holding it.
        let mut bar = Bar::new(d, AREA);
        run(&mut bar, 1.0, QUIET, false, &none, dl);
        assert!(bar.shown(), "a long download opens the bar");

        // Searching: a smaller orb with one small orb circling it, in front and behind.
        let mut bar = opened(d);
        let se = Signals { search: true, ..q };
        // The small orb turns 2.4 radians a second from when the bar opened: in front, to the
        // lower right, at 2.83 s; behind, to the upper left, at 4.03 s.
        run(&mut bar, 2.83 - 0.6, QUIET, true, &status(1, "Searching the web"), se);
        save(&mut bar, "03-searching-moon-in-front");
        run(&mut bar, 1.2, QUIET, true, &status(1, "Searching the web"), se);
        save(&mut bar, "04-searching-moon-behind");

        // Usage: no ring over half; under half, a ring green to orange to red.
        for (name, left, text) in [
            ("05-usage-over-half", 0.8, ""),
            ("06-usage-45", 0.45, ""),
            ("07-usage-20", 0.2, "20% of your usage left"),
            ("08-usage-5", 0.05, "5% of your usage left"),
        ] {
            let mut bar = opened(d);
            bar.set_usage(Some(left));
            let m = msg(1, text, Tone::Normal, &[]);
            let shown = if text.is_empty() { status(1, "Thinking") } else { m };
            run(&mut bar, 1.5, QUIET, text.is_empty(), &shown, q);
            save(&mut bar, name);
        }

        // Listening (waves), thinking (breath), speaking (Pano's voice ripples, no waves).
        let mut bar = Bar::new(d, AREA);
        run(&mut bar, 1.2, TALK, false, &none, q);
        save(&mut bar, "09-listening");
        let mut bar = opened(d);
        run(&mut bar, 1.0, QUIET, true, &status(1, "Thinking"), q);
        save(&mut bar, "10-thinking");
        let mut bar = opened(d);
        let sp = Signals { speak: 0.8, ..q };
        run(&mut bar, 1.0, QUIET, false, &msg(1, "I moved the bar to the left side.", Tone::Normal, &[]), sp);
        save(&mut bar, "11-speaking");

        // Working through steps: a bright spot runs round once for each one finished.
        let mut bar = opened(d);
        run(&mut bar, 0.8, QUIET, true, &status(1, "Opening Chrome"), q);
        run(&mut bar, 0.3, QUIET, true, &status(2, "Searching \u{2018}Hugging Face owner\u{2019}"), q);
        assert!(bar.animating());
        save(&mut bar, "12-steps-spot");

        // Waiting for your yes: red and still.
        let mut bar = opened(d);
        run(&mut bar, 1.5, QUIET, true, &msg(1, "Delete 3 files from Downloads?", Tone::Confirm, &[]), q);
        save(&mut bar, "13-waiting-for-yes");

        // Retrying: one shake, orange, and the words say so.
        let mut bar = opened(d);
        run(&mut bar, 0.6, QUIET, true, &status(1, "Thinking"), q);
        let re = Signals { retries: 1, ..q };
        run(&mut bar, 0.05, QUIET, true, &status(1, "Thinking"), re);
        save(&mut bar, "14-retrying-shake");
        run(&mut bar, 0.6, QUIET, true, &status(1, "Thinking"), re);
        save(&mut bar, "15-retrying");

        // Didn't catch that: orange, one nod.
        let mut bar = opened(d);
        run(&mut bar, 0.6, QUIET, false, &none, q);
        let un = Signals { unclear: 1, ..q };
        let said = msg(1, "Sorry, I didn't catch that. What should I call you?", Tone::Warning, &[]);
        run(&mut bar, 0.12, QUIET, false, &said, un);
        save(&mut bar, "16-didnt-catch-that-nod");

        // No internet: orange, dimming and brightening, and the words say so.
        let mut bar = opened(d);
        run(&mut bar, 0.5, QUIET, true, &status(1, "Thinking"), q);
        let off = Signals { offline: true, ..q };
        run(&mut bar, 1.2, QUIET, true, &status(1, "Thinking"), off);
        save(&mut bar, "17-no-internet");

        // Done: green, one soft pop.
        let mut bar = opened(d);
        run(&mut bar, 0.08, QUIET, false, &msg(1, "You're signed in to Projord.", Tone::Success, &[]), q);
        save(&mut bar, "18-done-pop");
        run(&mut bar, 1.0, QUIET, false, &msg(1, "You're signed in to Projord.", Tone::Success, &[]), q);
        save(&mut bar, "19-done");

        // Going to sleep: the bar closes into the circle, which shrinks away.
        let mut bar = opened(d);
        run(&mut bar, 0.5, QUIET, false, &status(1, "Done"), q);
        let mut n = 0;
        while bar.shown() && n < 60 * 20 && bar.frame_rect().is_some_and(|r| r.2 as f32 > 56.0 * d * 1.2) {
            run(&mut bar, DT, QUIET, false, &status(1, "Done"), q);
            n += 1;
        }
        save(&mut bar, "20-going-to-sleep");

        // Sources: one site, three sites overlapping (first on top), a connection, and an
        // ordinary reply with none. Icons not here yet show as a letter in grey.
        crate::icons::put_for_test("harbordaily.test", icon([200, 60, 50]));
        crate::icons::put_for_test("northtimes.test", icon([40, 120, 220]));
        crate::icons::put_for_test("conn-tunes", icon([30, 185, 84]));
        let mut bar = opened(d);
        run(&mut bar, 1.5, QUIET, false, &msg(1, "Harbor Daily says the vote passed 52 to 48.", Tone::Normal, &["harbordaily.test"]), q);
        save(&mut bar, "21-source-one-site");
        let mut bar = opened(d);
        run(&mut bar, 1.5, QUIET, false, &msg(1, "Three sites say the launch moved to March 4.", Tone::Normal, &["northtimes.test", "harbordaily.test", "westwire.test"]), q);
        save(&mut bar, "22-sources-three-sites");
        let mut bar = opened(d);
        run(&mut bar, 1.5, QUIET, false, &msg(1, "Now playing Northern Lights by Kai Rivers", Tone::Normal, &["conn-tunes"]), q);
        save(&mut bar, "23-source-connection");
        let mut bar = opened(d);
        run(&mut bar, 0.15, QUIET, false, &msg(1, "Harbor Daily says the vote passed 52 to 48.", Tone::Normal, &["harbordaily.test"]), q);
        save(&mut bar, "24-source-growing-in");
        let mut bar = opened(d);
        run(&mut bar, 1.5, QUIET, false, &msg(1, "I moved the bar to the left side.", Tone::Normal, &[]), q);
        save(&mut bar, "25-ordinary-reply");
    }

    /// The icons make room for themselves: the bar is wider by exactly their width.
    #[test]
    fn icons_widen_the_bar() {
        let q = Signals::default();
        let w = |sources: &[&str]| {
            let mut bar = opened(1.0);
            run(&mut bar, 2.0, QUIET, false, &msg(1, "Three sites say the launch moved.", Tone::Normal, sources), q);
            bar.frame_rect().unwrap().2
        };
        let (plain, one, three) = (w(&[]), w(&["a.test"]), w(&["a.test", "b.test", "c.test"]));
        // The window allows 8% for the bar's stretch while moving.
        use crate::bar_style::{HALF, ICON, ICON_STEP};
        assert!(((one - plain) as f32 - (ICON + HALF) * 1.08).abs() <= 2.0, "{plain} {one}");
        assert!(((three - plain) as f32 - (ICON + 2.0 * ICON_STEP + HALF) * 1.08).abs() <= 2.0, "{plain} {three}");
    }

    /// Reduce motion: no turning, shaking or pulsing, so the bar rests.
    #[test]
    fn reduce_motion_rests() {
        let mut bar = opened(1.0);
        bar.reduce = true;
        let sig = Signals { transfer: true, search: true, offline: true, ..Default::default() };
        run(&mut bar, 2.0, QUIET, false, &msg(1, "Downloading", Tone::Normal, &[]), sig);
        assert!(!bar.orb.animating(bar_t(&bar), true));
    }

    fn bar_t(bar: &Bar) -> f32 {
        bar.time()
    }

    /// Average ms to step and draw one frame of each state, at 150% scaling over a frosted
    /// backdrop. Run: cargo test --profile quick bar_frame_time -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bar_frame_time() {
        let q = Signals::default();
        let thinking = status(1, "Thinking");
        let pinned = Shown { pinned: true, ..msg(1, "Added 16 rows to Sales tracker", Tone::Normal, &[]) };
        let sourced = Shown { pinned: true, ..msg(1, "Three sites say the launch moved to March 4.", Tone::Normal, &["a.test", "b.test", "c.test"]) };
        let cases: Vec<(&str, Reading, bool, Shown, Option<f32>, Signals)> = vec![
            ("idle (a message, at rest)", QUIET, false, pinned.clone(), None, q),
            ("listening (waves)", TALK, false, Shown::default(), None, q),
            ("thinking (breath)", QUIET, true, thinking.clone(), None, q),
            ("usage ring", QUIET, true, thinking.clone(), Some(0.2), q),
            ("downloading (six orbs)", QUIET, true, thinking.clone(), None, Signals { transfer: true, ..q }),
            ("searching (circling orb)", QUIET, true, thinking.clone(), None, Signals { search: true, ..q }),
            ("speaking", QUIET, false, pinned.clone(), None, Signals { speak: 0.7, ..q }),
            ("no internet (pulse)", QUIET, true, thinking.clone(), None, Signals { offline: true, ..q }),
            ("three source icons (at rest)", QUIET, false, sourced, None, q),
        ];
        for (name, voice, busy, shown, usage, sig) in cases {
            let mut bar = Bar::new(1.5, AREA);
            bar.set_usage(usage);
            let open_voice = if shown.message { QUIET } else { TALK };
            run(&mut bar, 2.0, open_voice, busy, &shown, sig);
            run(&mut bar, 4.0, voice, busy, &shown, sig);
            frost(&mut bar);
            // The fastest of 10 batches of 60 frames: other programs running on the computer
            // only ever slow a batch down.
            let mut buf = Vec::new();
            let mut best = f64::MAX;
            for _ in 0..10 {
                let start = std::time::Instant::now();
                for _ in 0..60 {
                    bar.set_signals(sig);
                    bar.step(DT, voice, busy, &shown);
                    let (x0, y0, fw, fh) = bar.frame_rect().unwrap();
                    let (fw, fh) = (fw as usize, fh as usize);
                    buf.clear();
                    buf.resize(fw * fh * 4, 0);
                    bar.render(&mut buf, fw, fh, x0 as f32, y0 as f32);
                }
                best = best.min(start.elapsed().as_secs_f64() * 1000.0 / 60.0);
            }
            let ms = best;
            let (_, _, w, h) = bar.frame_rect().unwrap();
            println!("{name:32} {w:4}x{h:<3} {ms:6.3} ms/frame  animating {}", bar.animating());
        }
    }
}

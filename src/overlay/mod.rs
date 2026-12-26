//! Pano's island bar: a dark, rounded bar floating near the top middle of the screen, with
//! Panoram's orb inside it on the left and what Pano is doing or saying to its right.
//!
//! It shows only while Pano is in use: from when you start talking, through the task, until the
//! reply has had its reading time. It opens from a small circle that grows in from nothing, widens
//! into a pill on a soft spring, grows with its text, and closes back into the circle, which
//! shrinks away. The orb's colour says how careful to be: blue normally, orange for a warning, red
//! only when Pano asks before doing something destructive (the words always say it too), green
//! for a moment when something lasting is confirmed. No glow around the bar.
//!
//! You can drag the bar anywhere; dropped near the top middle it docks there, near an edge it
//! snaps to it. A click without dragging opens the chat. Voice commands move or clear it
//! (router.rs `bar_command`). The spot is remembered between sessions.
//!
//! Windows: a click-through, always-on-top layered window just big enough for the bar, which
//! moves with the bar. It's marked `WDA_EXCLUDEFROMCAPTURE`, so it never shows in
//! screenshots: the AI never sees it, and the screen-change detector never reacts to it. When a
//! program comes to the front it's put back on top, so full-screen games don't cover it. It draws
//! only while something changes, and sleeps while hidden until speech or a caption wakes it.
//!
//! macOS and Linux: the same bar in the window bar_window.rs makes there (a panel on macOS, an
//! X11 window on Linux), driven by the same steps in [`other`]. See bar_window for how each one
//! lets clicks through and stays out of Panoram's screen pictures.
//!
//! The drawing ([`Bar`]) is plain Rust into a pixel buffer, the same on every platform; only the
//! window around it is per platform. tests/bar holds pictures of its states, which every
//! platform's tests compare against (bar_snapshots.rs).

use crate::ease::{mix, smoothstep};
use crate::meter::Reading;
use crate::ui_state::{BarCommand, Col, Links, Shown, Tone};

// The bar's state (bar.rs), its drawing (render.rs) and text (text.rs), the same on every
// platform; the window around it, per platform (windows.rs, other.rs).
mod bar;
mod render;
mod text;
#[cfg(windows)]
mod windows;
#[cfg(not(windows))]
mod other;
#[cfg(test)]
mod tests;

pub(crate) use render::over;
pub use render::{orb_colors, orb_spot};
pub(crate) use text::*;

#[cfg(windows)]
pub use windows::Overlay;

/// Something changed that the bar should look at now (speech started, a caption, busy changed, a
/// voice command). The overlay sleeps between changes.
pub fn wake() {
    #[cfg(windows)]
    windows::wake();
    #[cfg(not(windows))]
    other::wake();
}

/// Panoram's start: the bar opens big in the middle of the screen, waits `hold` seconds (the
/// first start's intro sound), then springs to its spot and size like any other move. The very
/// first start (`first`) shows the orb alone at first, its dark circle growing in on the way.
pub fn intro(hold: f32, first: bool) {
    if let Ok(mut i) = INTRO.lock() {
        *i = Some((hold, first));
    }
    if let Ok(mut e) = INTRO_ENDS.lock() {
        // Held, then about this long on the spring to its spot.
        *e = Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(hold + 0.7));
    }
    wake();
}

static INTRO_ENDS: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Whether the first intro has played to its end, on this computer (config.rs `intro_played`).
static FIRST_INTRO_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The first intro just reached its end, for main.rs to keep.
static FIRST_INTRO_FINISHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the first intro has played to its end before (from the saved settings, at start).
pub fn set_first_intro_done(done: bool) {
    FIRST_INTRO_DONE.store(done, std::sync::atomic::Ordering::SeqCst);
}

/// The bar finished the first intro.
fn first_intro_finished() {
    FIRST_INTRO_DONE.store(true, std::sync::atomic::Ordering::SeqCst);
    FIRST_INTRO_FINISHED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// True once after the first intro has played to its end, so it's saved as played.
pub fn take_first_intro_finished() -> bool {
    FIRST_INTRO_FINISHED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Panoram opening, at start and on waking: the start chime and the bar opening big in the middle
/// then gliding to its spot. Until the first intro has played to its end (it was cut off by quitting
/// or going to sleep, say), the first intro instead, with its own sound. Returns whether it was
/// the first intro.
pub fn opening() -> bool {
    if FIRST_INTRO_DONE.load(std::sync::atomic::Ordering::SeqCst) {
        crate::chime::play(crate::chime::Sound::Start);
        intro(0.0, false);
        false
    } else {
        let length = crate::chime::play(crate::chime::Sound::Intro);
        intro(length.as_secs_f32(), true);
        true
    }
}

/// Waits until the start's intro is over, so Pano doesn't talk over its sound.
pub fn wait_for_intro() {
    let ends = INTRO_ENDS.lock().ok().and_then(|e| *e);
    if let Some(at) = ends {
        let now = std::time::Instant::now();
        if at > now {
            std::thread::sleep(at - now);
        }
    }
}

static INTRO: std::sync::Mutex<Option<(f32, bool)>> = std::sync::Mutex::new(None);

/// Where the bar is on screen while it shows (pixels: left, top, right, bottom), for the watch
/// that moves it off what matters (uncover.rs).
static BAR_RECT: std::sync::Mutex<Option<[i32; 4]>> = std::sync::Mutex::new(None);

/// The bar's six spots while it shows (see [`Bar::spots`]), in pixels.
static SPOTS: std::sync::Mutex<Vec<(bool, Col, [i32; 4])>> = std::sync::Mutex::new(Vec::new());

/// A move asked for by the watch (uncover.rs): off a place, or to a spot.
#[derive(Clone, Copy)]
enum Uncover {
    Off([i32; 4]),
    To(bool, Col),
}

static UNCOVER: std::sync::Mutex<Option<Uncover>> = std::sync::Mutex::new(None);

/// Panoram is quitting: the bar closes the way it always does (back to the circle, which shrinks
/// away) and doesn't open again.
static LEAVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether the bar is on screen (closing included), for quitting once it's gone.
static SHOWING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Closes the bar for good, with its closing animation (see [`LEAVING`]).
pub fn leave() {
    LEAVING.store(true, std::sync::atomic::Ordering::SeqCst);
    wake();
}

/// Whether the bar is on screen, closing included.
pub fn showing() -> bool {
    SHOWING.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn bar_rect() -> Option<[i32; 4]> {
    BAR_RECT.lock().ok().and_then(|r| *r)
}

/// The bar's six spots (top or bottom; left, middle or right) and where each is, in pixels.
pub fn spots() -> Vec<(bool, Col, [i32; 4])> {
    SPOTS.lock().map(|s| s.clone()).unwrap_or_default()
}

fn publish(bar: &Bar) {
    crate::uncover::start();
    SHOWING.store(bar.shown(), std::sync::atomic::Ordering::SeqCst);
    let r =(bar.shown() && !bar.closing).then(|| {
        let (x, y, w, h) = bar.outline();
        [x as i32, y as i32, (x + w) as i32, (y + h) as i32]
    });
    if let Ok(mut s) = BAR_RECT.lock() {
        *s = r;
    }
    if let Ok(mut s) = SPOTS.lock() {
        s.clear();
        if r.is_some() {
            s.extend(bar.spots().into_iter().map(|(top, col, q)| (top, col, q.map(|v| v as i32))));
        }
    }
}

/// Asks the bar to move off this place (pixels). It stays if the user has it in hand.
pub fn uncover(r: [i32; 4]) {
    if let Ok(mut s) = UNCOVER.lock() {
        *s = Some(Uncover::Off(r));
    }
    wake();
}

/// Asks the bar to go to this spot (it stays if the user has it in hand).
pub fn uncover_to(top: bool, col: Col) {
    if let Ok(mut s) = UNCOVER.lock() {
        *s = Some(Uncover::To(top, col));
    }
    wake();
}

fn take_uncover() -> Option<Uncover> {
    UNCOVER.lock().ok()?.take()
}

/// How long after the user puts the bar somewhere it isn't moved off things (seconds).
const PLACED_HOLD: f32 = 15.0;
/// How long after moving off something on its own the bar stays before it may move on its own
/// again (seconds): it settles somewhere instead of trying spot after spot.
const SETTLE: f32 = 4.0;

fn take_intro() -> Option<(f32, bool)> {
    INTRO.lock().ok()?.take()
}

#[cfg(not(windows))]
pub use other::{check, Overlay};

// Sizes, colours and the text style: the bubble's one style set (bar_style.rs). Sizes are at 100%
// display scaling, times `dpi`.
use crate::bar_style::{look, CIRCLE, CONTENT_X, EDGE, LINE, MAX_TEXT_W, MIN_TEXT_W, ORB_C, PAD, TEXT_PX};

/// The orb's three colours (highlight, body, rim) for a tone: Pano's blue, orange for a warning,
/// red waiting for a yes, green for something lasting done (Projord's orb colours).
pub(crate) fn tone(name: &str) -> [[f32; 3]; 3] {
    look().orb(name)
}

/// The frosted background: what's behind the bar, shrunk by BLUR_SCALE, blurred, then darkened
/// toward the bar's colour by BLUR_TINT so white text always reads. BLUR_PAD is the extra area
/// read around the bar (so the blur near its edge has something to draw from), BLUR_EVERY how
/// often it's read while the bar is up.
const BLUR_SCALE: usize = 4;
const BLUR_RADIUS: usize = 6;
const BLUR_TINT: f32 = 0.72;
const BLUR_PAD: f32 = 48.0;
pub(crate) const BLUR_EVERY: std::time::Duration = std::time::Duration::from_millis(100);
/// How often the bubble redraws while only the payment card turns: it turns slowly, so 20 times
/// a second looks as smooth as 60 for a third of the work.
const CARD_FRAME: std::time::Duration = std::time::Duration::from_millis(50);

/// What's behind the bar, small and blurred, placed in screen pixels.
struct Backdrop {
    x: f32,
    y: f32,
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
    /// A rough fingerprint, to skip redrawing when nothing behind changed.
    key: u64,
}

impl Backdrop {
    /// From a BGRA screen picture of `w` x `h` at (`x`, `y`), `stride` bytes a row.
    fn new(bgra: &[u8], stride: usize, x: i32, y: i32, w: usize, h: usize) -> Backdrop {
        let (lw, lh) = (w.div_ceil(BLUR_SCALE).max(1), h.div_ceil(BLUR_SCALE).max(1));
        let mut px = vec![[0f32; 3]; lw * lh];
        for (ly, row) in px.chunks_mut(lw).enumerate() {
            for (lx, out) in row.iter_mut().enumerate() {
                let (mut sum, mut n) = ([0f32; 3], 0f32);
                for sy in ly * BLUR_SCALE..((ly + 1) * BLUR_SCALE).min(h) {
                    for sx in lx * BLUR_SCALE..((lx + 1) * BLUR_SCALE).min(w) {
                        let o = sy * stride + sx * 4;
                        if o + 2 < bgra.len() {
                            sum[0] += bgra[o + 2] as f32;
                            sum[1] += bgra[o + 1] as f32;
                            sum[2] += bgra[o] as f32;
                            n += 1.0;
                        }
                    }
                }
                *out = if n > 0.0 { [sum[0] / n, sum[1] / n, sum[2] / n] } else { look().fill };
            }
        }
        // Three box blurs each way look like a smooth Gaussian.
        for _ in 0..3 {
            box_blur(&mut px, lw, lh, BLUR_RADIUS, true);
            box_blur(&mut px, lw, lh, BLUR_RADIUS, false);
        }
        let mut key = 0xcbf29ce484222325u64 ^ ((x as u64) << 32) ^ (y as u64) ^ ((w as u64) << 48) ^ ((h as u64) << 16);
        for p in &px {
            for c in p {
                key = (key ^ (*c as u64 >> 2)).wrapping_mul(0x100000001b3);
            }
        }
        Backdrop { x: x as f32, y: y as f32, w: lw, h: lh, px, key }
    }

    /// The blurred colour at a screen point (smoothly between the small picture's pixels).
    fn at(&self, sx: f32, sy: f32) -> [f32; 3] {
        let fx = ((sx - self.x) / BLUR_SCALE as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = ((sy - self.y) / BLUR_SCALE as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let p = |x: usize, y: usize| self.px[y * self.w + x];
        let top = mix(p(x0, y0), p(x1, y0), tx);
        let bottom = mix(p(x0, y1), p(x1, y1), tx);
        mix(top, bottom, ty)
    }
}

/// One box blur pass along rows (`across`) or columns, edges held.
fn box_blur(px: &mut [[f32; 3]], w: usize, h: usize, r: usize, across: bool) {
    let (n, lines) = if across { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| if across { line * w + i } else { i * w + line };
    let mut tmp = vec![[0f32; 3]; n];
    let span = (2 * r + 1) as f32;
    for line in 0..lines {
        let mut sum = [0f32; 3];
        for k in 0..=2 * r {
            let i = k.saturating_sub(r).min(n - 1);
            for c in 0..3 {
                sum[c] += px[idx(line, i)][c];
            }
        }
        for i in 0..n {
            tmp[i] = [sum[0] / span, sum[1] / span, sum[2] / span];
            let out = i.saturating_sub(r).min(n - 1);
            let inn = (i + r + 1).min(n - 1);
            for c in 0..3 {
                sum[c] += px[idx(line, inn)][c] - px[idx(line, out)][c];
            }
        }
        for i in 0..n {
            px[idx(line, i)] = tmp[i];
        }
    }
}

/// Room around the bar for its smoothed edge (its stretch while moving is allowed for apart).
const MARGIN: f32 = 2.0;

/// Motion: the spring every move, resize and drop uses (stiffness, damping ratio), the faster
/// spring that follows the pointer while dragging, and the most the bar stretches while moving.
const SPRING_K: f32 = 180.0;
const SPRING_Z: f32 = 0.8;
const DRAG_K: f32 = 1400.0;
const DRAG_Z: f32 = 0.9;
const MAX_STRETCH: f32 = 0.08;
/// The circle growing in when the bar opens, and shrinking away when it closes, in seconds.
const POP: f32 = 0.3;
/// How big the bar starts in the middle of the screen when Panoram starts.
const INTRO_ZOOM: f32 = 4.0;
/// Words show once the bubble opening is wider than WIDEN_FROM, fully WIDEN_OVER later; while it
/// grows or shrinks, words and widgets fade over FADE_X before its right edge (once it's FADE_X_OVER
/// from its size) and FADE_Y before its bottom (FADE_Y_OVER), and none within FADE_BOTTOM of it.
const WIDEN_FROM: f32 = 72.0;
const WIDEN_OVER: f32 = 50.0;
const FADE_X: f32 = 40.0;
const FADE_X_OVER: f32 = 30.0;
const FADE_Y: f32 = 22.0;
const FADE_Y_OVER: f32 = 20.0;
const FADE_BOTTOM: f32 = 6.0;
/// Closing ends once the bubble is within this of the circle.
const CLOSED_WITHIN: f32 = 1.5;
/// The very first start's dark circle softens over this much at the orb's edge.
const HOLE_SOFT: f32 = 2.0;
/// Without a picture of what's behind (frost), the bubble's fill is this opaque.
const NO_FROST: f32 = 0.95;
/// Words fade in this far apart, each over this long.
const WORD_GAP: f32 = 0.04;
const WORD_FADE: f32 = 0.15;

/// Timing, in seconds. A status line stays up this long after it last changed, or while Panoram
/// is busy. A message stays its reading time (about 150 words a minute) after its last word is in.
const STATUS_HOLD: f32 = 3.0;
const MESSAGE_HOLD: f32 = 3.0;
/// Seconds a message stays after Pano stops saying it, at least.
const AFTER_SPEAKING: f32 = 2.0;
/// Longest a reply's words wait for its first sound once Pano's voice has taken it up (a slow
/// voice): then they show, and are still cut where the voice is cut.
const VOICE_WAIT: f32 = 1.5;
/// How long a message waits to be linked to the voice (it's sent to the voice just after it's
/// shown) before it's taken as one that isn't said.
const LINK_WAIT: f32 = 0.1;
/// Longest a message waits behind what Pano is still saying, whatever happens to the voice.
const NEXT_MAX: f32 = 30.0;
const MESSAGE_PER_WORD: f32 = 0.4;
/// A question before something destructive stays until answered, or this long.
const CONFIRM_HOLD: f32 = 120.0;
/// Steps shown while working: the newest bright, earlier ones dimmed.
const STEPS: usize = 3;

// --- Motion -------------------------------------------------------------------------------------

#[derive(Clone, Copy, Default, Debug)]
struct Spring {
    p: f32,
    v: f32,
}

impl Spring {
    fn at(p: f32) -> Spring {
        Spring { p, v: 0.0 }
    }

    /// Moves toward `target` on a spring of stiffness `k` and damping ratio `z`.
    fn step(&mut self, target: f32, dt: f32, k: f32, z: f32) {
        let h = dt / 4.0;
        for _ in 0..4 {
            let a = k * (target - self.p) - 2.0 * z * k.sqrt() * self.v;
            self.v += a * h;
            self.p += self.v * h;
        }
    }

    fn resting(&self, target: f32, dpi: f32) -> bool {
        (self.p - target).abs() < 0.25 * dpi && self.v.abs() < 2.0 * dpi
    }
}

/// Which way the bar grows from its spot.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) enum Grow {
    Right,
    Both,
    Left,
}

/// Where the bar rests: a point it grows from (`ax`, `ay`), sideways by `grow`, and down from it
/// (`top`) or up. Docked is the top middle, growing both ways.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Anchor {
    grow: Grow,
    top: bool,
    ax: f32,
    ay: f32,
}

/// The part of the screen the bar may use (the work area: without the taskbar), in pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Area {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

/// The spot, saved between sessions as fractions of the work area.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedSpot {
    grow: Grow,
    top: bool,
    fx: f32,
    fy: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Steps,
    Message,
}

struct Content {
    block: TextBlock,
    kind: Kind,
    tone: Tone,
    /// When each word starts to show (infinite: not yet), and when the last shown is in.
    word_at: Vec<f32>,
    revealed_at: f32,
    /// Words fade in (else they're there at once: reduced motion).
    reveal: bool,
    /// Taken down after this (status lines are kept while busy, everything while hovered).
    until: f32,
    /// The addresses of its links (`block.link` numbers them).
    links: Links,
    /// Waits for an answer: stays up until replaced, even while you speak.
    pinned: bool,
    /// Where it came from (icons.rs keys): its icons start the text.
    sources: Vec<String>,
    /// Tasks side by side (plan AA): each line's icon (icons.rs key; empty: none) and the lines'
    /// scale (`bar::lane_scale`). Empty for anything else.
    line_icons: Vec<String>,
    fit: f32,
    /// A message's words as given (to lay out again when it's cut, or gets a status line).
    text: String,
    /// The caption id of a message Pano is still to say or saying (spoken.rs): its words show as
    /// they're heard.
    voice: Option<u64>,
    /// What Panoram is doing meanwhile, on a dimmed line under a message being said.
    under: Option<String>,
}

impl Content {
    /// Words of the message (not the status line under it) laid out.
    fn message_words(&self) -> usize {
        let under = self.under.as_deref().map_or(0, |u| u.split_whitespace().count());
        self.block.words.saturating_sub(under)
    }

    /// Its first `upto` words show: those not showing yet come in now, one after another.
    fn show_upto(&mut self, upto: usize, t: f32) {
        let gap = if self.reveal { WORD_GAP } else { 0.0 };
        let mut k = 0;
        let upto = upto.min(self.message_words());
        for at in self.word_at.iter_mut().take(upto) {
            if !at.is_finite() {
                *at = t + k as f32 * gap;
                k += 1;
            }
        }
        let last = self.word_at.iter().copied().filter(|a| a.is_finite()).fold(t, f32::max);
        self.revealed_at = last + if self.reveal { WORD_FADE } else { 0.0 };
    }

    /// How long it stays up, from when its words started showing.
    fn reading_time(&mut self, t: f32) {
        let first = self.word_at.first().copied().filter(|a| a.is_finite()).unwrap_or(t);
        self.until = if self.pinned {
            f32::INFINITY
        } else if self.tone == Tone::Confirm {
            first + CONFIRM_HOLD
        } else {
            (self.revealed_at.max(first) + MESSAGE_HOLD + self.message_words() as f32 * MESSAGE_PER_WORD).max(t + AFTER_SPEAKING)
        };
    }

    /// How see-through each word is at `t` (1 shown).
    fn word_alpha(&self, t: f32) -> Vec<f32> {
        self.word_at
            .iter()
            .map(|&at| if self.reveal { ((t - at) / WORD_FADE).clamp(0.0, 1.0) } else if t >= at { 1.0 } else { 0.0 })
            .collect()
    }
}

/// A message waiting to come up: for its link to Pano's voice to be known, or for the voice to
/// start saying it.
struct Next {
    shown: Shown,
    /// When it came, on the bar's clock.
    at: f32,
}

struct Drag {
    /// The pointer's offset into the bar, where it went down, and whether it has moved enough to
    /// count as a drag rather than a click.
    ox: f32,
    oy: f32,
    sx: f32,
    sy: f32,
    px: f32,
    py: f32,
    moved: bool,
}

/// The island bar: its state, advanced once per frame, and its drawing.
pub(crate) struct Bar {
    dpi: f32,
    t: f32,
    area: Area,
    anchor: Anchor,
    x: Spring,
    y: Spring,
    w: Spring,
    h: Spring,
    /// Where the springs are heading this frame.
    target: (f32, f32, f32, f32),
    /// On screen at all (from the circle growing in until it has shrunk away).
    shown: bool,
    closing: bool,
    /// Where the bubble's middle was when it last shrank back to the circle, for the spot it was
    /// at: the circle settles there instead of in the bubble's anchored corner. Cleared when it
    /// grows again or the spot changes.
    collapsed: Option<(Anchor, f32, f32)>,
    /// Panoram is quitting ([`LEAVING`]): it closes and stays closed.
    leaving: bool,
    /// The circle growing in (0 to 1) and shrinking away (0 to 1).
    grow_in: f32,
    shrink: f32,
    /// Only with reduce motion: a fade instead of growing and shrinking.
    fade: f32,
    /// The circle widens into the pill from this time.
    open_at: f32,
    voice_until: f32,
    level: f32,
    pitch: f32,
    voice_on: bool,
    /// When the voice now heard began, and whether it has taken the last answer down yet.
    talk_from: Option<(f32, bool)>,
    busy: bool,
    seen: u64,
    content: Option<Content>,
    /// A message that comes up once Pano's voice says it, or once it's known not to be said.
    next: Option<Next>,
    /// Whether Pano's voice plays replies; None: as voice.rs says (tests set it).
    voice_live: Option<bool>,
    /// A message a status line covered: back if the status line is cleared within its time.
    held: Option<Content>,
    /// The legal link the last click landed on, for the window to open.
    clicked_link: Option<&'static str>,
    /// What's behind the bar, blurred (None: plain dark fill).
    backdrop: Option<Backdrop>,
    steps: Vec<String>,
    listening: TextBlock,
    colors: [[f32; 3]; 3],
    drag: Option<Drag>,
    hovered: bool,
    /// When the user last put the bar somewhere (dragged it, or moved it by voice): it isn't
    /// moved off things for a while after.
    placed_at: Option<f32>,
    /// When the bar last moved off something on its own, and what.
    uncovered: Option<(f32, [f32; 4])>,
    pub reduce: bool,
    /// The spot changed (dropped or moved by voice): save it.
    spot_changed: bool,
    /// Panoram's start ([`intro`]): the bar's size on top of its usual one, and when it leaves the
    /// middle of the screen (None once it has settled).
    zoom: Spring,
    intro_until: Option<f32>,
    /// The intro running is the first one (it's kept as played when it reaches its end).
    intro_first: bool,
    /// How far the dark circle behind the orb has grown in (0 to 1). The very first start opens
    /// with the orb alone, and the circle grows in on its way to its spot; else always 1.
    hole: f32,
    /// The orb's states (part P): its motion, the usage ring, and what Panoram reports.
    pub(crate) orb: crate::orb::Orb,
    /// The icons of where a message came from (part P).
    sources: crate::icons::Row,
    /// The icons starting each task's line, when tasks run side by side (plan AA).
    lane_icons: crate::icons::Column,
    /// The widgets (the list, the audio player, the checkout, the Wallet card), under the words
    /// (bar_media.rs, widgets/).
    media: crate::bar_media::Media,
    /// The widgets' area's top from the bubble's top, easing to where [`crate::bar_media::place`]
    /// puts it when the words above change, so a widget moves smoothly and the words never run
    /// under it.
    media_top: Spring,
    /// Where `media_top` is going.
    media_goal: f32,
    /// The last frame drawn while only the payment card moved, so the next one redraws just the
    /// card's box.
    last: std::sync::Mutex<Option<LastFrame>>,
}

/// A frame drawn while nothing but the payment card moved, and what it was drawn from.
struct LastFrame {
    key: u64,
    buf: Vec<u8>,
    /// Where the card was drawn in it (left, top, right, bottom, in the frame's pixels).
    card: [usize; 4],
}

fn ease_out(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

/// Where the bar's spot is saved.
#[cfg_attr(not(windows), allow(dead_code))]
fn spot_path() -> std::path::PathBuf {
    crate::config::app_dir().join("bar.json")
}

/// While shown but still, how often to look at the pointer (for hovering): nothing is drawn.
const REST_POLL: std::time::Duration = std::time::Duration::from_millis(50);
const FRAME: std::time::Duration = std::time::Duration::from_millis(16);

/// One step of the bar, the same on every platform, after the window's own clicks are handled:
/// voice commands, moving off what matters, the intro, the usage ring and signals, the animation,
/// a fresh look at the screen when it opens (`recheck`: the work area and the reduce-motion
/// setting), the checkout's room, publishing the orb, saving the spot and hovering. `(mx, my)` is
/// the pointer. Returns whether the window should take the mouse: the bar is being dragged, or
/// the pointer is over it while Panoram isn't acting.
#[allow(clippy::too_many_arguments)]
fn tick(
    bar: &mut Bar,
    dt: f32,
    (mx, my): (f32, f32),
    busy: bool,
    voice: &crate::meter::VoiceMeter,
    captions: &crate::ui_state::Captions,
    area: &mut Area,
    recheck: impl FnOnce() -> (Area, bool),
) -> bool {
    if let Some(cmd) = captions.take_command() {
        bar.apply(cmd);
        if cmd != BarCommand::Clear {
            bar.placed();
        }
    }
    match take_uncover() {
        Some(Uncover::Off(r)) => {
            bar.uncover(r.map(|v| v as f32), bar.hit(mx, my));
        }
        Some(Uncover::To(top, col)) => {
            bar.uncover_to(top, col, bar.hit(mx, my));
        }
        None => {}
    }
    if let Some((hold, first)) = take_intro() {
        bar.intro(hold, first);
    }
    let was_shown = bar.shown();
    bar.set_usage(crate::orb::usage_left());
    bar.set_signals(crate::orb::read());
    bar.leaving = LEAVING.load(std::sync::atomic::Ordering::SeqCst);
    bar.step(dt, voice.read(), busy, &captions.get_full());
    if bar.shown() && !was_shown {
        // Opening: the screen or the motion setting may have changed while hidden.
        let (a, reduce) = recheck();
        if (a.l, a.t, a.r, a.b) != (area.l, area.t, area.r, area.b) {
            *area = a;
            bar.set_area(a);
        }
        bar.reduce = reduce;
    }
    // The checkout's window goes where the bar made room for it (checkout.rs).
    if crate::widgets::checkout::is_open() {
        crate::widgets::checkout::place(bar.checkout_rect());
    }
    publish(bar);
    if bar.take_spot_changed() {
        let _ = std::fs::write(spot_path(), bar.saved_spot());
    }
    // Over the bar: take clicks there and hold what's shown, also while Pano is thinking, so it
    // can always be dragged (owner, Dec 25, 2026). Only while Panoram itself is moving the mouse
    // or typing does the bar let the pointer through, so its own clicks reach what's under it.
    let over = bar.hit(mx, my) && !crate::actor::sent_recently();
    bar.set_hover(over);
    bar.dragging() || over
}

/// The frame's size in pixels for the bar's `rect`, kept within the buffer's `max_w` x `max_h`.
fn frame_size(rect: (i32, i32, i32, i32), max_w: usize, max_h: usize) -> (usize, usize) {
    ((rect.2.max(1) as usize).min(max_w), (rect.3.max(1) as usize).min(max_h))
}

/// How long the loop sleeps: until the next frame while animating (every frame while `every_frame`,
/// so a quick click isn't missed), until the bar's next deadline while it's shown but still (looking
/// at the pointer every REST_POLL), else until the next of `timers` (an hour when there are none).
/// `started` is when this pass of the loop began.
fn next_wait<'a>(
    bar: &Bar,
    started: std::time::Instant,
    animating: bool,
    every_frame: bool,
    on_screen: bool,
    timers: impl Iterator<Item = &'a std::time::Instant>,
) -> std::time::Duration {
    use std::time::Duration;
    if animating || every_frame {
        (if every_frame { FRAME } else { bar.frame_gap(FRAME) }).saturating_sub(started.elapsed())
    } else if on_screen {
        let due = bar
            .next_deadline()
            .and_then(|s| Duration::try_from_secs_f32(s).ok())
            .map_or(REST_POLL, |d| d.min(REST_POLL));
        due.max(Duration::from_millis(1))
    } else {
        let next = timers.min().map(|t| t.saturating_duration_since(started));
        next.unwrap_or(Duration::from_secs(3600))
    }
}

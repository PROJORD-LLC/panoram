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

use crate::meter::Reading;
use crate::ui_state::{BarCommand, Col, Links, Shown, Tone};

#[cfg(windows)]
pub use imp::Overlay;

/// Something changed that the bar should look at now (speech started, a caption, busy changed, a
/// voice command). The overlay sleeps between changes.
pub fn wake() {
    #[cfg(windows)]
    imp::wake();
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

// --- Text ---------------------------------------------------------------------------------------

/// Lines of text drawn once to an alpha mask, with which word each pixel belongs to, so words can
/// fade in one after another at almost no cost.
pub(crate) struct TextBlock {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) alpha: Vec<u8>,
    /// Word index + 1 per pixel (0: none).
    word: Vec<u16>,
    words: usize,
    /// Per word: which link it's part of, + 1 (0: not a link).
    link: Vec<u8>,
}

/// Marks around a code in shown text ("WDJB-MJHT"): the bubble draws it in a box, each letter in
/// a cell of the same width, like a code on a screen. Only for text that's shown, never said.
const CODE_START: char = '\u{E000}';
const CODE_END: char = '\u{E001}';
/// How much bigger a code on its own line is drawn than the words.
const CODE_SCALE: f32 = 1.7;

/// `code` marked to be shown as a code (see [`CODE_START`]).
pub fn code(code: &str) -> String {
    format!("{CODE_START}{code}{CODE_END}")
}

/// Text without code marks, for anywhere that isn't the bubble (the log, the main window).
pub fn plain(text: &str) -> String {
    text.replace([CODE_START, CODE_END], "")
}

/// Text with its codes taken out: what Pano says of a bubble that shows a code (a code is shown,
/// like a connection's icon, and never part of what's spoken).
pub fn without_codes(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(s) = rest.find(CODE_START) {
        out.push_str(&rest[..s]);
        rest = match rest[s..].find(CODE_END) {
            Some(e) => &rest[s + e + CODE_END.len_utf8()..],
            None => "",
        };
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A word that's a marked code: (the code, what follows it, such as a full stop).
fn split_code(word: &str) -> Option<(&str, &str)> {
    let inner = word.strip_prefix(CODE_START)?;
    let end = inner.find(CODE_END)?;
    Some((&inner[..end], &inner[end + CODE_END.len_utf8()..]))
}

pub(crate) fn font() -> Option<&'static ab_glyph::FontRef<'static>> {
    static FONT: std::sync::OnceLock<Option<ab_glyph::FontRef<'static>>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| ab_glyph::FontRef::try_from_slice(crate::fonts::inter_semibold()).ok()).as_ref()
}

/// Lays out `lines` (text, dimmed, most lines it may wrap to) left-aligned in Inter SemiBold at
/// `px`, `line_h` apart, wrapping at `max_w`. A line cut short ends in an ellipsis.
/// Lays out lines of text, left-aligned and wrapped at `max_w`, cut with "…" past each line's
/// `max_lines`. A line starting "• " is a bullet point: its wrapped rows line up after the bullet.
/// Words matching a link's words (ignoring trailing punctuation) are marked as that link.
pub(crate) fn layout(lines: &[(&str, bool, usize)], px: f32, line_h: f32, max_w: f32, links: Links) -> TextBlock {
    use ab_glyph::{point, Font, PxScale, ScaleFont};
    let empty = TextBlock { w: 0, h: 0, alpha: Vec::new(), word: Vec::new(), words: 0, link: Vec::new() };
    let Some(font) = font() else { return empty };
    let sf = font.as_scaled(PxScale::from(px));
    let width = |s: &str| -> f32 {
        let mut x = 0.0;
        let mut prev = None;
        for c in s.chars() {
            let id = font.glyph_id(c);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            x += sf.h_advance(id);
            prev = Some(id);
        }
        x
    };
    let space = width(" ");
    // A code's box: each letter in a cell as wide as its widest, with room inside the box.
    // The letters spaced out evenly (as the website shows a code: Inter has no fixed-width
    // letters, so the same gap between each reads evener than same-width cells), room inside the
    // box, and a little space outside it so it doesn't crowd the words beside it.
    let tracking = px * 0.22;
    let code_w = |code: &str| -> f32 {
        let n = code.chars().count() as f32;
        code.chars().map(|c| sf.h_advance(font.glyph_id(c))).sum::<f32>() + tracking * (n - 1.0).max(0.0)
    };
    let pad = (px * 0.45).round();
    let margin = (px * 0.2).round();
    let box_w = |code: &str| -> f32 { margin * 2.0 + pad * 2.0 + code_w(code) };
    // An icon in the words (bar_style::glyph_word): as wide as it's tall, GLYPH at this size.
    let glyph_px = (px * crate::bar_style::GLYPH / TEXT_PX).round();
    let width = |s: &str| -> f32 {
        if s.starts_with(crate::bar_style::GLYPH_START) {
            // With the space after it, a half-gap before the words (at this size).
            return glyph_px + (crate::bar_style::HALF * px / TEXT_PX - space).max(0.0);
        }
        match split_code(s) {
            Some((code, rest)) => box_w(code) + width(rest),
            None => width(s),
        }
    };
    // Rows of (word, x, word index, dimmed), and each row's size: a code on a line of its own is
    // drawn bigger (CODE_SCALE), in a taller row.
    let mut rows: Vec<Vec<(String, f32, usize, bool)>> = Vec::new();
    let mut scales: Vec<f32> = Vec::new();
    let mut index = 0;
    let mut link_of: Vec<u8> = Vec::new();
    let bare = |w: &str| w.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string();
    for &(text, dim, max_lines) in lines {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        if let [only] = words[..] {
            if split_code(only).is_some_and(|(_, rest)| rest.is_empty()) {
                rows.push(vec![(only.to_string(), 0.0, index, dim)]);
                scales.push(CODE_SCALE);
                link_of.push(0);
                index += 1;
                continue;
            }
        }
        // Which of this line's words are links.
        let mut marks = vec![0u8; words.len()];
        for (li, (label, _)) in links.iter().enumerate() {
            let lw: Vec<&str> = label.split_whitespace().collect();
            if lw.is_empty() || lw.len() > words.len() {
                continue;
            }
            for st in 0..=words.len() - lw.len() {
                if lw.iter().enumerate().all(|(k, l)| bare(words[st + k]).eq_ignore_ascii_case(l)) {
                    for m in &mut marks[st..st + lw.len()] {
                        *m = (li + 1).min(255) as u8;
                    }
                }
            }
        }
        let indent = if text.starts_with("\u{2022} ") { width("\u{2022} ") } else { 0.0 };
        // Balanced: a line that wraps is split into rows of about the same length, so no word is
        // left hanging alone on the last row. Same number of rows as filling each one, at the
        // narrowest width that still gives that many.
        let widths: Vec<f32> = words.iter().map(|w| width(w)).collect();
        let rows_at = |limit: f32| -> usize {
            let (mut n, mut x) = (1, 0.0);
            for (i, &ww) in widths.iter().enumerate() {
                let at = if i == 0 || x == 0.0 { 0.0 } else { x + space };
                if i > 0 && x > 0.0 && at + ww > limit {
                    n += 1;
                    x = indent + ww;
                } else {
                    x = at + ww;
                }
            }
            n
        };
        let full = rows_at(max_w);
        let line_w = if full > 1 && full <= max_lines.max(1) {
            let widest = widths.iter().copied().fold(0.0, f32::max) + indent;
            let (mut lo, mut hi) = ((max_w / full as f32).max(widest), max_w);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.0;
                if rows_at(mid) <= full {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            hi
        } else {
            max_w
        };
        let first = rows.len();
        let mut row: Vec<(String, f32, usize, bool)> = Vec::new();
        let mut x = 0.0;
        let mut cut = false;
        for (wi, word) in words.iter().enumerate() {
            let ww = width(word);
            let at = if row.is_empty() { 0.0 } else { x + space };
            if !row.is_empty() && at + ww > line_w {
                if rows.len() - first + 1 >= max_lines.max(1) {
                    cut = true;
                    break;
                }
                rows.push(std::mem::take(&mut row));
                scales.push(1.0);
                row.push((word.to_string(), indent, index, dim));
                x = indent + ww;
            } else {
                row.push((word.to_string(), at, index, dim));
                x = at + ww;
            }
            link_of.push(marks[wi]);
            index += 1;
        }
        if cut {
            // Shorten the last row until "…" fits after it.
            while let Some(last) = row.last_mut() {
                let end = last.1 + width(&last.0) + width("…");
                if end <= max_w || last.0.chars().count() <= 1 {
                    break;
                }
                last.0.pop();
            }
            if let Some(last) = row.last_mut() {
                last.0 = format!("{}…", last.0.trim_end_matches([' ', ',', '.', ';', ':']));
            }
        }
        // A single word wider than the line is cut at the edge by the mask's width.
        rows.push(row);
        scales.push(1.0);
    }
    if rows.is_empty() {
        return empty;
    }
    let row_w = |r: &Vec<(String, f32, usize, bool)>, s: f32| r.last().map_or(0.0, |l| l.1 + width(&l.0) * s);
    let w = (rows.iter().zip(&scales).map(|(r, s)| row_w(r, *s)).fold(0.0, f32::max).min(max_w).ceil() as usize) + 2;
    let h = (line_h * scales.iter().sum::<f32>()).ceil() as usize;
    let mut alpha = vec![0u8; w * h];
    let mut word = vec![0u16; w * h];
    let mut top = 0.0;
    for (row, &scale) in rows.iter().zip(&scales) {
        // This row's size: everything in it scales together (a big code's letters, box and room).
        let (px, line_h) = (px * scale, line_h * scale);
        let (row_top, sf) = (top, font.as_scaled(PxScale::from(px)));
        top += line_h;
        let (tracking, pad, margin) = (tracking * scale, pad * scale, margin * scale);
        let box_w = |code: &str| box_w(code) * scale;
        // Each line's letters centred in its row.
        let lift = (sf.ascent() + sf.descent()) / 2.0;
        let baseline = row_top + line_h / 2.0 + lift;
        // A big code on its own line sits in the middle of the message.
        let centre = if scale != 1.0 { ((w as f32 - 2.0) - row_w(row, scale)).max(0.0) / 2.0 } else { 0.0 };
        for (text, x0, idx, dim) in row {
            let mut x = 1.0 + x0 + centre;
            let shade = if *dim { look().dim } else { 1.0 };
            let mut put = |px_: i32, py_: i32, cov: f32, shade: f32| {
                if px_ >= 0 && py_ >= 0 && (px_ as usize) < w && (py_ as usize) < h {
                    let i = py_ as usize * w + px_ as usize;
                    let a = (cov.clamp(0.0, 1.0) * shade * 255.0) as u8;
                    if a > alpha[i] {
                        alpha[i] = a;
                    }
                    if cov > 0.0 {
                        word[i] = (*idx + 1).min(u16::MAX as usize) as u16;
                    }
                }
            };
            let glyph_at = |c: char, gx0: f32, put: &mut dyn FnMut(i32, i32, f32, f32)| {
                let glyph = font.glyph_id(c).with_scale_and_position(PxScale::from(px), point(gx0, baseline));
                if let Some(o) = font.outline_glyph(glyph) {
                    let b = o.px_bounds();
                    o.draw(|gx, gy, cov| put(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, cov, shade));
                }
            };
            if let Some(name) = text.strip_prefix(crate::bar_style::GLYPH_START) {
                // An icon: drawn as tall as the text's size, centred on the row.
                if let Some(g) = crate::bar_style::glyph(name, glyph_px as usize) {
                    let (gx0, gy0) = (x.round() as i32, (row_top + (line_h - glyph_px) / 2.0).round() as i32);
                    for (k, &cov) in g.alpha.iter().enumerate() {
                        if cov > 0.0 {
                            put(gx0 + (k % g.size) as i32, gy0 + (k / g.size) as i32, cov, shade);
                        }
                    }
                }
                continue;
            }
            let rest = match split_code(text) {
                Some((code, rest)) => {
                    // The box: a rounded outline the height of the row, a little in from its edges.
                    let after = x + box_w(code);
                    let stroke = (px * 0.07).max(1.0);
                    // Lined up with the text's left edge when it starts a row, with room for the
                    // outline's own width (else its left side is cut off at the edge).
                    let (bx0, bx1) = (if *x0 > 0.0 { x + margin } else { x + stroke / 2.0 + 0.5 }, after - margin);
                    let inset = (line_h * 0.1).max(1.0);
                    let (by0, by1) = (row_top + inset, row_top + line_h - inset);
                    let radius = ((by1 - by0) * 0.3).min(px * 0.5);
                    for py_ in by0.floor() as i32..=by1.ceil() as i32 {
                        for px_ in bx0.floor() as i32..=bx1.ceil() as i32 {
                            let (cx, cy) = (px_ as f32 + 0.5, py_ as f32 + 0.5);
                            // Distance to the rounded rectangle's edge (negative inside).
                            let (hx, hy) = ((bx1 - bx0) / 2.0 - radius, (by1 - by0) / 2.0 - radius);
                            let (dx, dy) = ((cx - (bx0 + bx1) / 2.0).abs() - hx, (cy - (by0 + by1) / 2.0).abs() - hy);
                            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
                            let cov = (stroke / 2.0 + 0.5 - d.abs()).clamp(0.0, 1.0);
                            if cov > 0.0 {
                                put(px_, py_, cov, shade * look().dim);
                            }
                        }
                    }
                    let mut lx = bx0 + pad;
                    for c in code.chars() {
                        glyph_at(c, lx, &mut put);
                        lx += sf.h_advance(font.glyph_id(c)) + tracking;
                    }
                    x = after;
                    rest
                }
                None => text.as_str(),
            };
            let mut prev = None;
            for c in rest.chars() {
                let id = font.glyph_id(c);
                if let Some(p) = prev {
                    x += sf.kern(p, id);
                }
                glyph_at(c, x, &mut put);
                x += sf.h_advance(id);
                prev = Some(id);
            }
        }
    }
    TextBlock { w, h, alpha, word, words: index, link: link_of }
}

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

impl Bar {
    pub fn new(dpi: f32, area: Area) -> Bar {
        let circle = CIRCLE * dpi;
        let mut bar = Bar {
            dpi,
            t: 0.0,
            area,
            anchor: Anchor { grow: Grow::Both, top: true, ax: 0.0, ay: 0.0 },
            x: Spring::default(),
            y: Spring::default(),
            w: Spring::at(circle),
            h: Spring::at(circle),
            target: (0.0, 0.0, circle, circle),
            shown: false,
            closing: false,
            collapsed: None,
            leaving: false,
            grow_in: 1.0,
            shrink: 0.0,
            fade: 1.0,
            open_at: 0.0,
            voice_until: -1.0,
            level: 0.0,
            pitch: 0.4,
            voice_on: false,
            talk_from: None,
            busy: false,
            seen: 0,
            zoom: Spring::at(1.0),
            intro_until: None,
            intro_first: false,
            hole: 1.0,
            orb: crate::orb::Orb::default(),
            sources: crate::icons::Row::default(),
            media: crate::bar_media::Media::default(),
            media_top: Spring::at(0.0),
            media_goal: 0.0,
            last: std::sync::Mutex::new(None),
            content: None,
            next: None,
            voice_live: None,
            held: None,
            clicked_link: None,
            backdrop: None,
            steps: Vec::new(),
            listening: layout(&[("Listening", false, 1)], TEXT_PX * dpi, LINE * dpi, MAX_TEXT_W * dpi, &[]),
            colors: tone("pro"),
            drag: None,
            hovered: false,
            placed_at: None,
            uncovered: None,
            reduce: false,
            spot_changed: false,
        };
        bar.anchor = bar.dock();
        bar
    }

    fn dock(&self) -> Anchor {
        Anchor { grow: Grow::Both, top: true, ax: (self.area.l + self.area.r) / 2.0, ay: self.area.t + EDGE * self.dpi }
    }

    /// The screen's work area changed (taskbar moved, resolution changed).
    pub fn set_area(&mut self, area: Area) {
        let (old, docked) = (self.area, self.anchor == self.dock());
        self.area = area;
        if docked {
            self.anchor = self.dock();
        } else {
            // Keep the same place relative to the screen.
            let fx = (self.anchor.ax - old.l) / (old.r - old.l).max(1.0);
            let fy = (self.anchor.ay - old.t) / (old.b - old.t).max(1.0);
            self.anchor.ax = area.l + fx * (area.r - area.l);
            self.anchor.ay = area.t + fy * (area.b - area.t);
        }
    }

    fn max_text_w(&self) -> f32 {
        let room = self.area.r - self.area.l - (2.0 * EDGE + CONTENT_X + PAD) * self.dpi;
        (MAX_TEXT_W * self.dpi).min(room).max(MIN_TEXT_W * self.dpi)
    }

    fn max_lines(&self) -> usize {
        (((self.area.b - self.area.t) * 0.6 / self.dpi - PAD * 2.0) / LINE).floor().max(1.0) as usize
    }

    /// The whole bar's scale: the circle growing in and shrinking away.
    fn scale(&self) -> f32 {
        ease_out(self.grow_in) * (1.0 - self.shrink.powi(3)) * self.zoom.p
    }

    /// Opens big in the middle of the screen, then after `hold` seconds springs to its spot. The
    /// very first start (`first`) opens with the orb alone; its dark circle grows in on the way.
    pub fn intro(&mut self, hold: f32, first: bool) {
        self.intro_until = Some(self.t + hold);
        self.intro_first = first;
        self.open();
        if self.reduce {
            return;
        }
        if first {
            self.hole = 0.0;
        }
        let circle = CIRCLE * self.dpi;
        let a = self.area;
        self.x = Spring::at((a.l + a.r) / 2.0 - circle / 2.0);
        self.y = Spring::at((a.t + a.b) / 2.0 - circle / 2.0);
        self.zoom = Spring::at(INTRO_ZOOM);
    }

    #[cfg(test)]
    pub fn time(&self) -> f32 {
        self.t
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Whether the point (screen pixels) is on the bar.
    pub fn hit(&self, px: f32, py: f32) -> bool {
        self.shown
            && self.scale() > 0.5
            && !self.closing
            && px >= self.x.p
            && px <= self.x.p + self.w.p
            && py >= self.y.p
            && py <= self.y.p + self.h.p
    }

    /// Whether a click now would land on the bar (it's open, not closing).
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    pub fn clickable(&self) -> bool {
        self.shown && self.scale() > 0.5 && !self.closing
    }

    /// The bar's outline on screen (left, top, width, height), for windows that must say ahead
    /// of time where they take the mouse (Linux).
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    pub fn outline(&self) -> (f32, f32, f32, f32) {
        (self.x.p, self.y.p, self.w.p, self.h.p)
    }

    /// The pointer moved onto or off the bar. Nothing is taken down while it's over the bar, and
    /// moving off gives what's showing 2 more seconds.
    pub fn set_hover(&mut self, on: bool) {
        if self.hovered && !on {
            let t = self.t;
            if let Some(c) = self.content.as_mut() {
                c.until = c.until.max(t + 2.0);
            }
        }
        self.hovered = on;
    }

    /// The mouse button went down at (px, py). Returns whether it was on the bar.
    pub fn press(&mut self, px: f32, py: f32) -> bool {
        if !self.hit(px, py) {
            return false;
        }
        self.drag = Some(Drag { ox: px - self.x.p, oy: py - self.y.p, sx: px, sy: py, px, py, moved: false });
        true
    }

    pub fn drag_to(&mut self, px: f32, py: f32) {
        let dpi = self.dpi;
        if let Some(d) = self.drag.as_mut() {
            d.px = px;
            d.py = py;
            if (px - d.sx).hypot(py - d.sy) > 4.0 * dpi {
                d.moved = true;
            }
        }
    }

    /// The mouse button came up. Returns true for a click (no drag): open the chat, or the link
    /// clicked (see [`Bar::take_link`]).
    pub fn release(&mut self) -> bool {
        let Some(d) = self.drag.take() else { return false };
        if !d.moved {
            self.clicked_link = self.link_at(d.sx, d.sy);
            return true;
        }
        // Where the pointer let go, not where the bar has caught up to.
        let a = self.area;
        let x = (d.px - d.ox).clamp(a.l, (a.r - self.w.p).max(a.l));
        let y = (d.py - d.oy).clamp(a.t, (a.b - self.h.p).max(a.t));
        self.snap(x, y);
        self.placed_at = Some(self.t);
        false
    }

    /// The user moved the bar by voice.
    pub fn placed(&mut self) {
        self.placed_at = Some(self.t);
    }

    /// Off something that matters (screen pixels) when the bar covers it, unless the user has the
    /// bar in hand: holding or dragging it, the pointer on it (`pointer_over`), or put it there in
    /// the last [`PLACED_HOLD`] seconds. Not during the start's intro. True when it moved.
    pub fn uncover(&mut self, avoid: [f32; 4], pointer_over: bool) -> bool {
        if self.in_hand(pointer_over) {
            return false;
        }
        let cover = |a: [f32; 4], b: [f32; 4]| {
            (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) * (a[3].min(b[3]) - a[1].max(b[1])).max(0.0)
        };
        let r = [self.x.p, self.y.p, self.x.p + self.w.p, self.y.p + self.h.p];
        if cover(r, avoid) <= 0.0 {
            return false;
        }
        // Moved off this before, and the user put it back: they want it there.
        if let (Some((at, last)), Some(placed)) = (self.uncovered, self.placed_at) {
            if placed > at && cover(last, avoid) > 0.0 {
                return false;
            }
        }
        self.uncovered = Some((self.t, avoid));
        let moved = self.away(Some(avoid), None);
        // The spot the user chose stays the one saved.
        self.spot_changed = false;
        moved
    }

    /// The address of the link under a point on the screen, if any.
    pub fn link_at(&self, px: f32, py: f32) -> Option<&'static str> {
        let c = self.content.as_ref()?;
        let b = &c.block;
        let (mx, my) = (px - self.x.p - CONTENT_X * self.dpi, py - self.y.p - PAD * self.dpi);
        if mx < 0.0 || my < 0.0 || mx as usize >= b.w || my as usize >= b.h {
            return None;
        }
        // Anywhere in the word's row, not just on a letter: look along the row for the nearest
        // marked pixel within a few pixels.
        let (mx, my) = (mx as usize, my as usize);
        let reach = (4.0 * self.dpi) as usize;
        let word = (mx.saturating_sub(reach)..(mx + reach).min(b.w))
            .flat_map(|x| (my.saturating_sub(reach * 2)..(my + reach * 2).min(b.h)).map(move |y| (x, y)))
            .map(|(x, y)| b.word[y * b.w + x])
            .find(|&n| n > 0)?;
        let l = *b.link.get(word as usize - 1)?;
        if l == 0 {
            return None;
        }
        c.links.get(l as usize - 1).map(|(_, url)| *url)
    }

    /// The link the last click was on, once.
    pub fn take_link(&mut self) -> Option<&'static str> {
        self.clicked_link.take()
    }

    /// After a drop: dock near the top middle, or snap to a nearby edge, and grow toward the side
    /// with room.
    fn snap(&mut self, x: f32, y: f32) {
        let (a, dpi) = (self.area, self.dpi);
        let (w, h) = (self.w.p, self.h.p);
        let mid = (a.l + a.r) / 2.0;
        if (x + w / 2.0 - mid).abs() < 150.0 * dpi && y < a.t + 110.0 * dpi {
            self.anchor = self.dock();
            self.spot_changed = true;
            return;
        }
        let (g, near) = (EDGE * dpi, 70.0 * dpi);
        let mut x = x.clamp(a.l + g, (a.r - g - w).max(a.l + g));
        let mut y = y.clamp(a.t + g, (a.b - g - h).max(a.t + g));
        if x - a.l < near {
            x = a.l + g;
        }
        if a.r - (x + w) < near {
            x = a.r - g - w;
        }
        if y - a.t < near {
            y = a.t + g;
        }
        if a.b - (y + h) < near {
            y = a.b - g - h;
        }
        let left = x + w / 2.0 < mid;
        let top = y + h / 2.0 < (a.t + a.b) / 2.0;
        self.anchor = Anchor {
            grow: if left { Grow::Right } else { Grow::Left },
            top,
            ax: if left { x } else { x + w },
            ay: if top { y } else { y + h },
        };
        self.spot_changed = true;
    }

    /// A move or clear asked for by voice.
    pub fn apply(&mut self, cmd: BarCommand) {
        let (a, dpi) = (self.area, self.dpi);
        let g = EDGE * dpi;
        match cmd {
            BarCommand::Clear => {
                self.content = None;
                self.next = None;
                self.held = None;
                self.steps.clear();
                self.media.set_widgets(None, self.dpi, 0.0);
                // The words go; a player that's still playing stays (its own "stop" ends it).
                if !crate::media::shown().is_some_and(|(n, _)| n.playing) {
                    crate::media::close();
                }
                self.voice_until = self.t;
                return;
            }
            BarCommand::Spot { top: true, col: Col::Middle } => self.anchor = self.dock(),
            BarCommand::Spot { top, col } => {
                let (grow, ax) = match col {
                    Col::Left => (Grow::Right, a.l + g),
                    Col::Middle => (Grow::Both, (a.l + a.r) / 2.0),
                    Col::Right => (Grow::Left, a.r - g),
                };
                self.anchor = Anchor { grow, top, ax, ay: if top { a.t + g } else { a.b - g } };
            }
            BarCommand::Center => {
                // Its top a little above the middle, so a message growing downward stays centered.
                let (_, h) = self.spot_size();
                self.anchor = Anchor { grow: Grow::Both, top: true, ax: (a.l + a.r) / 2.0, ay: ((a.t + a.b) / 2.0 - h / 2.0).max(a.t + g) };
            }
            BarCommand::Nudge { dx, dy } => self.nudge(dx, dy),
            BarCommand::Away { avoid, pointer } => {
                let avoid = avoid.map(|r| r.map(|v| v as f32));
                let pointer = pointer.map(|p| (p.0 as f32, p.1 as f32));
                if !self.away(avoid, pointer) {
                    self.apply(BarCommand::OutOfTheWay);
                }
            }
            BarCommand::OutOfTheWay => {
                // Toward the side with more room. (Finding what the bar covers comes later: plan E.)
                let (x, w) = (self.x.p, self.w.p);
                let dx = if x - a.l > a.r - (x + w) { -1 } else { 1 };
                self.nudge(dx, 0);
            }
        }
        self.spot_changed = true;
    }

    /// The bar's size as it will be with a message in it: at least a usual message's size.
    fn spot_size(&self) -> (f32, f32) {
        let (a, g, dpi) = (self.area, EDGE * self.dpi, self.dpi);
        (self.w.p.max(360.0 * dpi).min((a.r - a.l - 2.0 * g).max(1.0)), self.h.p.max(48.0 * dpi))
    }

    /// The six spots the bar can go to (top or bottom; left, middle or right), each with the
    /// place it takes on screen (left, top, right, bottom).
    pub fn spots(&self) -> Vec<(bool, Col, [f32; 4])> {
        let (a, g) = (self.area, EDGE * self.dpi);
        let (w, h) = self.spot_size();
        let mut out = Vec::with_capacity(6);
        for top in [true, false] {
            for col in [Col::Left, Col::Middle, Col::Right] {
                let x0 = match col {
                    Col::Left => a.l + g,
                    Col::Middle => (a.l + a.r) / 2.0 - w / 2.0,
                    Col::Right => a.r - g - w,
                };
                let y0 = if top { a.t + g } else { a.b - g - h };
                out.push((top, col, [x0, y0, x0 + w, y0 + h]));
            }
        }
        out
    }

    /// Whether the user has the bar in hand: holding or dragging it, the pointer on it, or just
    /// put it somewhere. It isn't moved on its own then, nor while it opens or closes.
    fn in_hand(&self, pointer_over: bool) -> bool {
        self.drag.is_some()
            || pointer_over
            || self.hovered
            || self.closing
            || !self.shown
            || self.intro_until.is_some()
            || self.placed_at.is_some_and(|t| self.t - t < PLACED_HOLD)
    }

    /// To a spot that covers less of what matters (uncover.rs read what's under each), unless the
    /// user has the bar in hand, or moved it back after it last moved on its own (for 2 minutes).
    pub fn uncover_to(&mut self, top: bool, col: Col, pointer_over: bool) -> bool {
        if self.in_hand(pointer_over) {
            return false;
        }
        if let (Some((at, _)), Some(placed)) = (self.uncovered, self.placed_at) {
            if placed > at && self.t - placed < 120.0 {
                return false;
            }
        }
        self.uncovered = Some((self.t, [self.x.p, self.y.p, self.x.p + self.w.p, self.y.p + self.h.p]));
        self.apply(BarCommand::Spot { top, col });
        self.spot_changed = false;
        true
    }
    /// Out of the way: to the one of the six spots (top or bottom; left, middle or right) that
    /// covers least of the window in front, keeps clear of the pointer, and isn't where the bar is
    /// now. False when there's nothing to go by.
    fn away(&mut self, avoid: Option<[f32; 4]>, pointer: Option<(f32, f32)>) -> bool {
        if avoid.is_none() && pointer.is_none() {
            return false;
        }
        let (a, dpi) = (self.area, self.dpi);
        let (w, h) = self.spot_size();
        let now = (self.x.p + self.w.p / 2.0, self.y.p + self.h.p / 2.0);
        let diag = ((a.r - a.l).powi(2) + (a.b - a.t).powi(2)).sqrt().max(1.0);
        let mut best: Option<(f32, bool, Col)> = None;
        for (top, col, r) in self.spots() {
            {
                let mut cost = 0.0;
                if let Some(v) = avoid {
                    let ow = (r[2].min(v[2]) - r[0].max(v[0])).max(0.0);
                    let oh = (r[3].min(v[3]) - r[1].max(v[1])).max(0.0);
                    cost += 10.0 * ow * oh / (w * h);
                }
                if let Some(p) = pointer {
                    let m = 60.0 * dpi;
                    if p.0 >= r[0] - m && p.0 <= r[2] + m && p.1 >= r[1] - m && p.1 <= r[3] + m {
                        cost += 20.0;
                    }
                    let c = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                    cost += 2.0 * (1.0 - ((c.0 - p.0).powi(2) + (c.1 - p.1).powi(2)).sqrt() / diag);
                }
                // Otherwise the nearest spot.
                if pointer.is_none() {
                    let c = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                    cost += ((c.0 - now.0).powi(2) + (c.1 - now.1).powi(2)).sqrt() / diag;
                }
                // A move: not where it is now.
                if ((r[0] + r[2]) / 2.0 - now.0).abs() < w / 2.0 && ((r[1] + r[3]) / 2.0 - now.1).abs() < h {
                    cost += 50.0;
                }
                if best.is_none_or(|b| cost < b.0) {
                    best = Some((cost, top, col));
                }
            }
        }
        let Some((_, top, col)) = best else { return false };
        self.apply(BarCommand::Spot { top, col });
        true
    }

    /// "A little" in a direction: one bar-width (or height) and a gap, kept on screen.
    fn nudge(&mut self, dx: i8, dy: i8) {
        let (a, g) = (self.area, EDGE * self.dpi);
        let (w, h) = (self.w.p, self.h.p);
        let x = (self.x.p + dx as f32 * (w + g)).clamp(a.l + g, (a.r - g - w).max(a.l + g));
        let y = (self.y.p + dy as f32 * (h + g)).clamp(a.t + g, (a.b - g - h).max(a.t + g));
        let mid = (a.l + a.r) / 2.0;
        let left = x + w / 2.0 < mid;
        let top = y + h / 2.0 < (a.t + a.b) / 2.0;
        self.anchor = Anchor {
            grow: if left { Grow::Right } else { Grow::Left },
            top,
            ax: if left { x } else { x + w },
            ay: if top { y } else { y + h },
        };
    }

    /// Whether the spot changed since the last call (to save it).
    pub fn take_spot_changed(&mut self) -> bool {
        std::mem::take(&mut self.spot_changed)
    }

    pub fn saved_spot(&self) -> String {
        let a = self.area;
        serde_json::to_string(&SavedSpot {
            grow: self.anchor.grow,
            top: self.anchor.top,
            fx: (self.anchor.ax - a.l) / (a.r - a.l).max(1.0),
            fy: (self.anchor.ay - a.t) / (a.b - a.t).max(1.0),
        })
        .unwrap_or_default()
    }

    pub fn restore_spot(&mut self, json: &str) {
        let Ok(s) = serde_json::from_str::<SavedSpot>(json) else { return };
        if !(0.0..=1.0).contains(&s.fx) || !(0.0..=1.0).contains(&s.fy) {
            return;
        }
        let a = self.area;
        self.anchor = Anchor { grow: s.grow, top: s.top, ax: a.l + s.fx * (a.r - a.l), ay: a.t + s.fy * (a.b - a.t) };
    }

    /// A new caption: a status line, a message, or a clear.
    fn take(&mut self, shown: &Shown) {
        let t = self.t;
        let dpi = self.dpi;
        let text = shown.text.trim();
        if text.is_empty() {
            if shown.message {
                // "Clear": everything goes.
                self.content = None;
                self.next = None;
                self.held = None;
                self.steps.clear();
                self.media.set_widgets(None, dpi, 0.0);
            } else if self.content.as_ref().is_some_and(|c| c.under.is_some()) {
                // The status line under a message being said cleared.
                self.steps.clear();
                self.set_under(None);
            } else if self.content.as_ref().is_some_and(|c| c.kind == Kind::Steps) {
                // The status line cleared: a message it covered comes back if it's still in time.
                self.content = self.held.take().filter(|h| h.until > t);
                self.steps.clear();
            }
            return;
        }
        if shown.message {
            // With Pano's voice on, a message may be said: it comes up as it's heard, and until
            // then what's showing stays (spoken.rs). Without a voice it comes up now.
            if self.voice_live.unwrap_or_else(crate::voice::live) {
                self.next = Some(Next { shown: shown.clone(), at: t });
                self.resolve_next();
            } else {
                self.show_message(shown, None);
            }
        } else {
            // A message Pano is still saying stays: what's being done meanwhile goes on a line
            // under it, until it's been said.
            if self.content.as_ref().is_some_and(|c| c.voice.is_some()) {
                let text = text.trim_end_matches(['\u{2026}', '.']).trim_end();
                if self.steps.last().map(String::as_str) != Some(text) {
                    self.steps.push(text.to_string());
                }
                let extra = self.steps.len().saturating_sub(STEPS);
                self.steps.drain(..extra);
                self.set_under(Some(text.to_string()));
                return;
            }
            let max_w = self.max_text_w();
            match self.content.take() {
                Some(c) if c.kind == Kind::Message => {
                    // Only a question waiting for an answer comes back if the status clears. An old
                    // answer never does: new work has started, so it's out of date.
                    if (c.tone == Tone::Confirm || c.pinned) && c.until > t {
                        self.held = Some(c);
                    }
                    self.steps.clear();
                }
                Some(c) if self.busy => self.content = Some(c),
                _ => self.steps.clear(),
            }
            // No trailing dots on what it's doing ("Thinking", not "Thinking…"): the orb shows it's busy.
            let text = text.trim_end_matches(['\u{2026}', '.']).trim_end();
            if self.steps.last().map(String::as_str) != Some(text) {
                // The step before it is done: a bright spot runs round the orb once.
                if !self.steps.is_empty() {
                    self.orb.step_done(t);
                }
                self.steps.push(text.to_string());
            }
            let extra = self.steps.len().saturating_sub(STEPS);
            self.steps.drain(..extra);
            let n = self.steps.len();
            let lines: Vec<(&str, bool, usize)> =
                self.steps.iter().enumerate().map(|(i, s)| (s.as_str(), i + 1 < n, 2)).collect();
            let block = layout(&lines, TEXT_PX * dpi, LINE * dpi, max_w, &[]);
            self.content = Some(Content {
                word_at: vec![t; block.words],
                block,
                kind: Kind::Steps,
                tone: shown.tone,
                revealed_at: t,
                reveal: false,
                until: t + STATUS_HOLD,
                links: &[],
                pinned: false,
                sources: Vec::new(),
                text: String::new(),
                voice: None,
                under: None,
            });
        }
    }

    /// A message comes up: at once, or (`voice`: its caption id) word by word as Pano says it.
    fn show_message(&mut self, shown: &Shown, voice: Option<u64>) {
        let (t, dpi) = (self.t, self.dpi);
        let text = shown.text.trim().to_string();
        let max_w = self.max_text_w();
        let block = self.lay_message(&text, None, shown.links);
        // Widgets offered for this message come up with it (widgets/list.rs, wallet_card.rs). The
        // list's panel spans the bubble: the words' room plus the orb's column, less the padding
        // on its left. The widgets get the screen's height left under the words (at most 60%), so
        // the bubble stays on the screen.
        let (top, _) = crate::bar_media::media_top(Some(block.h as f32), dpi);
        self.media.room_h = ((self.area.b - self.area.t) - (2.0 * EDGE + PAD) * dpi - top).max(crate::bar_style::PIC * dpi);
        self.media.set_widgets(crate::widgets::list::take(), dpi, max_w + (CONTENT_X - PAD) * dpi);
        let mut c = Content {
            word_at: vec![f32::INFINITY; block.words],
            block,
            kind: Kind::Message,
            tone: shown.tone,
            revealed_at: t,
            reveal: !self.reduce,
            until: f32::INFINITY,
            links: shown.links,
            pinned: shown.pinned,
            sources: shown.sources.clone(),
            text,
            voice,
            under: None,
        };
        if voice.is_none() {
            c.show_upto(usize::MAX, t);
            c.reading_time(t);
        }
        self.content = Some(c);
        if shown.tone == Tone::Success {
            self.orb.pop(t);
        }
        self.held = None;
        self.steps.clear();
        if voice.is_some() {
            self.follow_voice();
        }
    }

    /// A message's lines (one entry per line, so bullet points and paragraphs keep their own
    /// lines), and a dimmed status line under them.
    fn lay_message(&self, text: &str, under: Option<&str>, links: Links) -> TextBlock {
        let dpi = self.dpi;
        let max_lines = self.max_lines();
        let mut lines: Vec<(&str, bool, usize)> =
            text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| (l, false, max_lines)).collect();
        if let Some(u) = under {
            lines.push((u, true, 2));
        }
        layout(&lines, TEXT_PX * dpi, LINE * dpi, self.max_text_w(), links)
    }

    /// Lays out the message showing again, with its words as `text` (cut short) and `under` as
    /// the status line under it. Words already showing stay as they are.
    fn relay(&mut self, text: Option<String>, under: Option<Option<String>>) {
        let t = self.t;
        let Some(mut c) = self.content.take() else { return };
        if let Some(text) = text {
            c.text = text;
        }
        if let Some(u) = under {
            c.under = u;
        }
        let block = self.lay_message(&c.text, c.under.as_deref(), c.links);
        let old_msg = c.message_words();
        let under_words = c.under.as_deref().map_or(0, |u| u.split_whitespace().count());
        let msg = block.words.saturating_sub(under_words);
        let mut word_at = vec![f32::INFINITY; block.words];
        for i in 0..msg.min(old_msg) {
            word_at[i] = c.word_at[i];
        }
        for at in word_at.iter_mut().skip(msg) {
            *at = t;
        }
        c.block = block;
        c.word_at = word_at;
        self.content = Some(c);
    }

    /// The status line under a message being said: changed, or gone (None).
    fn set_under(&mut self, under: Option<String>) {
        if self.content.as_ref().is_some_and(|c| c.under != under) {
            self.relay(None, Some(under));
        }
    }

    /// A message waiting to come up: up now if Pano is saying it, or if it isn't to be said and
    /// nothing being said is in its way.
    fn resolve_next(&mut self) {
        let t = self.t;
        let Some(n) = &self.next else { return };
        let (id, waited) = (n.shown.id, t - n.at);
        let saying = self.content.as_ref().is_some_and(|c| c.voice.is_some());
        let urgent = n.shown.pinned || n.shown.tone == Tone::Confirm;
        let go = match crate::spoken::show(id, &n.shown.text) {
            // Not linked to the voice once it had time to be: up as soon as nothing being said is
            // in its way (a question waiting for an answer doesn't wait).
            crate::spoken::Show::Unlinked => (waited > LINK_WAIT && (!saying || urgent)).then_some(None),
            crate::spoken::Show::Wait { taken_for } => taken_for.is_some_and(|w| w > VOICE_WAIT).then_some(Some(id)),
            crate::spoken::Show::Words { .. } => Some(Some(id)),
            crate::spoken::Show::Drop => {
                self.next = None;
                return;
            }
        };
        let go = go.or((waited > NEXT_MAX).then_some(None));
        if let Some(voice) = go {
            if let Some(n) = self.next.take() {
                self.show_message(&n.shown, voice);
            }
        }
    }

    /// A message linked to Pano's voice shows as far as it's been heard; cut short where the
    /// voice was cut; and once it's been said, its reading time starts and a status line under
    /// it takes over.
    fn follow_voice(&mut self) {
        let t = self.t;
        let Some(c) = self.content.as_mut() else { return };
        let Some(id) = c.voice else { return };
        match crate::spoken::show(id, &c.text) {
            crate::spoken::Show::Wait { taken_for } => {
                // A slow voice: the words show, and are still cut where it's cut.
                if taken_for.is_some_and(|w| w > VOICE_WAIT) {
                    c.show_upto(usize::MAX, t);
                }
                return;
            }
            crate::spoken::Show::Drop => {
                self.content = None;
                if self.busy {
                    self.steps_up();
                }
                return;
            }
            crate::spoken::Show::Unlinked => c.show_upto(usize::MAX, t),
            crate::spoken::Show::Words { upto, done: false, .. } => {
                c.show_upto(upto, t);
                return;
            }
            crate::spoken::Show::Words { upto, cut, .. } => {
                if cut {
                    let short = crate::spoken::first_words(&c.text, upto);
                    self.relay(Some(short), None);
                }
                if let Some(c) = self.content.as_mut() {
                    c.show_upto(usize::MAX, t);
                }
            }
        }
        let Some(c) = self.content.as_mut() else { return };
        c.voice = None;
        c.reading_time(t);
        // Said: what Panoram is still doing takes over from it; a step that's over goes.
        if c.under.is_some() {
            if self.busy {
                self.steps_up();
            } else {
                self.steps.clear();
                self.set_under(None);
            }
        }
    }

    /// The steps Panoram is working through come up, if there are any.
    fn steps_up(&mut self) {
        let Some(last) = self.steps.pop() else { return };
        let shown = Shown { text: last, ..Default::default() };
        self.content = None;
        self.take(&shown);
    }

    /// What's left of today's Projord usage, or None when it isn't counted (projord.rs).
    pub fn set_usage(&mut self, left: Option<f32>) {
        self.orb.set_usage(left);
    }

    /// One thing Pano's hands did, straight to the orb (tests and snapshots; Panoram itself
    /// reports through orb.rs `hand`).
    #[cfg(test)]
    pub(crate) fn feed_hand(&mut self, h: crate::orb::Hand) {
        self.orb.feed(h, self.t);
    }

    /// Where the orb rests now.
    #[cfg(test)]
    pub(crate) fn orb_centre(&self) -> (f32, f32) {
        (self.x.p + ORB_C * self.dpi, self.y.p + ORB_C * self.dpi)
    }

    /// What the rest of Panoram reports for the orb (orb.rs): downloads, searching, Pano's
    /// voice, retries, "didn't catch that", no internet.
    pub fn set_signals(&mut self, s: crate::orb::Signals) {
        self.orb.set_signals(s, self.t, self.shown);
    }

    /// The orb's colours: the words' tone, or orange for a retry or no internet.
    fn want_colours(&self) -> [[f32; 3]; 3] {
        match self.content.as_ref().map_or(Tone::Normal, |c| c.tone) {
            Tone::Normal if self.orb.wants_orange(self.t) => tone("warning"),
            Tone::Normal => tone("pro"),
            Tone::Warning => tone("warning"),
            Tone::Confirm => tone("stop"),
            Tone::Success => tone("plus"),
        }
    }

    /// Advances one frame. `latest`: the newest caption. `busy`: Panoram is transcribing, deciding
    /// or acting.
    pub fn step(&mut self, dt: f32, voice: Reading, busy: bool, latest: &Shown) {
        self.t += dt;
        let t = self.t;
        let dpi = self.dpi;
        self.busy = busy;
        // Speaking again doesn't take the last answer down: it stays until what's said replaces
        // it ("Thinking"), so the bubble changes straight from one to the other instead of
        // shrinking to the orb and growing again, and a noise never takes it away (Dec 21, 2026).
        // A voice that lasts (TALK_FOR) does let go of a question held behind a status line.
        const TALK_FOR: f32 = 0.6;
        let started = match (voice.active, self.talk_from) {
            (false, _) => {
                self.talk_from = None;
                false
            }
            (true, None) => {
                self.talk_from = Some((t, false));
                false
            }
            (true, Some((from, done))) => !done && t - from >= TALK_FOR,
        };
        if started {
            self.talk_from = self.talk_from.map(|(from, _)| (from, true));
            if self.held.as_ref().is_some_and(|h| h.tone != Tone::Confirm && !h.pinned) {
                self.held = None;
            }
        }
        self.voice_on = voice.active;
        if voice.active {
            self.voice_until = t + 0.35;
        }
        if latest.id != self.seen {
            self.seen = latest.id;
            self.take(latest);
        }
        // What Pano says and what shows stay together (spoken.rs): a message waiting comes up
        // as it's heard, and the one showing follows the voice.
        self.resolve_next();
        self.follow_voice();
        // A message stays up while Pano is still saying it, and a moment after (Dec 21, 2026: a long
        // spoken reply outlasted its reading time and the bubble closed mid-sentence).
        if crate::voice::speaking_now() {
            if let Some(c) = self.content.as_mut().filter(|c| c.kind == Kind::Message && c.until.is_finite()) {
                c.until = c.until.max(t + AFTER_SPEAKING);
            }
        }
        // Take down what has had its time.
        let expired = self.content.as_ref().is_some_and(|c| {
            !self.hovered && t > c.until && !(c.kind == Kind::Steps && busy)
        });
        if expired {
            self.content = None;
            self.steps.clear();
        }
        if self.held.as_ref().is_some_and(|h| h.until <= t) {
            self.held = None;
        }
        // Widgets that leave with their message go; the player and a checkout stay until they're done.
        if self.media.has_message_widgets() && !self.content.as_ref().is_some_and(|c| c.kind == Kind::Message) {
            self.media.set_widgets(None, dpi, 0.0);
        }
        self.media.reduce = self.reduce;
        let max_w = self.max_text_w();
        self.media.sync(dpi, max_w + (CONTENT_X - PAD) * dpi);

        // Open while in use; close once nothing holds it.
        // A retry or no internet: the words say so too, while working.
        if self.shown && self.orb.take_retried() {
            self.say_status("Trying again");
        }
        if self.shown && self.orb.take_went_offline() {
            self.say_status("No internet connection");
        }
        let in_use = t < self.voice_until
            || busy
            || self.content.is_some()
            || self.next.is_some()
            || self.hovered
            || self.drag.is_some()
            || self.intro_until.is_some()
            || self.orb.holds_open()
            || self.media.holds();
        // Quitting: nothing holds it open any more.
        let in_use = in_use && !self.leaving;
        if in_use && (!self.shown || self.closing) {
            self.open();
        } else if !in_use && self.shown && !self.closing {
            self.closing = true;
        }
        if !self.shown {
            return;
        }

        // Voice level and pitch, smoothed; a slow breath while working.
        let lvl = if voice.active { voice.level } else { 0.0 };
        let k = if lvl > self.level { 22.0 } else { 7.0 };
        self.level += (lvl - self.level) * (1.0 - (-k * dt).exp());
        self.pitch += (voice.pitch - self.pitch) * (1.0 - (-5.0 * dt).exp());

        // Size: the circle while opening or closing, else what's shown.
        let circle = CIRCLE * dpi;
        let keys: Vec<String> = self.content.as_ref().map(|c| c.sources.clone()).unwrap_or_default();
        self.sources.set(&keys);
        self.sources.step(dt, self.reduce, dpi);
        let icons_w = self.sources.width(dpi);
        let block = self.block();
        let ready = !self.closing && t >= self.open_at && self.intro_until.is_none();
        // During Panoram's start, only the circle: text in the big bar would look broken, so
        // anything to say waits until it has settled at its usual size. Otherwise the orb, the
        // words and each widget get their own room (bar_media.rs `place`).
        let place = if ready { crate::bar_media::place(block.map(|b| (b.w as f32, b.h as f32)), icons_w, &mut self.media, dpi) } else { None };
        let (tw, th) = place.map_or((circle, circle), |p| (p.w, p.h));
        // The widgets' top eases to its place without bouncing as the words above change; a
        // widget just come is put straight there (the bubble grows round it). Never above the
        // orb's circle.
        match place.filter(|p| p.media_top > 0.0) {
            Some(p) if self.media_top.p > 0.0 => {
                self.media_goal = p.media_top;
                let (k, _) = if self.reduce { (600.0, 1.0) } else { (SPRING_K, SPRING_Z) };
                self.media_top.step(p.media_top, dt, k, 1.0);
                self.media_top.p = self.media_top.p.max(crate::bar_media::media_floor(dpi));
            }
            Some(p) => (self.media_top, self.media_goal) = (Spring::at(p.media_top), p.media_top),
            None if self.media.is_empty() => (self.media_top, self.media_goal) = (Spring::at(0.0), 0.0),
            None => {}
        }
        // Place: under the pointer while dragged, else from the spot.
        let (a, g) = (self.area, EDGE * dpi);
        let (tx, ty) = if let Some(d) = &self.drag {
            (
                (d.px - d.ox).clamp(a.l, (a.r - self.w.p).max(a.l)),
                (d.py - d.oy).clamp(a.t, (a.b - self.h.p).max(a.t)),
            )
        } else {
            let an = self.anchor;
            let x = match an.grow {
                Grow::Right => an.ax,
                Grow::Both => an.ax - tw / 2.0,
                Grow::Left => an.ax - tw,
            };
            let y = if an.top { an.ay } else { an.ay - th };
            // Shrinking from a bubble to the circle: the circle goes to where the bubble's middle
            // was, not to its anchored corner. Growing again goes back to the spot.
            let to_circle = tw <= circle + 0.5 && th <= circle + 0.5;
            if !to_circle {
                self.collapsed = None;
            } else if self.collapsed.is_none_or(|(at, _, _)| at != an) {
                let bigger = self.w.p > circle * 1.3 || self.h.p > circle * 1.3;
                self.collapsed = bigger.then(|| (an, self.x.p + self.w.p / 2.0, self.y.p + self.h.p / 2.0));
            }
            let (x, y) = match self.collapsed {
                Some((_, cx, cy)) if to_circle => (cx - tw / 2.0, cy - th / 2.0),
                _ => (x, y),
            };
            (x.clamp(a.l + g, (a.r - g - tw).max(a.l + g)), y.clamp(a.t + g, (a.b - g - th).max(a.t + g)))
        };
        // Panoram's start: held in the middle as the circle, then off to its spot on the same
        // spring as every other move, shrinking to its usual size on it too.
        let holding = self.intro_until.is_some_and(|until| t < until);
        let (tx, ty, tw, th) = if holding {
            let circle = CIRCLE * dpi;
            ((a.l + a.r) / 2.0 - circle / 2.0, (a.t + a.b) / 2.0 - circle / 2.0, circle, circle)
        } else {
            (tx, ty, tw, th)
        };
        self.target = (tx, ty, tw, th);
        let (k, z) = if self.reduce { (600.0, 1.0) } else { (SPRING_K, SPRING_Z) };
        if self.intro_until.is_some() {
            self.zoom.step(if holding { INTRO_ZOOM } else { 1.0 }, dt, k, z);
            // The dark circle grows with the way travelled: the size and the place share one
            // spring, so it's full just as the bar first reaches its spot, eased as the spring is
            // (a gentle start, slowing in). It never shrinks back on the spring's small bounce.
            if !holding && self.hole < 1.0 {
                let way = ((INTRO_ZOOM - self.zoom.p) / (INTRO_ZOOM - 1.0)).clamp(0.0, 1.0);
                self.hole = self.hole.max(way);
            }
            if !holding && (self.zoom.p - 1.0).abs() < 0.005 && self.zoom.v.abs() < 0.05 && self.x.resting(tx, dpi) && self.y.resting(ty, dpi) {
                self.zoom = Spring::at(1.0);
                self.intro_until = None;
                self.hole = 1.0;
                if std::mem::take(&mut self.intro_first) {
                    first_intro_finished();
                }
            }
        }
        // Closing, position and size share the no-bounce spring, so it shrinks evenly into its middle.
        let (mk, mz) = if self.drag.is_some() { (DRAG_K, DRAG_Z) } else if self.closing { (k, 1.0) } else { (k, z) };
        self.x.step(tx, dt, mk, mz);
        self.y.step(ty, dt, mk, mz);
        // While Pano holds the mouse and keyboard, the mini bubble faces its pointer; over the
        // bubble or close by, it keeps its last angle rather than spin.
        if let Some((px, py)) = self.orb.sig.pointer {
            let (ocx, ocy) = (self.x.p + ORB_C * dpi, self.y.p + ORB_C * dpi);
            let near = crate::bar_style::RING_R * dpi;
            let over_bubble = px > self.x.p - near && px < self.x.p + self.w.p + near && py > self.y.p - near && py < self.y.p + self.h.p + near;
            if !over_bubble {
                self.orb.face((py - ocy).atan2(px - ocx));
            }
        }
        self.orb.step(dt, t, self.reduce);
        // Closing eases into the circle without bouncing, and the bar is never smaller than it.
        let sz = if self.closing { 1.0 } else { z };
        self.w.step(tw, dt, k, sz);
        self.h.step(th, dt, k, sz);
        for s in [&mut self.w, &mut self.h] {
            if s.p < circle {
                s.p = circle;
                s.v = s.v.max(0.0);
            }
        }

        if self.grow_in < 1.0 {
            self.grow_in = (self.grow_in + dt / POP).min(1.0);
        }
        if self.reduce && !self.closing && self.fade < 1.0 {
            self.fade = (self.fade + dt / 0.15).min(1.0);
        }
        // Back to the circle: it shrinks away (a fade with reduce motion), then the bar is gone.
        if self.closing && self.w.p < circle + CLOSED_WITHIN * dpi && self.h.p < circle + CLOSED_WITHIN * dpi {
            if self.reduce {
                self.fade -= dt / 0.15;
            } else {
                self.shrink += dt / POP;
            }
            if self.fade <= 0.0 || self.shrink >= 1.0 {
                self.shown = false;
                self.closing = false;
                self.collapsed = None;
                self.backdrop = None;
                self.content = None;
                self.held = None;
                self.steps.clear();
            }
        }

        let want = self.want_colours();
        let e = 1.0 - (-8.0 * dt).exp();
        for (c, w) in self.colors.iter_mut().zip(want) {
            for (v, wv) in c.iter_mut().zip(w) {
                *v += (wv - *v) * e;
            }
        }
    }

    /// A status line from the bar itself (a retry, no internet), as a warning.
    fn say_status(&mut self, text: &str) {
        let shown = Shown { text: text.into(), tone: Tone::Warning, ..Default::default() };
        self.take(&shown);
    }

    /// From hidden: the circle grows in, then widens. While closing: open again from where it is.
    fn open(&mut self) {
        let t = self.t;
        if self.shown {
            // Reopen during the close.
            if self.shrink > 0.0 {
                let s = 1.0 - self.shrink.powi(3);
                self.grow_in = 1.0 - (1.0 - s).cbrt();
                self.shrink = 0.0;
            }
            self.closing = false;
            self.fade = self.fade.max(0.0);
            self.open_at = t;
            return;
        }
        let circle = CIRCLE * self.dpi;
        self.shown = true;
        self.closing = false;
        self.shrink = 0.0;
        self.hole = 1.0;
        self.w = Spring::at(circle);
        self.h = Spring::at(circle);
        let (a, g) = (self.area, EDGE * self.dpi);
        let an = self.anchor;
        let x = match an.grow {
            Grow::Right => an.ax,
            Grow::Both => an.ax - circle / 2.0,
            Grow::Left => an.ax - circle,
        };
        let y = if an.top { an.ay } else { an.ay - circle };
        self.x = Spring::at(x.clamp(a.l + g, a.r - g - circle));
        self.y = Spring::at(y.clamp(a.t + g, a.b - g - circle));
        if self.reduce {
            self.grow_in = 1.0;
            self.fade = 0.0;
            self.open_at = t;
        } else {
            self.grow_in = 0.0;
            self.fade = 1.0;
            self.open_at = t + POP + 0.04;
        }
    }

    /// The text to show: what Pano is doing or saying, else "Listening".
    fn block(&self) -> Option<&TextBlock> {
        match &self.content {
            Some(c) => Some(&c.block),
            None if self.shown && !self.closing && self.media.is_empty() => Some(&self.listening),
            None => None,
        }
    }

    /// Whether the next frame would look different from this one, the payment card aside.
    fn animating_besides_card(&self) -> bool {
        if !self.shown {
            return false;
        }
        let (tx, ty, tw, th) = self.target;
        let d = self.dpi;
        let moving = !(self.x.resting(tx, d) && self.y.resting(ty, d) && self.w.resting(tw, d) && self.h.resting(th, d) && self.media_top.resting(self.media_goal, d));
        let popping = self.grow_in < 1.0 || self.shrink > 0.0 || self.fade < 1.0 || self.closing;
        // Words still coming in, or to come in as Pano says them.
        let revealing = self.content.as_ref().is_some_and(|c| (c.reveal && self.t < c.revealed_at) || c.voice.is_some()) || self.next.is_some();
        let want = self.want_colours();
        let recolouring = self.colors.iter().zip(want).any(|(c, w)| c.iter().zip(w).any(|(a, b)| (a - b).abs() > 0.5));
        let waves = self.voice_on || self.level > 0.01;
        let orb = self.orb.animating(self.t, self.reduce) || self.sources.animating();
        let opening = self.t < self.open_at + 0.05 || self.intro_until.is_some();
        moving || popping || revealing || recolouring || waves || orb || self.busy || opening || self.drag.is_some() || self.media.animating_besides_card()
    }

    /// Whether the next frame would look different from this one.
    pub fn animating(&self) -> bool {
        self.shown && (self.animating_besides_card() || self.media.card_moving())
    }

    /// How long to wait for the next frame while animating: `frame`, or longer while only the
    /// payment card turns.
    pub fn frame_gap(&self, frame: std::time::Duration) -> std::time::Duration {
        if self.animating_besides_card() {
            frame
        } else {
            CARD_FRAME.max(frame)
        }
    }

    /// What everything but the payment card is drawn from, while nothing else moves: when it's
    /// the same as the last frame's, only the card's box needs drawing again.
    fn still_key(&self, ox: f32, oy: f32, bw: usize, bh: usize) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let nums = [ox, oy, self.x.p, self.y.p, self.w.p, self.h.p, self.scale(), self.fade, self.hole, self.dpi, self.media.fill_w];
        for n in nums.iter().chain(self.colors.iter().flatten()) {
            n.to_bits().hash(&mut h);
        }
        (bw, bh, self.hovered, self.backdrop.as_ref().map(|b| b.key), self.sources.len()).hash(&mut h);
        if let Some(c) = &self.content {
            (&c.text, &c.under, c.block.w, c.block.h, c.word_at.len()).hash(&mut h);
        }
        h.finish()
    }

    /// For pictures: the payment card as if it came `s` seconds ago (bar_media.rs).
    #[cfg(test)]
    pub(crate) fn card_age(&mut self, s: f32) {
        self.media.card_age(s);
    }

    /// For tests: forget the last frame, so the next is drawn whole.
    #[cfg(test)]
    pub(crate) fn forget_last(&self) {
        *self.last.lock().unwrap() = None;
    }

    /// Where the media area starts on screen (under the words).
    fn media_origin(&self) -> (f32, f32) {
        let dpi = self.dpi;
        (self.x.p + PAD * dpi, self.y.p + self.media_top.p.max(crate::bar_media::media_floor(dpi)))
    }

    /// A point on screen, from the media area's top left.
    fn in_media(&self, px: f32, py: f32) -> (f32, f32) {
        let (ox, oy) = self.media_origin();
        (px - ox, py - oy)
    }

    /// The mouse went down at (px, py) on a game in the bubble: it's the game's, not a drag.
    pub fn game_press(&self, px: f32, py: f32) -> bool {
        let (x, y) = self.in_media(px, py);
        self.shown && !self.closing && self.media.game_hit(x, y) && self.media.game_pointer(crate::games::Ev::Down, x, y)
    }

    /// The pointer moved or let go while a game had it.
    pub fn game_pointer(&self, ev: crate::games::Ev, px: f32, py: f32) {
        let (x, y) = self.in_media(px, py);
        self.media.game_pointer(ev, x, y);
    }

    /// The checkout's room on screen, once the bar has settled around it (None while it moves).
    pub fn checkout_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let (rx, ry, rw, rh) = self.media.checkout_room()?;
        let (tx, ty, tw, th) = self.target;
        let d = self.dpi;
        let settled = self.shown
            && !self.closing
            && self.x.resting(tx, d)
            && self.y.resting(ty, d)
            && self.w.resting(tw, d)
            && self.h.resting(th, d)
            && self.media_top.resting(self.media_goal, d);
        if !settled {
            return None;
        }
        let (ox, oy) = self.media_origin();
        Some(((ox + rx).round() as i32, (oy + ry).round() as i32, rw.round() as i32, rh.round() as i32))
    }

    /// Seconds until something shown is due to be taken down (to wake for it while at rest).
    pub fn next_deadline(&self) -> Option<f32> {
        // A notice waiting for an answer has no deadline (its `until` is infinite).
        self.content.as_ref().map(|c| (c.until - self.t).max(0.0)).filter(|s| s.is_finite())
    }

    /// The window's rectangle on screen (left, top, width, height in pixels): the bar, its
    /// stretch and its glow. None while hidden.
    pub fn frame_rect(&self) -> Option<(i32, i32, i32, i32)> {
        if !self.shown {
            return None;
        }
        let m = MARGIN * self.dpi;
        let sc = self.scale();
        let (cx, cy) = (self.x.p + self.w.p / 2.0, self.y.p + self.h.p / 2.0);
        let half_w = self.w.p / 2.0 * (1.0 + MAX_STRETCH) * sc + m;
        let half_h = self.h.p / 2.0 * (1.0 + MAX_STRETCH) * sc + m;
        let x0 = (cx - half_w).floor() as i32;
        let y0 = (cy - half_h).floor() as i32;
        Some((x0, y0, (cx + half_w).ceil() as i32 - x0, (cy + half_h).ceil() as i32 - y0))
    }

    /// The part of the screen to read for the frosted background: where the bar is and where it's
    /// going, with room around it. None while hidden.
    pub fn backdrop_region(&self) -> Option<(i32, i32, i32, i32)> {
        let (fx, fy, fw, fh) = self.frame_rect()?;
        let (tx, ty, tw, th) = self.target;
        let pad = BLUR_PAD * self.dpi;
        let l = (fx as f32).min(tx) - pad;
        let t = (fy as f32).min(ty) - pad;
        let r = ((fx + fw) as f32).max(tx + tw) + pad;
        let b = ((fy + fh) as f32).max(ty + th) + pad;
        Some((l.floor() as i32, t.floor() as i32, (r - l).ceil() as i32, (b - t).ceil() as i32))
    }

    /// The most the frosted background reads at once, for allocating its buffer once.
    pub fn max_backdrop(dpi: f32, area: Area) -> (usize, usize) {
        let (w, h) = Self::max_frame(dpi, area);
        let pad = (2.0 * BLUR_PAD * dpi).ceil() as usize + 2;
        (w + pad, h + pad)
    }

    /// A new picture of what's behind the bar. Returns whether it looks different (redraw).
    pub fn set_backdrop(&mut self, bgra: &[u8], stride: usize, x: i32, y: i32, w: usize, h: usize) -> bool {
        let b = Backdrop::new(bgra, stride, x, y, w, h);
        let changed = self.backdrop.as_ref().is_none_or(|o| o.key != b.key);
        self.backdrop = Some(b);
        changed
    }

    /// The largest window the bar can need, for allocating its buffer once.
    pub fn max_frame(dpi: f32, area: Area) -> (usize, usize) {
        let m = 2.0 * MARGIN * dpi;
        let w = ((CONTENT_X + PAD + MAX_TEXT_W + 4.0).max(CIRCLE * INTRO_ZOOM) * dpi * (1.0 + MAX_STRETCH) + m).ceil() as usize + 2;
        let h = ((area.b - area.t) * 0.6 + 2.0 * PAD * dpi + LINE * dpi + crate::bar_style::CHECKOUT_H * dpi) * (1.0 + MAX_STRETCH) + m;
        (w, h.ceil() as usize + 2)
    }

    /// Draws the bar into a cleared, premultiplied BGRA buffer of `bw` x `bh` pixels whose top
    /// left is at (`ox`, `oy`) on screen.
    pub fn render(&self, buf: &mut [u8], bw: usize, bh: usize, ox: f32, oy: f32) {
        if !self.shown {
            return;
        }
        let sc = self.scale();
        if sc <= 0.002 {
            return;
        }
        let dpi = self.dpi;
        let t = self.t;
        let style = look();
        let (x, y, w, h) = (self.x.p, self.y.p, self.w.p, self.h.p);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        // Squash and stretch: longer along the way it's moving, by its speed; same area.
        let speed = self.x.v.hypot(self.y.v) / dpi;
        let st = if self.reduce { 0.0 } else { (speed * 0.00005).min(MAX_STRETCH) };
        let ang = self.y.v.atan2(self.x.v);
        let (sa, ca) = ang.sin_cos();
        let rad = (crate::bar_style::BUBBLE_R * dpi).min(h / 2.0);
        let col = self.colors[1];
        let fade = self.fade.clamp(0.0, 1.0);
        // The very first start: the dark circle behind the orb, still growing in (None: full). It
        // grows out from the orb's edge, a thin ring first, thickening to the bar's edge; behind
        // the orb it darkens in step, so the orb alone shows while held.
        let orb_edge = crate::orb::ORB_R * dpi;
        let hole = (self.hole < 1.0).then_some((orb_edge + (rad - orb_edge) * self.hole, self.hole));

        // The orb and its states (orb.rs), worked out once for this frame.
        let confirm = self.content.as_ref().is_some_and(|c| c.tone == Tone::Confirm);
        // Waiting for your yes: red and still, so no breath.
        let breath = if self.busy && !self.reduce && !confirm { 1.0 + 0.07 * (t * std::f32::consts::TAU / 1.6).sin() } else { 1.0 };
        let listen = if self.voice_on && !self.closing && !self.reduce { self.level.min(1.0) } else { 0.0 };
        publish_orb(x + ORB_C * dpi, y + ORB_C * dpi, self.colors, dpi);
        let orb = self.orb.frame(&crate::orb::Look {
            x: x + ORB_C * dpi,
            y: y + ORB_C * dpi,
            dpi,
            t,
            colors: self.colors,
            breath,
            listen,
            pitch: self.pitch,
            reduce: self.reduce,
        });
        // Where a message came from: its icons start the text, which moves over for them.
        let icons_k = self.sources.k.p.clamp(0.0, 1.0);
        let icons_x = x + CONTENT_X * dpi;
        let icons_on = self.sources.len() > 0;

        // Text: shown once the bar has widened past the orb, faded at the right and bottom edges
        // while the bar is still growing or shrinking, never closer than the padding to the edge.
        let block = self.block();
        let widen = ((w - WIDEN_FROM * dpi) / (WIDEN_OVER * dpi)).clamp(0.0, 1.0);
        let (tw, th) = (self.target.2, self.target.3);
        let gx = ((tw - w).abs() / (FADE_X_OVER * dpi)).min(1.0);
        let gy = ((th - h).abs() / (FADE_Y_OVER * dpi)).min(1.0);
        let (ex, fade_x) = (x + w - PAD * dpi, FADE_X * dpi * gx);
        let (ey, fade_y) = (y + h - FADE_BOTTOM * dpi, FADE_Y * dpi * gy);
        let (text_x, text_y) = (x + CONTENT_X * dpi + self.sources.width(dpi) * icons_k, y + PAD * dpi);
        let word_alpha: Vec<f32> = self.content.as_ref().map(|c| c.word_alpha(t)).unwrap_or_default();
        // Pano's clicks, keys and scrolls while it holds the mouse and keyboard: the pointer's
        // ripple (ripple.rs) through the bubble, a click's out to the far corner, a key's small.
        let ripples: Vec<(f32, f32, f32, f32, f32)> = self
            .orb
            .ripples(t, x + ORB_C * dpi, y + ORB_C * dpi, dpi)
            .into_iter()
            .map(|(rx, ry, age, small)| {
                let far = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].iter().map(|(px, py)| (px - rx).hypot(py - ry)).fold(0.0, f32::max);
                (rx, ry, age, if small { crate::ripple::SMALL_REACH } else { far / dpi }, crate::ripple::life(small))
            })
            .collect();

        let sdf = |lx: f32, ly: f32| {
            let qx = lx.abs() - (w / 2.0 - rad);
            let qy = ly.abs() - (h / 2.0 - rad);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad
        };

        // The widgets (bar_media.rs), under the words.
        let has_media = !self.media.is_empty() && widen > 0.0;
        let (media_x, media_y) = self.media_origin();
        // The words end above the widgets: while the widgets' top eases down to make room for
        // more lines, the lines not yet clear of it fade in as it passes (at rest, nothing fades).
        let half = crate::bar_style::HALF * dpi;
        let words_end = if has_media { media_y - half } else { f32::INFINITY };

        // Only the payment card tilting, at full size and still otherwise: the last frame, with
        // just the card's box drawn again (a full frame of a big bubble costs many times more).
        // At full size and resting, a pixel under a solid payment card is only the card's.
        let solid_ok = has_media && widen >= 1.0 && (sc - 1.0).abs() < 1e-3 && st < 1e-4 && hole.is_none();
        let still = self.media.card_moving() && !self.animating_besides_card() && (sc - 1.0).abs() < 1e-3 && st < 1e-4;
        let key = still.then(|| self.still_key(ox, oy, bw, bh));
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        // The card's pixels in this frame, a little over (left, top, right, bottom).
        let card = self.media.card_drawn().map_or([0; 4], |b| {
            let px = |v: f32, o: f32, n: usize| ((v - o).max(0.0) as usize).min(n);
            [px(media_x + b[0] - 2.0, ox, bw), px(media_y + b[1] - 2.0, oy, bh), px(media_x + b[2] + 3.0, ox, bw), px(media_y + b[3] + 3.0, oy, bh)]
        });
        let (mut rows, mut cols) = (0..bh, 0..bw);
        if let (Some(k), Some(l)) = (key, last.as_ref()) {
            if l.key == k && l.buf.len() == bw * bh * 4 && buf.len() >= l.buf.len() {
                buf[..l.buf.len()].copy_from_slice(&l.buf);
                // Where it was and where it is now.
                let (i0, j0, i1, j1) = (card[0].min(l.card[0]), card[1].min(l.card[1]), card[2].max(l.card[2]), card[3].max(l.card[3]));
                (rows, cols) = (j0..j1.max(j0), i0..i1.max(i0));
                for j in rows.clone() {
                    buf[(j * bw + cols.start) * 4..(j * bw + cols.end) * 4].fill(0);
                }
            }
        }

        for j in rows {
            let py = oy + j as f32 + 0.5;
            for i in cols.clone() {
                let px = ox + i as f32 + 0.5;
                // Under a solid payment card (bar_media.rs), well inside the bubble, nothing else
                // shows: only the card is drawn.
                if solid_ok
                    && ((px > x + 1.0 && px < x + w - 1.0 && py > y + rad && py < y + h - rad) || (px > x + rad && px < x + w - rad && py > y + 1.0 && py < y + h - 1.0))
                    && px < ex - fade_x
                    && py < ey - fade_y
                {
                    if let Some(c) = self.media.solid(px - media_x, py - media_y) {
                        let o = (j * bw + i) * 4;
                        let a = fade;
                        buf[o..o + 4].copy_from_slice(&[(c[2] * a) as u8, (c[1] * a) as u8, (c[0] * a) as u8, (a * 255.0) as u8]);
                        continue;
                    }
                }
                // Back from the screen to the unscaled, unstretched bar.
                let (vx, vy) = ((px - cx) / sc, (py - cy) / sc);
                let (u, v) = (vx * ca + vy * sa, -vx * sa + vy * ca);
                let (u, v) = (u / (1.0 + st), v * (1.0 + st));
                let (lx, ly) = (u * ca - v * sa, u * sa + v * ca);
                // No glow around the bar (user, Dec 19, 2026): only the bar itself.
                let d = sdf(lx, ly) * sc;
                let cover = (0.5 - d).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                // The checkout's room is left clear: its own window shows there, and takes clicks.
                if has_media && self.media.in_checkout(cx + lx - media_x, cy + ly - media_y) {
                    continue;
                }
                let mut a = 0.0;
                let mut c = col;
                let (bx, by) = (cx + lx, cy + ly);
                if cover > 0.0 {
                    // Frosted: what's behind, blurred and darkened; plain dark without a picture.
                    let fill = match hole {
                        Some((r, k)) if k > 0.0 => {
                            let d = lx.hypot(ly);
                            let behind = k + (1.0 - k) * smoothstep(orb_edge - HOLE_SOFT * dpi, orb_edge, d);
                            cover.min(0.5 - (d - r) * sc) * behind
                        }
                        Some(_) => 0.0,
                        None => cover,
                    };
                    match &self.backdrop {
                        Some(bd) => over(&mut c, &mut a, mix(bd.at(px, py), style.fill, BLUR_TINT), fill),
                        None => over(&mut c, &mut a, style.fill, fill * NO_FROST),
                    }
                    for &(rx, ry, age, reach, life) in &ripples {
                        let k = crate::ripple::at(age, (bx - rx).hypot(by - ry), reach, life, dpi, self.reduce);
                        if k > 0.0 {
                            over(&mut c, &mut a, col, k * cover);
                        }
                    }
                    orb.paint(bx, by, cover, &mut c, &mut a);
                    if icons_on && widen > 0.0 {
                        self.sources.paint(bx, by, icons_x, y + ORB_C * dpi, dpi, (widen * 1.5).min(1.0) * cover, &mut c, &mut a);
                    }
                    // The words.
                    if let Some(b) = block {
                        let (mx, my) = ((bx - text_x).floor(), (by - text_y).floor());
                        if widen > 0.0 && mx >= 0.0 && my >= 0.0 && (mx as usize) < b.w && (my as usize) < b.h {
                            let k = my as usize * b.w + mx as usize;
                            let m = b.alpha[k];
                            if m > 0 {
                                let wa = match b.word[k] {
                                    0 => 1.0,
                                    n => word_alpha.get(n as usize - 1).copied().unwrap_or(1.0),
                                };
                                let fr = if bx >= ex { 0.0 } else if fade_x > 0.5 && bx > ex - fade_x { (ex - bx) / fade_x } else { 1.0 };
                                let fb = if by >= ey { 0.0 } else if fade_y > 0.5 && by > ey - fade_y { (ey - by) / fade_y } else { 1.0 };
                                let fm = ((words_end - by) / half).clamp(0.0, 1.0);
                                let ta = m as f32 / 255.0 * wa * widen * fr * fb * fm * cover;
                                if ta > 0.0 {
                                    let is_link = b.word[k] > 0 && b.link.get(b.word[k] as usize - 1).is_some_and(|&l| l > 0);
                                    over(&mut c, &mut a, if is_link { style.link } else { style.text }, ta);
                                }
                            }
                        }
                    }
                    if has_media {
                        let fr = if bx >= ex { 0.0 } else if fade_x > 0.5 && bx > ex - fade_x { (ex - bx) / fade_x } else { 1.0 };
                        let fb = if by >= ey { 0.0 } else if fade_y > 0.5 && by > ey - fade_y { (ey - by) / fade_y } else { 1.0 };
                        self.media.paint(bx - media_x, by - media_y, t, &mut c, &mut a, widen * fr * fb * cover);
                    }
                }
                let a = (a * fade).min(1.0);
                if a > 0.002 {
                    let o = (j * bw + i) * 4;
                    buf[o] = (c[2] * a) as u8;
                    buf[o + 1] = (c[1] * a) as u8;
                    buf[o + 2] = (c[0] * a) as u8;
                    buf[o + 3] = (a * 255.0) as u8;
                }
            }
        }
        match (key, last.as_mut()) {
            (Some(key), Some(l)) => {
                l.key = key;
                l.card = card;
                l.buf.clear();
                l.buf.extend_from_slice(&buf[..bw * bh * 4]);
            }
            (Some(key), None) => *last = Some(LastFrame { key, buf: buf[..bw * bh * 4].to_vec(), card }),
            (None, _) => *last = None,
        }
    }
}

/// Paints `src` at alpha `sa` over the straight colour `c` with alpha `a`.
#[inline]
pub(crate) fn over(c: &mut [f32; 3], a: &mut f32, src: [f32; 3], sa: f32) {
    if sa <= 0.0 {
        return;
    }
    let na = sa + *a * (1.0 - sa);
    if na > 0.0 {
        for k in 0..3 {
            c[k] = (src[k] * sa + c[k] * *a * (1.0 - sa)) / na;
        }
    }
    *a = na;
}

/// Where the orb is on screen and its colours, from the bar's last frame, for Panoram's on-screen
/// pointer to come out of (pointer.rs).
static ORB_SPOT: std::sync::Mutex<Option<(f32, f32, [[f32; 3]; 3], f32, std::time::Instant)>> = std::sync::Mutex::new(None);

fn publish_orb(x: f32, y: f32, colors: [[f32; 3]; 3], dpi: f32) {
    if let Ok(mut s) = ORB_SPOT.lock() {
        *s = Some((x, y, colors, dpi, std::time::Instant::now()));
    }
}

/// The orb's centre (screen pixels), its colours and scale, while the bar is showing (drawn in
/// the last half second).
pub fn orb_spot() -> Option<((f32, f32), [[f32; 3]; 3], f32)> {
    let s = ORB_SPOT.lock().ok()?;
    let (x, y, c, dpi, at) = (*s)?;
    (at.elapsed().as_secs_f32() < 0.5).then_some(((x, y), c, dpi))
}

/// The orb's colours: the bar's last ones, else its blue.
pub fn orb_colors() -> [[f32; 3]; 3] {
    ORB_SPOT.lock().ok().and_then(|s| s.map(|v| v.2)).unwrap_or_else(|| tone("pro"))
}

#[inline]
pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub(crate) fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Where the bar's spot is saved.
#[cfg_attr(not(windows), allow(dead_code))]
fn spot_path() -> std::path::PathBuf {
    crate::config::app_dir().join("bar.json")
}

#[cfg(windows)]
mod imp {
    use super::{spot_path, Area, Bar};

    /// Opens one of the bar's links (only the legal pages, compiled in) in the browser.
    fn open_page(url: &str) {
        if !crate::input_gate::allowed() {
            return;
        }
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
    use crate::meter::VoiceMeter;
    use crate::ui_state::Captions;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, SRCCOPY, DeleteObject, GetDC, GetDeviceCaps, ReleaseDC,
        SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        DIB_RGB_COLORS, LOGPIXELSX,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetSystemMetrics,
        GetWindowLongPtrW, IsWindow, LoadCursorW, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW,
        PostQuitMessage, RegisterClassExW, SetCursor, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, SystemParametersInfoW, UpdateLayeredWindow, EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, HTCLIENT,
        HTTRANSPARENT, HWND_TOPMOST, IDC_HAND, MA_NOACTIVATE, MSG, PM_REMOVE, QS_ALLINPUT, SM_CXSCREEN,
        SM_CYSCREEN, SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MOUSEACTIVATE, WM_NCHITTEST, WM_QUIT, WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    /// Another program came to the front (Windows tells us; nothing is polled).
    static FRONT_CHANGED: AtomicBool = AtomicBool::new(false);
    /// The event the overlay thread sleeps on while nothing changes (see [`wake`]).
    static WAKE: AtomicIsize = AtomicIsize::new(0);

    pub fn wake() {
        let h = WAKE.load(Ordering::Relaxed);
        if h != 0 {
            unsafe { SetEvent(h as _) };
        }
    }

    unsafe extern "system" fn on_front(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
        FRONT_CHANGED.store(true, Ordering::Relaxed);
        wake();
    }

    /// When a program comes to the front, the bar goes back on top then, and again shortly
    /// after: a game often makes its window full screen and topmost a moment after it's in front.
    const RAISE_AFTER: [Duration; 3] = [Duration::ZERO, Duration::from_millis(300), Duration::from_millis(1500)];
    /// A game takes exclusive full screen a moment to a few seconds after it comes to the front.
    const CHECK_AFTER: [Duration; 4] =
        [Duration::from_millis(500), Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(12)];
    /// While shown but still, how often to look at the pointer (for hovering): nothing is drawn.
    const REST_POLL: Duration = Duration::from_millis(50);
    const FRAME: Duration = Duration::from_millis(16);

    /// The pointer is over the bar (and Panoram isn't acting), or the bar is being dragged: the
    /// window takes the mouse.
    static HOT: AtomicBool = AtomicBool::new(false);
    static PRESSED: AtomicBool = AtomicBool::new(false);
    static RELEASED: AtomicBool = AtomicBool::new(false);

    #[derive(Default)]
    struct Shared {
        hwnd: AtomicIsize,
        closed: AtomicBool,
    }

    pub struct Overlay {
        shared: Arc<Shared>,
    }

    impl Overlay {
        /// Starts the bar, driven by `voice` and `captions`. Returns immediately; the window
        /// lives on its own thread until [`Overlay::hide`] is called.
        pub fn show(voice: Arc<VoiceMeter>, captions: Arc<Captions>) -> Overlay {
            let shared = Arc::new(Shared::default());
            let s = shared.clone();
            let _ = std::thread::Builder::new()
                .name("overlay".into())
                .spawn(move || unsafe { run(&voice, &captions, &s) });
            Overlay { shared }
        }

        pub fn hide(&self) {
            self.shared.closed.store(true, Ordering::SeqCst);
            let h = self.shared.hwnd.swap(0, Ordering::SeqCst);
            if h != 0 {
                unsafe {
                    PostMessageW(h as HWND, WM_CLOSE, 0, 0);
                }
            }
        }
    }

    impl Drop for Overlay {
        fn drop(&mut self) {
            self.hide();
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // Clicks fall through to whatever is underneath, except on the bar (see HOT).
            WM_NCHITTEST => {
                if HOT.load(Ordering::Relaxed) {
                    HTCLIENT as LRESULT
                } else {
                    HTTRANSPARENT as LRESULT
                }
            }
            WM_SETCURSOR if HOT.load(Ordering::Relaxed) => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
                1
            }
            // Clicking the bar doesn't take the focus from the app you're in.
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                PRESSED.store(true, Ordering::Relaxed);
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                RELEASED.store(true, Ordering::Relaxed);
                0
            }
            WM_CAPTURECHANGED => {
                RELEASED.store(true, Ordering::Relaxed);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn work_area() -> Area {
        let mut r: RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as _, 0) == 0 || r.right <= r.left {
            r = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
        }
        Area { l: r.left as f32, t: r.top as f32, r: r.right as f32, b: r.bottom as f32 }
    }

    /// Windows "Animation effects" is off (Settings > Accessibility > Visual effects).
    unsafe fn reduce_motion() -> bool {
        let mut on: i32 = 1;
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0) != 0 && on == 0
    }

    unsafe fn run(voice: &VoiceMeter, captions: &Captions, shared: &Shared) {
        let screen_dc = GetDC(std::ptr::null_mut());
        let dpi = (GetDeviceCaps(screen_dc, LOGPIXELSX as _) as f32 / 96.0).max(1.0);
        let mut area = work_area();
        let mut bar = Bar::new(dpi, area);
        if let Ok(s) = std::fs::read_to_string(spot_path()) {
            bar.restore_spot(&s);
        }
        bar.reduce = reduce_motion();
        // The buffer is made once, big enough for the largest bar on this screen.
        let (max_w, max_h) = Bar::max_frame(dpi, area);

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("PanoramOverlay");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc); // fails harmlessly if already registered by an earlier start
        let title = wide("Panoram");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return;
        }
        // Visible to the user, invisible to screen capture (Windows 10 2004 and later).
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        // 32-bit top-down DIB with premultiplied BGRA, as UpdateLayeredWindow expects.
        let mem_dc = CreateCompatibleDC(screen_dc);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: max_w as i32,
            biHeight: -(max_h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dib.is_null() || bits.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            DestroyWindow(hwnd);
            return;
        }
        let old = SelectObject(mem_dc, dib);
        let dib_buf = std::slice::from_raw_parts_mut(bits as *mut u8, max_w * max_h * 4);
        // Where the screen behind the bar is read for its frosted background. The bar itself is
        // left out of screen reads (WDA_EXCLUDEFROMCAPTURE), so it never blurs itself. The
        // picture stays in this buffer: it's never saved or sent anywhere.
        let (grab_w, grab_h) = Bar::max_backdrop(dpi, area);
        let grab_dc = CreateCompatibleDC(screen_dc);
        let mut gbmi = bmi;
        gbmi.bmiHeader.biWidth = grab_w as i32;
        gbmi.bmiHeader.biHeight = -(grab_h as i32);
        let mut gbits: *mut core::ffi::c_void = std::ptr::null_mut();
        let grab = CreateDIBSection(grab_dc, &gbmi, DIB_RGB_COLORS, &mut gbits, std::ptr::null_mut(), 0);
        let grab_old = if grab.is_null() { std::ptr::null_mut() } else { SelectObject(grab_dc, grab) };
        let grab_buf: &[u8] =
            if gbits.is_null() { &[] } else { std::slice::from_raw_parts(gbits as *const u8, grab_w * grab_h * 4) };
        let mut next_grab = Instant::now();
        let mut grabs_logged = 0;
        let mut frame: Vec<u8> = Vec::new();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // The same picture, shared with a full-screen game that has the overlay loaded (ingame.rs).
        let ingame = crate::ingame::Writer::open();
        let screen = (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32);

        let event = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
        WAKE.store(event as isize, Ordering::Relaxed);
        shared.hwnd.store(hwnd as isize, Ordering::SeqCst);
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(on_front),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let raise = || {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        };
        let mut raise_at: Vec<Instant> = Vec::new();
        // When to look whether the program in front took the screen to itself (exclusive full
        // screen), where only the in-game overlay can show the bar.
        let mut check_at: Vec<Instant> = Vec::new();
        let mut msg: MSG = std::mem::zeroed();
        let mut last = Instant::now();
        let mut game_held = false;
        let mut on_screen = false;
        let mut drawn: Option<(i32, i32, i32, i32)> = None;

        'outer: loop {
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                DispatchMessageW(&msg);
            }
            if shared.closed.load(Ordering::SeqCst) {
                break;
            }
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f32().min(0.1);
            last = now;
            let busy = captions.is_busy();

            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            let (mx, my) = (p.x as f32, p.y as f32);
            // A game in the bubble takes the mouse on it (owner, Dec 23: games take mouse and
            // touch); elsewhere a press drags the bubble as before.
            if PRESSED.swap(false, Ordering::Relaxed) {
                if bar.game_press(mx, my) {
                    game_held = true;
                } else if !bar.press(mx, my) {
                    ReleaseCapture();
                }
            }
            if bar.dragging() {
                bar.drag_to(mx, my);
            }
            let released = RELEASED.swap(false, Ordering::Relaxed);
            if game_held {
                bar.game_pointer(if released { crate::games::Ev::Up } else { crate::games::Ev::Move }, mx, my);
                game_held = !released;
            } else if released && bar.release() {
                if let Some(url) = bar.take_link() {
                    open_page(url);
                }
            }
            if let Some(cmd) = captions.take_command() {
                bar.apply(cmd);
                if cmd != crate::ui_state::BarCommand::Clear {
                    bar.placed();
                }
            }
            match super::take_uncover() {
                Some(super::Uncover::Off(r)) => {
                    bar.uncover(r.map(|v| v as f32), bar.hit(mx, my));
                }
                Some(super::Uncover::To(top, col)) => {
                    bar.uncover_to(top, col, bar.hit(mx, my));
                }
                None => {}
            }
            if let Some((hold, first)) = super::take_intro() {
                bar.intro(hold, first);
            }
            let was_shown = bar.shown();
            bar.set_usage(crate::orb::usage_left());
            bar.set_signals(crate::orb::read());
            bar.leaving = super::LEAVING.load(std::sync::atomic::Ordering::SeqCst);
            bar.step(dt, voice.read(), busy, &captions.get_full());
            if bar.shown() && !was_shown {
                // Opening: the screen or the motion setting may have changed while hidden.
                let a = work_area();
                if (a.l, a.t, a.r, a.b) != (area.l, area.t, area.r, area.b) {
                    area = a;
                    bar.set_area(a);
                }
                bar.reduce = reduce_motion();
            }
            // The checkout's window goes where the bar made room for it (checkout.rs).
            if crate::widgets::checkout::is_open() {
                crate::widgets::checkout::place(bar.checkout_rect());
            }
            super::publish(&bar);
            if bar.take_spot_changed() {
                let _ = std::fs::write(spot_path(), bar.saved_spot());
            }
            // Over the bar and Panoram isn't acting: take clicks there and hold what's shown.
            let over = bar.hit(mx, my);
            bar.set_hover(over && !busy);
            let hot = bar.dragging() || (over && !busy);
            if hot != HOT.swap(hot, Ordering::Relaxed) {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let ex = if hot { ex & !(WS_EX_TRANSPARENT as isize) } else { ex | WS_EX_TRANSPARENT as isize };
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
            }
            if FRONT_CHANGED.swap(false, Ordering::Relaxed) {
                raise_at = RAISE_AFTER.iter().map(|d| now + *d).collect();
                check_at = CHECK_AFTER.iter().map(|d| now + *d).collect();
            }
            if check_at.first().is_some_and(|t| *t <= now) {
                check_at.remove(0);
                crate::ingame::maybe_load(|m| crate::logs::append("overlay", &m));
            }
            if let Some(g) = &ingame {
                g.alive();
            }

            // The frosted background: read what's behind the bar now and then while it's up, and
            // redraw only if it changed.
            if bar.shown() && !grab_buf.is_empty() && now >= next_grab {
                next_grab = now + super::BLUR_EVERY;
                if let Some((gx, gy, gw, gh)) = bar.backdrop_region() {
                    let (gw, gh) = ((gw.max(1) as usize).min(grab_w), (gh.max(1) as usize).min(grab_h));
                    let read_at = Instant::now();
                    let read = BitBlt(grab_dc, 0, 0, gw as i32, gh as i32, screen_dc, gx, gy, SRCCOPY) != 0;
                    // For the speed rule: how long reading the screen takes, the first few times.
                    if grabs_logged < 3 {
                        grabs_logged += 1;
                        crate::logs::append("overlay", &format!("read {gw}x{gh} behind the bar in {:.2} ms", read_at.elapsed().as_secs_f64() * 1000.0));
                    }
                    if read
                        && bar.set_backdrop(grab_buf, grab_w * 4, gx, gy, gw, gh)
                    {
                        drawn = None;
                    }
                }
            }
            let animating = bar.animating();
            match bar.frame_rect() {
                Some(rect) => {
                    if !on_screen {
                        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        raise(); // just appeared: make sure nothing covers it
                        on_screen = true;
                    }
                    if raise_at.first().is_some_and(|t| *t <= now) {
                        raise_at.remove(0);
                        raise();
                    }
                    // Draw only when something changed.
                    if animating || drawn != Some(rect) {
                        let (fx, fy) = (rect.0, rect.1);
                        let fw = (rect.2.max(1) as usize).min(max_w);
                        let fh = (rect.3.max(1) as usize).min(max_h);
                        frame.clear();
                        frame.resize(fw * fh * 4, 0);
                        bar.render(&mut frame, fw, fh, fx as f32, fy as f32);
                        for row in 0..fh {
                            dib_buf[row * max_w * 4..row * max_w * 4 + fw * 4]
                                .copy_from_slice(&frame[row * fw * 4..(row + 1) * fw * 4]);
                        }
                        let pos = POINT { x: fx, y: fy };
                        let sz = SIZE { cx: fw as i32, cy: fh as i32 };
                        let src = POINT { x: 0, y: 0 };
                        UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
                        if crate::taskbar_thumb::active() {
                            crate::taskbar_thumb::bar_drawn(Some((&frame, fw, fh)));
                        }
                        if let Some(g) = &ingame {
                            g.write(&frame, fw as u32, fh as u32, fx, fy, screen, true);
                        }
                        drawn = Some(rect);
                    }
                }
                None => {
                    if on_screen {
                        if crate::taskbar_thumb::active() {
                            crate::taskbar_thumb::bar_drawn(None);
                        }
                        ShowWindow(hwnd, SW_HIDE);
                        // A game's sounds stop with the bubble.
                        crate::game_host::hidden();
                        if let Some(g) = &ingame {
                            g.write(&[], 0, 0, 0, 0, screen, false);
                        }
                        on_screen = false;
                        drawn = None;
                    }
                }
            }

            // Sleep until the next frame, the next check, or a change.
            let wait = if animating {
                bar.frame_gap(FRAME).saturating_sub(now.elapsed())
            } else if on_screen {
                let due = bar
                    .next_deadline()
                    .and_then(|s| Duration::try_from_secs_f32(s).ok())
                    .map_or(REST_POLL, |d| d.min(REST_POLL));
                due.max(Duration::from_millis(1))
            } else {
                let next = raise_at.iter().chain(check_at.iter()).min().map(|t| t.saturating_duration_since(now));
                next.unwrap_or(Duration::from_secs(3600))
            };
            if !wait.is_zero() {
                MsgWaitForMultipleObjects(1, &event, 0, wait.as_millis().min(u32::MAX as u128) as u32, QS_ALLINPUT);
            }
        }

        WAKE.store(0, Ordering::Relaxed);
        if !hook.is_null() {
            UnhookWinEvent(hook);
        }
        if !event.is_null() {
            windows_sys::Win32::Foundation::CloseHandle(event);
        }
        SelectObject(mem_dc, old);
        DeleteObject(dib);
        DeleteDC(mem_dc);
        if !grab.is_null() {
            SelectObject(grab_dc, grab_old);
            DeleteObject(grab);
        }
        DeleteDC(grab_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
}

/// macOS and Linux: the same bar, drawn by the same code, in the window [`crate::bar_window`]
/// makes there. This loop is Windows' loop (in `imp`) with the window's calls swapped for that
/// one's; Windows keeps its own, driven by its window messages.
#[cfg(not(windows))]
mod other {
    use super::{spot_path, Bar};
    use crate::bar_window::{Mouse, Window};
    use crate::meter::VoiceMeter;
    use crate::ui_state::Captions;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    /// Set by [`wake`]; the loop sleeps on it while nothing changes.
    static WOKEN: Mutex<bool> = Mutex::new(false);
    static WAKER: Condvar = Condvar::new();

    pub fn wake() {
        if let Ok(mut w) = WOKEN.lock() {
            *w = true;
            WAKER.notify_all();
        }
    }

    /// Sleeps for `d`, or less if something wakes the bar.
    fn sleep(d: Duration) {
        let Ok(w) = WOKEN.lock() else { return };
        if let Ok((mut w, _)) = WAKER.wait_timeout_while(w, d, |w| !*w) {
            *w = false;
        }
    }

    /// While shown but still, how often to look at the pointer (for hovering): nothing is drawn.
    /// Over the bar, every frame, so a quick click isn't missed between looks.
    const REST_POLL: Duration = Duration::from_millis(50);
    const FRAME: Duration = Duration::from_millis(16);
    /// When a program comes to the front, the bar goes back on top then, and again shortly after
    /// (as on Windows: a game often goes full screen a moment after it's in front).
    const RAISE_AFTER: [Duration; 3] = [Duration::ZERO, Duration::from_millis(300), Duration::from_millis(1500)];

    pub struct Overlay {
        closed: Arc<AtomicBool>,
    }

    impl Overlay {
        /// Starts the bar, driven by `voice` and `captions`. Returns at once; the bar lives on its
        /// own thread until [`Overlay::hide`].
        pub fn show(voice: Arc<VoiceMeter>, captions: Arc<Captions>) -> Overlay {
            let closed = Arc::new(AtomicBool::new(false));
            let c = closed.clone();
            let _ = std::thread::Builder::new().name("overlay".into()).spawn(move || run(&voice, &captions, &c));
            Overlay { closed }
        }

        pub fn hide(&self) {
            self.closed.store(true, Ordering::SeqCst);
            wake();
        }
    }

    impl Drop for Overlay {
        fn drop(&mut self) {
            self.hide();
        }
    }

    /// `--bar-check`: opens the bar's window, shows a real frame of the bar in it, and checks
    /// the window is where it should be, on top, click-through, and (macOS) left out of
    /// Panoram's own screen pictures. Returns what was checked.
    pub fn check() -> Result<String, String> {
        use crate::meter::Reading;
        use crate::ui_state::{Shown, Tone};
        let mut win = Window::open().map_err(|e| e.to_string())?;
        let dpi = win.scale();
        let area = win.area();
        let mut bar = Bar::new(dpi, area);
        let talk = Reading { level: 0.6, pitch: 0.5, active: true };
        let quiet = Reading { level: 0.0, pitch: 0.4, active: false };
        let ask = Shown { id: 1, text: "Delete 3 files?".into(), message: true, tone: Tone::Confirm, pinned: true, ..Default::default() };
        for i in 0..160 {
            if i < 36 {
                bar.step(1.0 / 60.0, talk, false, &Shown::default());
            } else {
                bar.step(1.0 / 60.0, quiet, false, &ask);
            }
        }
        let (x, y, w, h) = bar.frame_rect().ok_or("the bar didn't open")?;
        let (w, h) = (w as usize, h as usize);
        let mut frame = vec![0u8; w * h * 4];
        bar.render(&mut frame, w, h, x as f32, y as f32);
        // Linux: what's behind, read before the bar shows, to put back in screen pictures.
        let mut behind = Vec::new();
        let read = (!win.reads_behind_itself()).then(|| win.read_behind(x, y, w, h, &mut behind)).flatten();
        win.show(&frame, w, h, x, y);
        win.take_mouse(None, false);
        let mut notes = vec![format!("scale {dpi}, work area {:?}, the bar at {x},{y} {w}x{h}", (area.l, area.t, area.r, area.b))];
        let mut result = win.verify(&frame, w, h, x, y, &mut notes);
        if result.is_ok() && read.is_some() {
            // Panoram's own screen picture shows what's behind the bar, not the bar.
            match crate::screen::capture_full() {
                Ok(img) => {
                    let mut shot = vec![0u8; w * h * 4];
                    for j in 0..h {
                        for i in 0..w {
                            if let Some(p) = img.get_pixel_checked((x + i as i32) as u32, (y + j as i32) as u32) {
                                shot[(j * w + i) * 4..][..4].copy_from_slice(&[p.0[2], p.0[1], p.0[0], 255]);
                            }
                        }
                    }
                    let solid: Vec<u8> = behind.chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
                    let to_behind = crate::bar_window::distance(&solid, w, h, &shot, w * 4).unwrap_or(255.0);
                    let to_bar = crate::bar_window::distance(&frame, w, h, &shot, w * 4).unwrap_or(0.0);
                    notes.push(format!("Panoram's screen picture vs what's behind the bar: {to_behind:.1}, vs the bar: {to_bar:.1}"));
                    if to_behind > 2.0 {
                        result = Err("the bar shows in Panoram's own screen picture".into());
                    } else {
                        notes.push("left out of Panoram's screen pictures (what's behind it is put back)".into());
                    }
                }
                Err(e) => notes.push(format!("couldn't take a screen picture: {e}")),
            }
        }
        win.close();
        crate::bar_window::pump(0.3);
        let fail = |e: String, notes: &[String]| format!("{}\n{e}", notes.join("\n"));
        result.map_err(|e| fail(e, &notes))?;
        // The real loop: a status line opens the bar, as when Pano starts on a request.
        let captions = Arc::new(Captions::default());
        let overlay = Overlay::show(VoiceMeter::new(), captions.clone());
        crate::bar_window::pump(0.5);
        captions.set("Opening Chrome".into());
        wake();
        crate::bar_window::pump(1.5);
        let seen = crate::bar_window::shown_now();
        overlay.hide();
        crate::bar_window::pump(0.3);
        match seen {
            Some(at) => notes.push(format!("Panoram's own bar loop showed \"Opening Chrome\" at {at}")),
            None => return Err(fail("Panoram's own bar loop didn't show the bar for a status line".into(), &notes)),
        }
        Ok(notes.join("\n"))
    }

    fn run(voice: &VoiceMeter, captions: &Captions, closed: &AtomicBool) {
        let mut win = match Window::open() {
            Ok(w) => w,
            Err(e) => {
                crate::logs::append("overlay", &format!("no window for the bar: {e}"));
                return;
            }
        };
        let dpi = win.scale();
        let mut area = win.area();
        let mut bar = Bar::new(dpi, area);
        if let Ok(s) = std::fs::read_to_string(spot_path()) {
            bar.restore_spot(&s);
        }
        bar.reduce = win.reduce_motion();
        let (max_w, max_h) = Bar::max_frame(dpi, area);
        let (grab_w, grab_h) = Bar::max_backdrop(dpi, area);
        // What's behind the bar, for its frosted background. It stays in this buffer: it's never
        // saved or sent anywhere.
        let mut behind: Vec<u8> = Vec::new();
        let mut next_grab = Instant::now();
        let mut grabs_logged = 0;
        let mut frame: Vec<u8> = Vec::new();
        let mut last = Instant::now();
        let mut on_screen = false;
        let mut drawn: Option<(i32, i32, i32, i32)> = None;
        let mut was_down = false;
        let mut game_held = false;
        let mut hot = false;
        let mut taking: Option<(i32, i32, i32, i32)> = None;
        let mut raise_at: Vec<Instant> = Vec::new();

        while !closed.load(Ordering::SeqCst) {
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f32().min(0.1);
            last = now;
            let busy = captions.is_busy();

            // The pointer, and the left button pressed or let go on the bar.
            let (mx, my, down) = win.pointer();
            // A game in the bubble takes the mouse on it (owner, Dec 23: games take mouse and
            // touch); elsewhere a press drags the bubble as before.
            if down && !was_down && hot && bar.game_press(mx, my) {
                game_held = true;
            } else if down && !was_down && hot {
                bar.press(mx, my);
            }
            if game_held {
                bar.game_pointer(if down { crate::games::Ev::Move } else { crate::games::Ev::Up }, mx, my);
                game_held = down;
            }
            was_down = down;
            if bar.dragging() {
                bar.drag_to(mx, my);
            }
            if !down && bar.dragging() && bar.release() {
                if let Some(url) = bar.take_link() {
                    crate::connect::open_page(url);
                }
            }
            if let Some(cmd) = captions.take_command() {
                bar.apply(cmd);
                if cmd != crate::ui_state::BarCommand::Clear {
                    bar.placed();
                }
            }
            match super::take_uncover() {
                Some(super::Uncover::Off(r)) => {
                    bar.uncover(r.map(|v| v as f32), bar.hit(mx, my));
                }
                Some(super::Uncover::To(top, col)) => {
                    bar.uncover_to(top, col, bar.hit(mx, my));
                }
                None => {}
            }
            if let Some((hold, first)) = super::take_intro() {
                bar.intro(hold, first);
            }
            let was_shown = bar.shown();
            bar.set_usage(crate::orb::usage_left());
            bar.set_signals(crate::orb::read());
            bar.leaving = super::LEAVING.load(std::sync::atomic::Ordering::SeqCst);
            bar.step(dt, voice.read(), busy, &captions.get_full());
            if bar.shown() && !was_shown {
                // Opening: the screen or the motion setting may have changed while hidden.
                let a = win.area();
                if (a.l, a.t, a.r, a.b) != (area.l, area.t, area.r, area.b) {
                    area = a;
                    bar.set_area(a);
                }
                bar.reduce = win.reduce_motion();
            }
            super::publish(&bar);
            if bar.take_spot_changed() {
                let _ = std::fs::write(spot_path(), bar.saved_spot());
            }
            // Over the bar and Panoram isn't acting: take clicks there and hold what's shown.
            let over = bar.hit(mx, my);
            bar.set_hover(over && !busy);
            hot = bar.dragging() || (over && !busy);
            // Where the window takes the mouse. A window that learns where the pointer is only
            // while it's over the window (Linux) takes it over the whole bar whenever Panoram
            // isn't acting; the others only once the pointer is there, as on Windows.
            let take = match win.mouse() {
                Mouse::WhenOver if hot => bar.frame_rect(),
                Mouse::OverBar if bar.dragging() || (!busy && bar.clickable()) => {
                    let (x, y, w, h) = bar.outline();
                    Some((x.floor() as i32, y.floor() as i32, w.ceil() as i32, h.ceil() as i32))
                }
                _ => None,
            };
            if take != taking {
                win.take_mouse(take, hot);
                taking = take;
            }
            if win.front_changed() {
                raise_at = RAISE_AFTER.iter().map(|d| now + *d).collect();
            }

            // The frosted background: read what's behind the bar now and then while it's up, and
            // redraw only if it changed. A window that can't leave itself out of the read (X11)
            // reads once, just before it shows, around where the bar can grow.
            let rect = bar.frame_rect();
            if bar.shown() && now >= next_grab {
                next_grab = now + super::BLUR_EVERY;
                let region = if win.reads_behind_itself() {
                    bar.backdrop_region()
                } else if !on_screen {
                    // Centred on the bar, as much as fits in the work area.
                    rect.map(|(x, y, w, h)| {
                        let (gw, gh) = ((grab_w as f32).min(area.r - area.l), (grab_h as f32).min(area.b - area.t));
                        let gx = (x as f32 + w as f32 / 2.0 - gw / 2.0).clamp(area.l, area.r - gw);
                        let gy = (y as f32 + h as f32 / 2.0 - gh / 2.0).clamp(area.t, area.b - gh);
                        (gx as i32, gy as i32, gw as i32, gh as i32)
                    })
                } else {
                    None
                };
                if let Some((gx, gy, gw, gh)) = region {
                    let (gw, gh) = ((gw.max(1) as usize).min(grab_w), (gh.max(1) as usize).min(grab_h));
                    let read_at = Instant::now();
                    if let Some(stride) = win.read_behind(gx, gy, gw, gh, &mut behind) {
                        if grabs_logged < 3 {
                            grabs_logged += 1;
                            crate::logs::append("overlay", &format!("read {gw}x{gh} behind the bar in {:.2} ms", read_at.elapsed().as_secs_f64() * 1000.0));
                        }
                        if bar.set_backdrop(&behind, stride, gx, gy, gw, gh) {
                            drawn = None;
                        }
                    }
                }
            }
            let animating = bar.animating();
            match rect {
                Some(rect) => {
                    if raise_at.first().is_some_and(|t| *t <= now) {
                        raise_at.remove(0);
                        win.raise();
                    }
                    // Draw only when something changed.
                    if animating || drawn != Some(rect) || !on_screen {
                        let (fx, fy) = (rect.0, rect.1);
                        let fw = (rect.2.max(1) as usize).min(max_w);
                        let fh = (rect.3.max(1) as usize).min(max_h);
                        frame.clear();
                        frame.resize(fw * fh * 4, 0);
                        bar.render(&mut frame, fw, fh, fx as f32, fy as f32);
                        win.show(&frame, fw, fh, fx, fy);
                        on_screen = true;
                        drawn = Some(rect);
                    }
                }
                None => {
                    if on_screen {
                        win.hide();
                        // A game's sounds stop with the bubble.
                        crate::game_host::hidden();
                        on_screen = false;
                        drawn = None;
                    }
                }
            }

            // Sleep until the next frame, the next check, or a change.
            let wait = if animating || hot {
                (if hot { FRAME } else { bar.frame_gap(FRAME) }).saturating_sub(now.elapsed())
            } else if on_screen {
                let due = bar
                    .next_deadline()
                    .and_then(|s| Duration::try_from_secs_f32(s).ok())
                    .map_or(REST_POLL, |d| d.min(REST_POLL));
                due.max(Duration::from_millis(1))
            } else {
                let next = raise_at.iter().min().map(|t| t.saturating_duration_since(now));
                next.unwrap_or(Duration::from_secs(3600))
            };
            if !wait.is_zero() {
                sleep(wait);
            }
        }
        win.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = Area { l: 0.0, t: 0.0, r: 1920.0, b: 1032.0 };
    const QUIET: Reading = Reading { level: 0.0, pitch: 0.4, active: false };
    const TALK: Reading = Reading { level: 0.6, pitch: 0.5, active: true };
    const DT: f32 = 1.0 / 60.0;

    fn shown(id: u64, text: &str, message: bool, tone: Tone) -> Shown {
        Shown { id, text: text.into(), message, tone, ..Default::default() }
    }

    fn run(bar: &mut Bar, secs: f32, voice: Reading, busy: bool, latest: &Shown) {
        for _ in 0..(secs / DT) as usize {
            bar.step(DT, voice, busy, latest);
        }
    }

    /// What shows is what Pano says (spoken.rs): a reply comes up as it's heard, sentence by
    /// sentence; a status line goes under it instead of replacing it, and takes over once it's
    /// said; a newer reply waits until it's heard; a cut leaves only what was heard; a reply
    /// replaced before a word of it is heard never shows; a message that isn't said comes up at
    /// once. One test, as the speakers' clock in tests is shared.
    #[test]
    fn the_screen_follows_the_voice() {
        use crate::spoken;
        let mut bar = Bar::new(1.0, AREA);
        bar.voice_live = Some(true);
        // Words of the message showing (not the status line under it).
        let words = |bar: &Bar| bar.content.as_ref().map_or(0, |c| c.word_alpha(bar.t + 1.0).iter().take(c.message_words()).filter(|&&a| a >= 1.0).count());
        let text = |bar: &Bar| bar.content.as_ref().map(|c| c.text.clone()).unwrap_or_default();
        spoken::set_test_position(0);

        // A reply of two sentences: nothing until the voice takes it up and its first sound plays.
        let a = shown(900_001, "It's sunny today. Tomorrow brings rain.", true, Tone::Normal);
        spoken::queued(a.id);
        run(&mut bar, 0.3, QUIET, false, &a);
        assert!(bar.content.is_none(), "nothing before the voice takes it up");
        spoken::taken(a.id, 6);
        spoken::played(a.id, 3, 100, 1000);
        spoken::played(a.id, 3, 1000, 2000);
        run(&mut bar, 0.2, QUIET, false, &a);
        assert!(bar.content.is_none(), "nothing before its first sound");
        spoken::set_test_position(500);
        run(&mut bar, 0.2, QUIET, false, &a);
        assert_eq!(words(&bar), 3, "the first sentence as it's heard");

        // A status line while it's said goes under it.
        let s = shown(900_002, "Searching the web", false, Tone::Normal);
        run(&mut bar, 0.2, QUIET, true, &s);
        let c = bar.content.as_ref().unwrap();
        assert!(c.kind == Kind::Message && c.under.as_deref() == Some("Searching the web"));
        assert_eq!(text(&bar), a.text);
        spoken::set_test_position(1500);
        run(&mut bar, 0.1, QUIET, true, &s);
        assert_eq!(words(&bar), 6, "the second sentence as it starts");
        // Said: the status line takes over while Panoram is still busy.
        spoken::set_test_position(2000);
        spoken::ended(a.id, false);
        run(&mut bar, 0.1, QUIET, true, &s);
        assert!(bar.content.as_ref().is_some_and(|c| c.kind == Kind::Steps));

        // The next reply comes up with its first sound, not before.
        let b = shown(900_003, "Found it. Opening the page.", true, Tone::Normal);
        spoken::queued(b.id);
        spoken::taken(b.id, 5);
        spoken::played(b.id, 2, 3000, 3400);
        spoken::played(b.id, 3, 3400, 4200);
        run(&mut bar, 0.2, QUIET, true, &b);
        assert!(bar.content.as_ref().is_some_and(|c| c.kind == Kind::Steps), "waits for its sound");
        spoken::set_test_position(3100);
        run(&mut bar, 0.2, QUIET, true, &b);
        assert_eq!(text(&bar), b.text);
        assert_eq!(words(&bar), 2);

        // One sent after it waits behind it.
        let c = shown(900_004, "Here's the next thing.", true, Tone::Normal);
        spoken::queued(c.id);
        run(&mut bar, 0.3, QUIET, true, &c);
        assert_eq!(text(&bar), b.text, "the newer reply waits until it's said");

        // Talked over a little into "Opening the page.": only what was heard stays.
        spoken::set_test_position(3500);
        spoken::ended(b.id, true);
        run(&mut bar, 0.1, QUIET, false, &c);
        assert_eq!(text(&bar), "Found it. Opening\u{2026}");
        assert_eq!(words(&bar), 3);

        // Replaced before a word was heard: never shown.
        spoken::replaced(c.id);
        run(&mut bar, 0.1, QUIET, false, &c);
        assert!(bar.next.is_none());
        assert_eq!(text(&bar), "Found it. Opening\u{2026}");

        // A message that isn't said: up once it's had time to be linked.
        let d = shown(900_005, "Voice replies off", true, Tone::Normal);
        run(&mut bar, 0.2, QUIET, false, &d);
        assert_eq!(text(&bar), d.text);
        assert_eq!(words(&bar), 3);
    }

    /// Under half of the usage left: the ring springs in and the orb shrinks; above half,
    /// nothing extra. Its colour goes green, orange, red, bright all the way.
    #[test]
    fn usage_ring_shows_under_half() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.set_usage(Some(0.8));
        run(&mut bar, 1.0, TALK, false, &none);
        assert!(bar.orb.ring.p.abs() < 0.01, "no ring above half");
        bar.set_usage(Some(0.2));
        run(&mut bar, 2.0, TALK, false, &none);
        assert!((bar.orb.ring.p - 1.0).abs() < 0.01 && (bar.orb.ring_f.p - 0.2).abs() < 0.01);
        bar.set_usage(None);
        run(&mut bar, 2.0, TALK, false, &none);
        assert!(bar.orb.ring.p.abs() < 0.01, "no ring when usage isn't counted");

        use crate::orb::{oklch, usage_colour};

        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1.5);
        assert!(close(usage_colour(0.5), tone("plus")[1]), "{:?}", usage_colour(0.5));
        assert!(close(usage_colour(0.25), tone("warning")[1]), "{:?}", usage_colour(0.25));
        assert!(close(usage_colour(0.0), tone("stop")[1]), "{:?}", usage_colour(0.0));
        // Between orange and green it stays bright: no muddy brown, as a plain RGB mix gives.
        let mid = usage_colour(0.375);
        let plain = mix(tone("warning")[1], tone("plus")[1], 0.5);
        assert!(oklch(mid)[1] > oklch(plain)[1] + 0.02, "{mid:?}");
    }

    /// Panoram's start: big in the middle while the intro plays, then to its spot and its usual
    /// size on the spring, with no jump on any frame, then closed as usual.
    #[test]
    fn intro_holds_in_the_middle_then_glides_to_its_spot() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(3.0, true);
        run(&mut bar, 2.5, QUIET, false, &none);
        let (x, y, w, h) = bar.frame_rect().unwrap();
        let (cx, cy) = (x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
        assert!((cx - 960.0).abs() < 2.0 && (cy - 516.0).abs() < 2.0, "held in the middle: {cx}, {cy}");
        assert!(w as f32 > CIRCLE * (INTRO_ZOOM - 0.2), "big: {w}");
        // Leaving: every frame moves a little, never a jump.
        let mut last = (cx, cy, w as f32);
        let mut biggest = 0f32;
        for _ in 0..(2.0 / DT) as usize {
            bar.step(DT, QUIET, false, &none);
            let Some((x, y, w, h)) = bar.frame_rect() else { break };
            let now = (x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0, w as f32);
            biggest = biggest.max((now.0 - last.0).hypot(now.1 - last.1)).max((now.2 - last.2).abs());
            last = now;
            if bar.intro_until.is_none() {
                break;
            }
        }
        assert!(bar.intro_until.is_none(), "settled");
        assert!(biggest < 60.0, "no frame jumps: the biggest step was {biggest} px");
        assert!((bar.zoom.p - 1.0).abs() < 1e-6);
        // At its spot (top middle) at its usual size, then it closes as usual.
        let (_, y, w, _) = bar.frame_rect().unwrap();
        assert!(y < 60 && (w as f32) < CIRCLE * 1.3, "at its spot: y {y}, w {w}");
        run(&mut bar, 2.0, QUIET, false, &none);
        assert!(!bar.shown());
    }

    /// The first intro counts as played only once it reaches its end: one cut off partway (by
    /// quitting or going to sleep) plays again in full the next time Panoram opens.
    #[test]
    fn first_intro_counts_only_at_its_end() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(3.0, true);
        run(&mut bar, 2.0, QUIET, false, &none);
        assert!(bar.intro_first, "still playing: not played yet");
        let mut n = 0;
        while bar.intro_until.is_some() && n < (4.0 / DT) as usize {
            bar.step(DT, QUIET, false, &none);
            n += 1;
        }
        assert!(bar.intro_until.is_none() && !bar.intro_first, "played to its end");
        // A later opening isn't the first.
        bar.intro(0.0, false);
        assert!(!bar.intro_first);
    }

    /// The very first start: the orb alone while held, then its dark circle grows in on the way,
    /// smoothly, and is full just as the bar first reaches its spot. Later starts have it all along.
    #[test]
    fn first_start_grows_the_dark_circle_on_the_way() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(1.0, true);
        run(&mut bar, 0.9, QUIET, false, &none);
        assert_eq!(bar.hole, 0.0, "only the orb while held");
        // No dark fill: inside the circle, away from the orb, far less is drawn than with it.
        let (x0, y0, w, h) = bar.frame_rect().unwrap();
        let alpha_near_rim = |bar: &Bar| {
            let mut buf = vec![0u8; w as usize * h as usize * 4];
            bar.render(&mut buf, w as usize, h as usize, x0 as f32, y0 as f32);
            let (i, j) = (w as usize / 2 + (bar.w.p * bar.scale() * 0.45) as usize, h as usize / 2);
            buf[(j * w as usize + i) * 4 + 3]
        };
        let without = alpha_near_rim(&bar);
        bar.hole = 1.0;
        let with = alpha_near_rim(&bar);
        bar.hole = 0.0;
        assert!(with > 200 && without < 60, "no dark circle while held: {without} without, {with} with");
        save(&bar, "intro-held");
        let start_y = bar.y.p;
        let goal_y = bar.dock().ay;
        let (mut last, mut biggest, mut arrived_at) = (0f32, 0f32, None);
        let mut n = 0;
        while bar.intro_until.is_some() && n < (3.0 / DT) as usize {
            bar.step(DT, QUIET, false, &none);
            biggest = biggest.max(bar.hole - last);
            assert!(bar.hole >= last, "never shrinks back");
            last = bar.hole;
            let travelled = (start_y - bar.y.p) / (start_y - goal_y);
            if arrived_at.is_none() && travelled >= 1.0 {
                println!("arrived on frame {n}");
                arrived_at = Some(bar.hole);
            }
            // Frames counted from leaving the middle.
            if bar.intro_until.is_some_and(|until| bar.t < until) {
                assert_eq!(bar.hole, 0.0, "only the orb while held");
                continue;
            }
            save(&bar, &format!("intro-{n:03}"));
            n += 1;
        }
        assert_eq!(arrived_at, Some(1.0), "full just as it reaches its spot");
        // The glide takes about a dozen frames; the circle's growth eases along it, no jump.
        assert!(biggest < 0.2, "grows smoothly: the biggest step was {biggest}");
        assert_eq!(bar.hole, 1.0);
        // Later starts: the circle is there all along.
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(0.0, false);
        bar.step(DT, QUIET, false, &none);
        assert_eq!(bar.hole, 1.0);
    }

    /// Cost, for the speed rule: a big first-start frame with the circle growing in, against the
    /// same frame with the circle full (as it was drawn before).
    #[test]
    fn first_start_frame_cost() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(0.0, true);
        run(&mut bar, 0.12, QUIET, false, &none);
        assert!(bar.hole > 0.0 && bar.hole < 1.0, "{}", bar.hole);
        let (x0, y0, w, h) = bar.frame_rect().unwrap();
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let mut time = |bar: &Bar| {
            let t0 = std::time::Instant::now();
            for _ in 0..50 {
                buf.fill(0);
                bar.render(&mut buf, w as usize, h as usize, x0 as f32, y0 as f32);
            }
            t0.elapsed().as_secs_f64() * 20.0
        };
        let growing = time(&bar);
        let hole = bar.hole;
        bar.hole = 1.0;
        let full = time(&bar);
        println!("first-start frame {w}x{h}: {growing:.2} ms growing (hole {hole:.2}), {full:.2} ms full");
    }

    /// Something to say during the start waits: the big bar never shows text.
    #[test]
    fn no_text_while_big() {
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(1.0, true);
        let msg = shown(1, "Hi, I'm Pano.", true, Tone::Normal);
        let mut widest_while_big = 0f32;
        for _ in 0..(3.0 / DT) as usize {
            bar.step(DT, QUIET, false, &msg);
            if bar.zoom.p > 1.02 {
                widest_while_big = widest_while_big.max(bar.w.p);
            }
        }
        assert!(widest_while_big < CIRCLE + 1.0, "stayed a circle while big: {widest_while_big}");
        assert!(bar.w.p > CIRCLE * 2.0, "then showed the message");
    }

    /// Every later start: no wait in the middle, straight to its spot.
    #[test]
    fn later_starts_leave_the_middle_at_once() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(0.0, false);
        run(&mut bar, 0.5, QUIET, false, &none);
        let (_, y, _, _) = bar.frame_rect().unwrap();
        assert!(y < 400, "already on its way up: y {y}");
    }

    /// Renders the whole work area to a PNG over a light page, when PANORAM_BAR_DIR is set.
    fn save(bar: &Bar, name: &str) {
        let Ok(dir) = std::env::var("PANORAM_BAR_DIR") else { return };
        let Some((x0, y0, w, h)) = bar.frame_rect() else { return };
        let (w, h) = (w as usize, h as usize);
        let mut buf = vec![0u8; w * h * 4];
        bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
        let (cw, ch) = (AREA.r as u32 / 2, 400u32);
        let mut img = image::RgbImage::from_pixel(cw, ch, image::Rgb([236, 240, 245]));
        // Crop around the bar, kept on screen.
        let ox = (x0 + w as i32 / 2 - cw as i32 / 2).clamp(0, AREA.r as i32 - cw as i32);
        let oy = (y0 + h as i32 / 2 - ch as i32 / 2).clamp(0, AREA.b as i32 - ch as i32);
        for j in 0..h {
            for i in 0..w {
                let (sx, sy) = (x0 + i as i32 - ox, y0 + j as i32 - oy);
                if sx < 0 || sy < 0 || sx >= cw as i32 || sy >= ch as i32 {
                    continue;
                }
                let k = (j * w + i) * 4;
                let a = buf[k + 3] as f32 / 255.0;
                let px = img.get_pixel_mut(sx as u32, sy as u32);
                for (c, s) in [(0, 2), (1, 1), (2, 0)] {
                    px.0[c] = (buf[k + s] as f32 + px.0[c] as f32 * (1.0 - a)).min(255.0) as u8;
                }
            }
        }
        img.save(format!("{dir}/bar-{name}.png")).unwrap();
    }

    #[test]
    fn opens_listens_replies_and_closes() {
        let mut bar = Bar::new(1.5, AREA);
        let none = Shown::default();
        assert!(!bar.shown(), "hidden until used");
        // Speaking opens it: a circle first, which grows in, then the pill with "Listening".
        bar.step(DT, TALK, false, &none);
        assert!(bar.shown());
        assert!(bar.scale() < 0.2, "the circle grows in from nothing");
        run(&mut bar, 0.2, TALK, false, &none);
        assert!((bar.w.p - CIRCLE * 1.5).abs() < 1.0, "still the circle while it grows in");
        run(&mut bar, 1.0, TALK, false, &none);
        save(&bar, "1-listening");
        assert!(bar.w.p > CIRCLE * 1.5 + 50.0, "widened for \"Listening\"");
        // Docked: centred at the top, one padding down.
        let cx = bar.x.p + bar.w.p / 2.0;
        assert!((cx - 960.0).abs() < 2.0 && (bar.y.p - EDGE * 1.5).abs() < 1.0, "docked top middle: {cx} {}", bar.y.p);

        // Steps while working: the newest bright, older ones dimmed.
        let mut id = 0;
        for s in ["Opening Chrome", "Searching \u{2018}Hugging Face owner\u{2019}", "Reading the result"] {
            id += 1;
            run(&mut bar, 0.5, QUIET, true, &shown(id, s, false, Tone::Normal));
        }
        run(&mut bar, 1.0, QUIET, true, &shown(id, "Reading the result", false, Tone::Normal));
        save(&bar, "2-steps");
        assert_eq!(bar.steps.len(), 3);
        run(&mut bar, 0.5, QUIET, true, &shown(id + 1, "Thinking\u{2026}", false, Tone::Normal));
        assert_eq!(bar.steps.last().map(String::as_str), Some("Thinking"), "no trailing dots");
        id += 1;
        assert!(bar.h.p > CIRCLE * 1.5 * 1.5, "taller for three steps");

        // A reply: words fade in first to last, and its reading time starts after the last.
        id += 1;
        let reply = shown(id, "Hugging Face is a privately held company. Cl\u{e9}ment Delangue, Julien Chaumond and Thomas Wolf founded it in 2016.", true, Tone::Normal);
        bar.step(DT, QUIET, false, &reply);
        run(&mut bar, 0.25, QUIET, false, &reply);
        save(&bar, "3-reply-revealing");
        run(&mut bar, 1.5, QUIET, false, &reply);
        save(&bar, "4-reply");
        let c = bar.content.as_ref().unwrap();
        let words = c.block.words as f32;
        assert!((c.until - c.revealed_at - (MESSAGE_HOLD + words * MESSAGE_PER_WORD)).abs() < 0.01);
        assert!(bar.w.p <= (CONTENT_X + PAD + MAX_TEXT_W + 4.0) * 1.5, "no wider than the longest line");

        // After its reading time it closes: back to the circle without going below it, then gone.
        let mut smallest = f32::MAX;
        let mut steps = 0;
        while bar.shown() && steps < 60 * 30 {
            bar.step(DT, QUIET, false, &reply);
            smallest = smallest.min(bar.w.p).min(bar.h.p);
            steps += 1;
        }
        assert!(!bar.shown(), "closed after the reading time");
        assert!(smallest >= CIRCLE * 1.5 - 0.01, "went below the circle: {smallest}");
    }

    #[test]
    fn colours_follow_the_tone() {
        let mut bar = Bar::new(1.0, AREA);
        let warn = shown(1, "I didn't catch that. Could you say it again?", true, Tone::Warning);
        run(&mut bar, 1.5, QUIET, false, &warn);
        save(&bar, "5-warning");
        assert!((bar.colors[1][0] - tone("warning")[1][0]).abs() < 2.0, "orange for a warning");
        let ask = shown(2, "Delete 3 files from Downloads? Say yes or no.", true, Tone::Confirm);
        run(&mut bar, 1.5, QUIET, false, &ask);
        save(&bar, "6-confirm");
        assert!((bar.colors[1][1] - tone("stop")[1][1]).abs() < 2.0, "red to confirm");
        // A question stays up until answered, well past a normal reading time.
        run(&mut bar, 30.0, QUIET, false, &ask);
        assert!(bar.shown() && bar.content.is_some(), "the question should still be up");
        let ok = shown(3, "Deleted.", true, Tone::Normal);
        run(&mut bar, 1.5, QUIET, false, &ok);
        assert!((bar.colors[1][2] - tone("pro")[1][2]).abs() < 2.0, "blue again");
    }

    #[test]
    fn a_status_line_doesnt_lose_a_question() {
        let mut bar = Bar::new(1.0, AREA);
        run(&mut bar, 1.0, QUIET, false, &shown(1, "Chrome is open. Which profile should I use?", true, Tone::Confirm));
        // Someone speaks: "Thinking…", then it wasn't for Panoram and the status clears.
        run(&mut bar, 0.5, QUIET, true, &shown(2, "Thinking\u{2026}", false, Tone::Normal));
        assert_eq!(bar.content.as_ref().unwrap().kind, Kind::Steps);
        run(&mut bar, 0.5, QUIET, false, &shown(3, "", false, Tone::Normal));
        assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message), "the reply should come back");
        // "Pano, clear" takes everything down.
        bar.apply(BarCommand::Clear);
        run(&mut bar, 3.0, QUIET, false, &shown(4, "", true, Tone::Normal));
        assert!(!bar.shown(), "cleared and closed");
    }

    #[test]
    fn a_noise_doesnt_take_down_a_reply_as_it_arrives() {
        let mut bar = Bar::new(1.0, AREA);
        let done = shown(1, &crate::agreement::confirmed_line(), true, Tone::Success);
        run(&mut bar, 0.2, QUIET, false, &done);
        // A sound the moment it arrives (the agreement's "Thank you." noise, Dec 21, 2026).
        run(&mut bar, 0.3, TALK, false, &done);
        assert!(bar.content.is_some(), "the confirmed line went before it was seen");
        run(&mut bar, 1.0, QUIET, false, &done);
        assert!(bar.colors[1][1] > bar.colors[1][0] && bar.colors[1][1] > bar.colors[1][2], "the orb turned green");
    }

    #[test]
    fn a_new_question_takes_the_old_answer_down() {
        let mut bar = Bar::new(1.0, AREA);
        run(&mut bar, 1.0, QUIET, false, &shown(1, "Hugging Face is a privately held company.", true, Tone::Normal));
        assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message));
        // Asking again: the old answer stays (no shrinking to the orb) until "Thinking" replaces it.
        run(&mut bar, 0.8, TALK, false, &shown(1, "Hugging Face is a privately held company.", true, Tone::Normal));
        assert!(bar.content.is_some(), "the answer went while talking, so the bubble shrank");
        run(&mut bar, 0.5, QUIET, true, &shown(2, "Thinking\u{2026}", false, Tone::Normal));
        run(&mut bar, 0.5, QUIET, true, &shown(3, "", false, Tone::Normal));
        assert!(bar.content.as_ref().map_or(true, |c| c.kind != Kind::Message), "the old answer came back");
        // A question waiting for an answer stays up while you answer it.
        run(&mut bar, 1.0, QUIET, false, &shown(4, "Delete it?", true, Tone::Confirm));
        run(&mut bar, 0.5, TALK, false, &shown(4, "Delete it?", true, Tone::Confirm));
        assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message), "the question went while answering");
    }

    #[test]
    fn stays_up_while_busy() {
        let mut bar = Bar::new(1.0, AREA);
        run(&mut bar, 1.0, TALK, false, &Shown::default());
        run(&mut bar, 10.0, QUIET, true, &shown(1, "Thinking\u{2026}", false, Tone::Normal));
        assert!(bar.shown() && !bar.closing, "closed while Panoram was busy");
        assert!(bar.content.is_some(), "the status line faded while busy");
        assert!(bar.animating(), "the busy breath keeps it moving");
        run(&mut bar, 6.0, QUIET, false, &shown(1, "Thinking\u{2026}", false, Tone::Normal));
        assert!(!bar.shown(), "should close once idle");
        assert!(!bar.animating(), "nothing to draw while hidden");
    }

    #[test]
    fn rests_without_redrawing() {
        let mut bar = Bar::new(1.0, AREA);
        let m = shown(1, "Added 16 rows to Sales tracker", true, Tone::Normal);
        run(&mut bar, 3.0, QUIET, false, &m);
        assert!(bar.shown());
        assert!(!bar.animating(), "a still message shouldn't redraw");
    }

    /// Quitting: the bar goes back to the circle and shrinks away, even with a pinned question or
    /// the pointer on it, and nothing opens it again.
    #[test]
    fn quitting_closes_it_with_its_animation() {
        let mut bar = Bar::new(1.0, AREA);
        let m = shown(1, "Delete 3 files?", true, Tone::Confirm);
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!(bar.shown());
        bar.hovered = true;
        bar.leaving = true;
        run(&mut bar, 0.05, QUIET, false, &m);
        assert!(bar.shown() && bar.closing, "it closes, not vanishes");
        run(&mut bar, 2.0, TALK, true, &m);
        assert!(!bar.shown(), "gone after its animation");
    }

    /// Shrinking from a bubble back to the circle: the circle ends up in the bubble's middle, not
    /// in its anchored corner, at every spot.
    #[test]
    fn shrinks_into_its_middle() {
        for (top, col) in [(true, Col::Left), (false, Col::Right), (true, Col::Middle)] {
            let mut bar = Bar::new(1.0, AREA);
            bar.apply(BarCommand::Spot { top, col });
            let m = shown(1, "A longer message that makes the bubble wide and tall enough to notice where it shrinks to.", true, Tone::Normal);
            run(&mut bar, 1.5, QUIET, false, &m);
            let mid = (bar.x.p + bar.w.p / 2.0, bar.y.p + bar.h.p / 2.0);
            assert!(bar.w.p > CIRCLE * 2.0, "a bubble first");
            bar.leaving = true;
            let mut steps = 0;
            while bar.w.p > CIRCLE + 1.0 && steps < 600 {
                bar.step(1.0 / 120.0, QUIET, false, &m);
                steps += 1;
            }
            assert!(bar.shown(), "caught while it's the circle");
            let now = (bar.x.p + bar.w.p / 2.0, bar.y.p + bar.h.p / 2.0);
            assert!((now.0 - mid.0).abs() < 4.0 && (now.1 - mid.1).abs() < 4.0, "{top} {col:?}: {now:?} vs {mid:?}");
        }
    }

    /// "Move out of the way": the spot that covers least of the window in front, clear of the
    /// pointer, and somewhere new. With nothing to go by, the old nudge.
    #[test]
    fn moves_off_what_matters_unless_the_user_has_it() {
        let mut bar = Bar::new(1.0, AREA);
        let m = shown(1, "Sign in, and if it shows this code, press Approve.", true, Tone::Normal);
        run(&mut bar, 1.5, QUIET, false, &m);
        let here = |b: &Bar| [b.x.p, b.y.p, b.x.p + b.w.p, b.y.p + b.h.p];
        let covered = here(&bar);
        // Something it doesn't cover: it stays.
        assert!(!bar.uncover([0.0, 900.0, 50.0, 950.0], false));
        // The pointer on it, or held: it stays.
        assert!(!bar.uncover(covered, true));
        assert!(bar.press(covered[0] + 20.0, covered[1] + 10.0));
        assert!(!bar.uncover(covered, false), "held");
        bar.release();
        // Just put there by the user: it stays.
        bar.placed();
        assert!(!bar.uncover(covered, false), "just placed");
        bar.placed_at = Some(bar.t - PLACED_HOLD - 0.5);
        // Later: it moves, to a spot clear of what it covered.
        assert!(bar.uncover(covered, false));
        run(&mut bar, 1.5, QUIET, false, &m);
        let now = here(&bar);
        let clear = now[2] <= covered[0] || now[0] >= covered[2] || now[3] <= covered[1] || now[1] >= covered[3];
        assert!(clear, "still over it: {now:?} vs {covered:?}");
        // The user puts it back over the same thing: it's left there.
        let (gx, gy) = (now[0] + 20.0, now[1] + 10.0);
        assert!(bar.press(gx, gy));
        bar.drag_to(covered[0] + 20.0, covered[1] + 10.0);
        bar.release();
        run(&mut bar, 1.5, QUIET, false, &m);
        let back = here(&bar);
        assert!(back[0] < covered[2] && covered[0] < back[2] && back[1] < covered[3] && covered[1] < back[3], "dragged back: {back:?}");
        // Long after the drop, still left there.
        bar.uncovered = bar.uncovered.map(|(at, r)| (at - 60.0, r));
        bar.placed_at = bar.placed_at.map(|p| p - 30.0);
        assert!(!bar.uncover(covered, false), "put back on purpose");
        // Something else it covers later still moves it.
        bar.uncovered = None;
        assert!(bar.uncover(here(&bar), false));
    }

    #[test]
    fn moves_out_of_the_way_of_the_window_and_pointer() {
        let mut bar = Bar::new(1.0, AREA);
        let m = shown(1, "Delete it?", true, Tone::Confirm);
        run(&mut bar, 1.5, QUIET, false, &m);
        // A window over the left two-thirds, the pointer in it: the right side, and not the
        // top middle, where the bar is now.
        bar.apply(BarCommand::Away { avoid: Some([0, 0, 1200, 1032]), pointer: Some((300, 200)) });
        run(&mut bar, 1.5, QUIET, false, &m);
        assert_eq!(bar.anchor.grow, Grow::Left, "to the right side");
        assert!(bar.x.p > 1200.0, "clear of the window: {}", bar.x.p);
        // A maximized window: the pointer decides. Bottom right, pointer there: away from it.
        bar.apply(BarCommand::Away { avoid: Some([-8, -8, 1928, 1040]), pointer: Some((1800, 1000)) });
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!(bar.x.p < 960.0 || bar.y.p < 500.0, "away from the pointer: {}, {}", bar.x.p, bar.y.p);
        let (x, y) = (bar.x.p, bar.y.p);
        // Asked again, with the same window: it moves again.
        bar.apply(BarCommand::Away { avoid: Some([-8, -8, 1928, 1040]), pointer: Some((1800, 1000)) });
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!((bar.x.p - x).abs() > 50.0 || (bar.y.p - y).abs() > 50.0, "it stayed put");
        // Nothing known: still moves (toward the side with more room).
        let before = bar.anchor;
        bar.apply(BarCommand::Away { avoid: None, pointer: None });
        assert_ne!(bar.anchor, before);
    }

    #[test]
    fn drags_snaps_docks_and_moves_by_voice() {
        let mut bar = Bar::new(1.0, AREA);
        // A question stays up, so the bar stays open through the test.
        let m = shown(1, "Delete it?", true, Tone::Confirm);
        run(&mut bar, 1.5, QUIET, false, &m);
        // A click without dragging: a click, no move.
        let (x, y) = (bar.x.p + 20.0, bar.y.p + 20.0);
        assert!(bar.press(x, y));
        assert!(bar.release(), "a click opens the chat");
        assert_eq!(bar.anchor, bar.dock());
        // Drag toward the left edge and drop: it snaps 16 px from the edge, growing rightward.
        assert!(bar.press(x, y));
        for i in 0..30 {
            bar.drag_to(x - i as f32 * 30.0, y + i as f32 * 10.0);
            bar.step(DT, QUIET, false, &m);
        }
        assert!(!bar.release());
        run(&mut bar, 1.5, QUIET, false, &m);
        save(&bar, "7-dropped-left");
        assert_eq!(bar.anchor.grow, Grow::Right);
        assert!((bar.x.p - EDGE).abs() < 1.0, "snapped to the left edge: {}", bar.x.p);
        assert!(bar.take_spot_changed());
        // The spot survives a restart.
        let saved = bar.saved_spot();
        let mut again = Bar::new(1.0, AREA);
        again.restore_spot(&saved);
        assert_eq!(again.anchor, bar.anchor);
        // By voice: bottom right, then a little left, then back to the dock.
        bar.apply(BarCommand::Spot { top: false, col: Col::Right });
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!((bar.x.p + bar.w.p - (AREA.r - EDGE)).abs() < 1.0);
        assert!((bar.y.p + bar.h.p - (AREA.b - EDGE)).abs() < 1.0);
        let before = bar.x.p;
        bar.apply(BarCommand::Nudge { dx: -1, dy: 0 });
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!(bar.x.p < before - bar.w.p, "moved one bar-width left");
        bar.apply(BarCommand::Spot { top: true, col: Col::Middle });
        assert_eq!(bar.anchor, bar.dock());
        // Never off screen, wherever it's asked to go.
        for _ in 0..10 {
            bar.apply(BarCommand::Nudge { dx: 1, dy: 1 });
            run(&mut bar, 0.5, QUIET, false, &m);
            assert!(bar.x.p >= -1.0 && bar.x.p + bar.w.p <= AREA.r + 1.0);
            assert!(bar.y.p >= -1.0 && bar.y.p + bar.h.p <= AREA.b + 1.0);
        }
    }

    #[test]
    fn long_replies_wrap_and_fit() {
        let mut bar = Bar::new(1.0, AREA);
        let long = "I've prepared 16 paid orders from the December 14 export for the tracker's Orders table, with names and dates cleaned up and the order number in Notes. ".repeat(12);
        run(&mut bar, 2.0, QUIET, false, &shown(1, &long, true, Tone::Normal));
        let b = &bar.content.as_ref().unwrap().block;
        assert!(b.h as f32 > LINE * 5.0, "wrapped onto many lines");
        assert!(bar.y.p + bar.h.p <= AREA.b, "fits on screen");
        let (mw, mh) = Bar::max_frame(1.0, AREA);
        let (_, _, fw, fh) = bar.frame_rect().unwrap();
        assert!(fw as usize <= mw && fh as usize <= mh, "the window fits its buffer");
    }

    #[test]
    fn the_terms_notice_waits_and_its_links_work() {
        let mut bar = Bar::new(1.0, AREA);
        let notice = Shown {
            id: 1,
            text: crate::agreement::question(),
            message: true,
            tone: Tone::Normal,
            links: crate::agreement::LINKS,
            pinned: true,
            ..Default::default()
        };
        run(&mut bar, 8.0, QUIET, false, &notice);
        save(&bar, "terms-notice");
        let c = bar.content.as_ref().expect("the notice shows");
        assert!(c.pinned && c.until.is_infinite());
        // At rest it has no deadline to wake for (an infinite one crashed the bar's thread).
        assert_eq!(bar.next_deadline(), None);
        // A small screen, not a wall of text.
        assert!(c.block.h as f32 <= LINE * 4.0, "the question should stay short");
        // Both links are marked: "Terms of Use" and "Privacy Policy".
        let marked = c.block.link.iter().filter(|&&l| l > 0).count();
        assert_eq!(marked, 3 + 2, "each link marked where it's named");
        // Still up a minute later, and while you answer.
        run(&mut bar, 60.0, QUIET, false, &notice);
        run(&mut bar, 1.0, TALK, false, &notice);
        assert!(bar.content.as_ref().is_some_and(|c| c.pinned), "the notice went while answering");
        // Clicking a link's word gives its address; clicking plain words gives none.
        let b = &bar.content.as_ref().unwrap().block;
        let mut found = None;
        'find: for y in 0..b.h {
            for x in 0..b.w {
                let n = b.word[y * b.w + x];
                if n > 0 && b.link[n as usize - 1] == 1 {
                    found = Some((x, y));
                    break 'find;
                }
            }
        }
        let (x, y) = found.expect("a pixel of the Terms of Use link");
        let (sx, sy) = (bar.x.p + CONTENT_X + x as f32, bar.y.p + PAD + y as f32);
        assert_eq!(bar.link_at(sx, sy), Some(crate::config::TERMS_URL));
        assert_eq!(bar.link_at(bar.x.p + CONTENT_X + 2.0, bar.y.p + PAD + 10.0), None, "\"Before\" isn't a link");
        // Confirmed: green.
        let done = shown(2, &crate::agreement::confirmed_line(), true, Tone::Success);
        run(&mut bar, 2.0, QUIET, false, &done);
        save(&bar, "terms-confirmed");
        assert!(bar.colors[1][1] > bar.colors[1][0] && bar.colors[1][1] > bar.colors[1][2], "the orb turned green");
    }

    #[test]
    fn frosted_background_follows_whats_behind() {
        let mut bar = Bar::new(1.0, AREA);
        run(&mut bar, 2.0, QUIET, false, &shown(1, "Hi, I'm Pano. I'll help you get things done on your computer, just by asking.", true, Tone::Normal));
        let (gx, gy, gw, gh) = bar.backdrop_region().unwrap();
        let (gw, gh) = (gw as usize, gh as usize);
        // Bright stripes behind the bar, as a busy page might be.
        let mut pic = vec![0u8; gw * gh * 4];
        for y in 0..gh {
            for x in 0..gw {
                let o = (y * gw + x) * 4;
                let band = (x / 40) % 3;
                pic[o..o + 4].copy_from_slice(&[[255, 120, 40, 255], [60, 220, 120, 255], [240, 240, 240, 255]][band]);
            }
        }
        assert!(bar.set_backdrop(&pic, gw * 4, gx, gy, gw, gh), "a first picture redraws");
        assert!(!bar.set_backdrop(&pic, gw * 4, gx, gy, gw, gh), "the same picture again doesn't");
        // Cost, for the speed rule: reading in a picture, and drawing the whole bar over it.
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            bar.set_backdrop(&pic, gw * 4, gx, gy, gw, gh);
        }
        let (_, _, fw, fh) = bar.frame_rect().unwrap();
        let mut buf = vec![0u8; fw as usize * fh as usize * 4];
        let t1 = std::time::Instant::now();
        for _ in 0..20 {
            buf.fill(0);
            let (fx, fy, _, _) = bar.frame_rect().unwrap();
            bar.render(&mut buf, fw as usize, fh as usize, fx as f32, fy as f32);
        }
        println!(
            "blur {gw}x{gh}: {:.2} ms; draw {fw}x{fh}: {:.2} ms",
            (t1 - t0).as_secs_f64() * 50.0,
            t1.elapsed().as_secs_f64() * 50.0
        );
        save(&bar, "frosted");
        // Smooth, not stripes: neighbouring blurred colours differ only a little.
        let bd = bar.backdrop.as_ref().unwrap();
        let (cx, cy) = (bar.x.p + bar.w.p / 2.0, bar.y.p + bar.h.p / 2.0);
        let (a, b) = (bd.at(cx, cy), bd.at(cx + 6.0, cy));
        assert!((0..3).all(|k| (a[k] - b[k]).abs() < 40.0), "blurred: {a:?} vs {b:?}");
        // Hidden: the picture is dropped.
        bar.apply(BarCommand::Clear);
        run(&mut bar, 4.0, QUIET, false, &shown(2, "", true, Tone::Normal));
        assert!(bar.backdrop.is_none());
    }

    #[test]
    fn a_code_is_drawn_in_its_box() {
        let marked = format!("The code is {}.", code("WDJB-MJHT"));
        let plain_block = layout(&[("The code is WDJB-MJHT.", false, 3)], 18.0, 26.0, 900.0, &[]);
        let boxed = layout(&[(marked.as_str(), false, 3)], 18.0, 26.0, 900.0, &[]);
        // Wider for its box and cells, the same words, and the box itself drawn.
        assert!(boxed.w > plain_block.w + 10, "{} vs {}", boxed.w, plain_block.w);
        assert_eq!(boxed.words, plain_block.words);
        let lit = |b: &TextBlock| b.alpha.iter().filter(|a| **a > 0).count();
        assert!(lit(&boxed) > lit(&plain_block));
        assert_eq!(plain(&marked), "The code is WDJB-MJHT.");
        // A big code wider than the words above it: its outline is whole, not cut at the left.
        let alone = code("WDJB-MJHT");
        let b = layout(&[("Hi.", false, 3), (alone.as_str(), false, 3)], 18.0, 26.0, 900.0, &[]);
        let column = |x: usize| (0..b.h).map(|y| b.alpha[y * b.w + x]).max().unwrap_or(0);
        assert_eq!(column(0), 0, "outline cut at the left edge");
        assert!((1..4).any(|x| column(x) > 100), "outline missing at the left");
        if let Ok(path) = std::env::var("PANORAM_CODE_PNG") {
            let (shown, _) = crate::connect::sign_in_page_line("WDJB-MJHT");
            let lines: Vec<(&str, bool, usize)> = shown.lines().map(|l| (l, false, 6)).collect();
            let b = layout(&lines, 2.0 * 15.0, 2.0 * 22.0, 2.0 * 330.0, &[]);
            let img = image::GrayImage::from_fn(b.w as u32, b.h as u32, |x, y| image::Luma([255 - b.alpha[y as usize * b.w + x as usize]]));
            img.save(path).unwrap();
        }
    }

    #[test]
    fn wrapped_lines_are_balanced() {
        let mut bar = Bar::new(1.0, AREA);
        let hello = "Hi, I'm Pano. I'll help you get things done on your computer, just by asking.";
        run(&mut bar, 2.0, QUIET, false, &shown(1, hello, true, Tone::Normal));
        save(&bar, "balanced");
        let b = &bar.content.as_ref().unwrap().block;
        assert_eq!(b.h as f32, LINE * 2.0, "still two rows");
        // Filled greedily the first row is nearly the full width and "asking." sits alone; balanced,
        // the text is only a little over half as wide.
        assert!((b.w as f32) < MAX_TEXT_W * 0.7, "rows should be about even: {} of {}", b.w, MAX_TEXT_W);
        // One line that fits stays as it is.
        let short = layout(&[("Chrome is open.", false, 3)], TEXT_PX, LINE, MAX_TEXT_W, &[]);
        assert_eq!(short.h as f32, LINE);
    }

    #[test]
    fn reduce_motion_fades_instead() {
        let mut bar = Bar::new(1.0, AREA);
        bar.reduce = true;
        bar.step(DT, TALK, false, &Shown::default());
        assert_eq!(bar.scale(), 1.0, "no growing in");
        assert!(bar.fade < 0.5, "fades in instead");
        run(&mut bar, 1.0, QUIET, false, &shown(1, "Hello there, all at once", true, Tone::Normal));
        let c = bar.content.as_ref().unwrap();
        assert!(!c.reveal, "words show at once");
    }
}

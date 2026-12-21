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
//! The drawing ([`Bar`]) is plain Rust into a pixel buffer, the same on every platform; only the
//! window around it is per platform. macOS and Linux get a window in part F of the plan.

use crate::meter::Reading;
use crate::ui_state::{BarCommand, Col, Links, Shown, Tone};

#[cfg(windows)]
pub use imp::Overlay;

/// Something changed that the bar should look at now (speech started, a caption, busy changed, a
/// voice command). The overlay sleeps between changes.
pub fn wake() {
    #[cfg(windows)]
    imp::wake();
}

/// Panoram's start: the bar opens big in the middle of the screen, waits `hold` seconds (the
/// first start's intro sound), then springs to its spot and size like any other move.
pub fn intro(hold: f32) {
    if let Ok(mut i) = INTRO.lock() {
        *i = Some(hold);
    }
    if let Ok(mut e) = INTRO_ENDS.lock() {
        // Held, then about this long on the spring to its spot.
        *e = Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(hold + 0.7));
    }
    wake();
}

static INTRO_ENDS: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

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

static INTRO: std::sync::Mutex<Option<f32>> = std::sync::Mutex::new(None);

#[cfg_attr(not(windows), allow(dead_code))]
fn take_intro() -> Option<f32> {
    INTRO.lock().ok()?.take()
}

#[cfg(not(windows))]
pub struct Overlay;
#[cfg(not(windows))]
impl Overlay {
    pub fn show(
        _voice: std::sync::Arc<crate::meter::VoiceMeter>,
        _captions: std::sync::Arc<crate::ui_state::Captions>,
    ) -> Overlay {
        Overlay
    }
    pub fn hide(&self) {}
}

/// The orb's three colours (highlight, body, rim) for each tone.
const BLUE: [[f32; 3]; 3] = [[112.0, 214.0, 255.0], [18.0, 104.0, 255.0], [196.0, 178.0, 255.0]];
const ORANGE: [[f32; 3]; 3] = [[255.0, 212.0, 140.0], [255.0, 138.0, 36.0], [255.0, 186.0, 150.0]];
const RED: [[f32; 3]; 3] = [[255.0, 160.0, 160.0], [232.0, 44.0, 60.0], [255.0, 126.0, 170.0]];
const GREEN: [[f32; 3]; 3] = [[160.0, 240.0, 190.0], [22.0, 178.0, 96.0], [150.0, 226.0, 220.0]];
const BAR_FILL: [f32; 3] = [11.0, 13.0, 18.0];
/// The legal links' colour: a light blue that reads as a link on the dark bar.
const LINK_COLOUR: [f32; 3] = [143.0, 184.0, 255.0];

/// Sizes at 100% display scaling, in pixels (from the approved mock-up).
/// The closed bar: a circle just holding the orb. Also the bar's height with one line of text.
const CIRCLE: f32 = 56.0;
const ORB_R: f32 = 16.0;
/// The orb's centre, from the bar's left and top edges.
const ORB_C: f32 = 28.0;
/// Where text starts, from the bar's left edge, and the space after it.
const TEXT_X: f32 = 58.0;
const TEXT_RIGHT: f32 = 26.0;
const TEXT_PX: f32 = 20.0;
/// Line spacing, and the space above the first line.
const LINE: f32 = 28.0;
const TEXT_TOP: f32 = 14.0;
/// Longest text line.
const MAX_TEXT_W: f32 = 560.0;
/// The gap between the bar and the screen's edges.
const EDGE_GAP: f32 = 16.0;
/// The frosted background: what's behind the bar, shrunk by BLUR_SCALE, blurred, then darkened
/// toward the bar's colour by BLUR_TINT so white text always reads. BLUR_PAD is the extra area
/// read around the bar (so the blur near its edge has something to draw from), BLUR_EVERY how
/// often it's read while the bar is up.
const BLUR_SCALE: usize = 4;
const BLUR_RADIUS: usize = 6;
const BLUR_TINT: f32 = 0.72;
const BLUR_PAD: f32 = 48.0;
pub(crate) const BLUR_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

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
                *out = if n > 0.0 { [sum[0] / n, sum[1] / n, sum[2] / n] } else { [0.0; 3] };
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
/// Directions the orb's rippling edge is worked out for, each frame.
const ORB_ANGLES: usize = 128;
/// The circle growing in when the bar opens, and shrinking away when it closes, in seconds.
const POP: f32 = 0.3;
/// How big the bar starts in the middle of the screen when Panoram starts.
const INTRO_ZOOM: f32 = 4.0;
/// Words fade in this far apart, each over this long.
const WORD_GAP: f32 = 0.04;
const WORD_FADE: f32 = 0.15;

/// Timing, in seconds. A status line stays up this long after it last changed, or while Panoram
/// is busy. A message stays its reading time (about 150 words a minute) after its last word is in.
const STATUS_HOLD: f32 = 3.0;
const MESSAGE_HOLD: f32 = 3.0;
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

fn font() -> Option<&'static ab_glyph::FontRef<'static>> {
    static FONT: std::sync::OnceLock<Option<ab_glyph::FontRef<'static>>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| ab_glyph::FontRef::try_from_slice(crate::theme::inter_semibold()).ok()).as_ref()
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
    // Rows of (word, x, word index, dimmed).
    let mut rows: Vec<Vec<(String, f32, usize, bool)>> = Vec::new();
    let mut index = 0;
    let mut link_of: Vec<u8> = Vec::new();
    let bare = |w: &str| w.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string();
    for &(text, dim, max_lines) in lines {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        // Which of this line's words are links.
        let mut marks = vec![0u8; words.len()];
        for (li, (label, _)) in links.iter().enumerate() {
            let lw: Vec<&str> = label.split_whitespace().collect();
            if lw.is_empty() || lw.len() > words.len() {
                continue;
            }
            for st in 0..=words.len() - lw.len() {
                if lw.iter().enumerate().all(|(k, l)| bare(words[st + k]) == *l) {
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
    }
    if rows.is_empty() {
        return empty;
    }
    let row_w = |r: &Vec<(String, f32, usize, bool)>| r.last().map_or(0.0, |l| l.1 + width(&l.0));
    let w = (rows.iter().map(row_w).fold(0.0, f32::max).min(max_w).ceil() as usize) + 2;
    let h = (line_h * rows.len() as f32).ceil() as usize;
    let mut alpha = vec![0u8; w * h];
    let mut word = vec![0u16; w * h];
    // Each line's letters centred in its row.
    let lift = (sf.ascent() + sf.descent()) / 2.0;
    for (r, row) in rows.iter().enumerate() {
        let baseline = r as f32 * line_h + line_h / 2.0 + lift;
        for (text, x0, idx, dim) in row {
            let mut x = 1.0 + x0;
            let mut prev = None;
            let shade = if *dim { 0.45 } else { 1.0 };
            for c in text.chars() {
                let id = font.glyph_id(c);
                if let Some(p) = prev {
                    x += sf.kern(p, id);
                }
                let glyph = id.with_scale_and_position(PxScale::from(px), point(x, baseline));
                x += sf.h_advance(id);
                prev = Some(id);
                let Some(o) = font.outline_glyph(glyph) else { continue };
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                    if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                        let i = py as usize * w + px as usize;
                        let a = (cov.clamp(0.0, 1.0) * shade * 255.0) as u8;
                        if a > alpha[i] {
                            alpha[i] = a;
                        }
                        if cov > 0.0 {
                            word[i] = (*idx + 1).min(u16::MAX as usize) as u16;
                        }
                    }
                });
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
    /// When its words start fading in, and when the last is in.
    shown_at: f32,
    revealed_at: f32,
    reveal: bool,
    /// Taken down after this (status lines are kept while busy, everything while hovered).
    until: f32,
    /// The addresses of its links (`block.link` numbers them).
    links: Links,
    /// Waits for an answer: stays up until replaced, even while you speak.
    pinned: bool,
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
    busy: bool,
    seen: u64,
    content: Option<Content>,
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
    pub reduce: bool,
    /// The spot changed (dropped or moved by voice): save it.
    spot_changed: bool,
    /// Panoram's start ([`intro`]): the bar's size on top of its usual one, and when it leaves the
    /// middle of the screen (None once it has settled).
    zoom: Spring,
    intro_until: Option<f32>,
    /// What's left of today's Projord usage (part H), 0 to 1: None hides the ring.
    usage: Option<f32>,
    /// The ring showing (0 to 1, on the spring) and the share it sweeps to.
    ring: Spring,
    ring_f: Spring,
    /// Cards, the audio player and the checkout's room, under the words (bar_media.rs).
    media: crate::bar_media::Media,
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
            grow_in: 1.0,
            shrink: 0.0,
            fade: 1.0,
            open_at: 0.0,
            voice_until: -1.0,
            level: 0.0,
            pitch: 0.4,
            voice_on: false,
            busy: false,
            seen: 0,
            zoom: Spring::at(1.0),
            intro_until: None,
            usage: None,
            ring: Spring::at(0.0),
            ring_f: Spring::at(1.0),
            media: crate::bar_media::Media::default(),
            content: None,
            held: None,
            clicked_link: None,
            backdrop: None,
            steps: Vec::new(),
            listening: layout(&[("Listening", false, 1)], TEXT_PX * dpi, LINE * dpi, MAX_TEXT_W * dpi, &[]),
            colors: BLUE,
            drag: None,
            hovered: false,
            reduce: false,
            spot_changed: false,
        };
        bar.anchor = bar.dock();
        bar
    }

    fn dock(&self) -> Anchor {
        Anchor { grow: Grow::Both, top: true, ax: (self.area.l + self.area.r) / 2.0, ay: self.area.t + EDGE_GAP * self.dpi }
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
        let room = self.area.r - self.area.l - (2.0 * EDGE_GAP + TEXT_X + TEXT_RIGHT) * self.dpi;
        (MAX_TEXT_W * self.dpi).min(room).max(120.0 * self.dpi)
    }

    fn max_lines(&self) -> usize {
        (((self.area.b - self.area.t) * 0.6 / self.dpi - TEXT_TOP * 2.0) / LINE).floor().max(1.0) as usize
    }

    /// The whole bar's scale: the circle growing in and shrinking away.
    fn scale(&self) -> f32 {
        ease_out(self.grow_in) * (1.0 - self.shrink.powi(3)) * self.zoom.p
    }

    /// Opens big in the middle of the screen, then after `hold` seconds springs to its spot.
    pub fn intro(&mut self, hold: f32) {
        self.intro_until = Some(self.t + hold);
        self.open();
        if self.reduce {
            return;
        }
        let circle = CIRCLE * self.dpi;
        let a = self.area;
        self.x = Spring::at((a.l + a.r) / 2.0 - circle / 2.0);
        self.y = Spring::at((a.t + a.b) / 2.0 - circle / 2.0);
        self.zoom = Spring::at(INTRO_ZOOM);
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
        false
    }

    /// The address of the link under a point on the screen, if any.
    pub fn link_at(&self, px: f32, py: f32) -> Option<&'static str> {
        let c = self.content.as_ref()?;
        let b = &c.block;
        let (mx, my) = (px - self.x.p - TEXT_X * self.dpi, py - self.y.p - TEXT_TOP * self.dpi);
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
        let (g, near) = (EDGE_GAP * dpi, 70.0 * dpi);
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
        let g = EDGE_GAP * dpi;
        match cmd {
            BarCommand::Clear => {
                self.content = None;
                self.held = None;
                self.steps.clear();
                self.media.set_cards(None, self.dpi, 0.0);
                crate::media::close();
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
            BarCommand::Nudge { dx, dy } => self.nudge(dx, dy),
            BarCommand::OutOfTheWay => {
                // Toward the side with more room. (Finding what the bar covers comes later: plan E.)
                let (x, w) = (self.x.p, self.w.p);
                let dx = if x - a.l > a.r - (x + w) { -1 } else { 1 };
                self.nudge(dx, 0);
            }
        }
        self.spot_changed = true;
    }

    /// "A little" in a direction: one bar-width (or height) and a gap, kept on screen.
    fn nudge(&mut self, dx: i8, dy: i8) {
        let (a, g) = (self.area, EDGE_GAP * self.dpi);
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
                self.held = None;
                self.steps.clear();
                self.media.set_cards(None, dpi, 0.0);
            } else if self.content.as_ref().is_some_and(|c| c.kind == Kind::Steps) {
                // The status line cleared: a message it covered comes back if it's still in time.
                self.content = self.held.take().filter(|h| h.until > t);
                self.steps.clear();
            }
            return;
        }
        let max_w = self.max_text_w();
        if shown.message {
            // One entry per line, so bullet points and paragraphs keep their own lines.
            let max_lines = self.max_lines();
            let lines: Vec<(&str, bool, usize)> =
                text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| (l, false, max_lines)).collect();
            let block = layout(&lines, TEXT_PX * dpi, LINE * dpi, max_w, shown.links);
            let reveal = !self.reduce;
            let revealed_at = if reveal { t + block.words as f32 * WORD_GAP + WORD_FADE } else { t };
            let words = block.words as f32;
            let until = if shown.pinned {
                f32::INFINITY
            } else if shown.tone == Tone::Confirm {
                t + CONFIRM_HOLD
            } else {
                revealed_at + MESSAGE_HOLD + words * MESSAGE_PER_WORD
            };
            // Cards offered for this message come up with it (cards.rs).
            self.media.set_cards(crate::cards::take(), dpi, max_w);
            self.content = Some(Content {
                block,
                kind: Kind::Message,
                tone: shown.tone,
                shown_at: t,
                revealed_at,
                reveal,
                until,
                links: shown.links,
                pinned: shown.pinned,
            });
            self.held = None;
            self.steps.clear();
        } else {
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
                self.steps.push(text.to_string());
            }
            let extra = self.steps.len().saturating_sub(STEPS);
            self.steps.drain(..extra);
            let n = self.steps.len();
            let lines: Vec<(&str, bool, usize)> =
                self.steps.iter().enumerate().map(|(i, s)| (s.as_str(), i + 1 < n, 2)).collect();
            let block = layout(&lines, TEXT_PX * dpi, LINE * dpi, max_w, &[]);
            self.content = Some(Content {
                block,
                kind: Kind::Steps,
                tone: shown.tone,
                shown_at: t,
                revealed_at: t,
                reveal: false,
                until: t + STATUS_HOLD,
                links: &[],
                pinned: false,
            });
        }
    }

    /// What's left of today's Projord usage, or None when it isn't counted (projord.rs).
    pub fn set_usage(&mut self, left: Option<f32>) {
        self.usage = left.map(|f| f.clamp(0.0, 1.0));
    }

    /// The ring's targets: shown under half left, sweeping to what's left.
    fn ring_target(&self) -> (f32, f32) {
        match self.usage {
            Some(f) if f < RING_FROM => (1.0, f),
            Some(f) => (0.0, f),
            None => (0.0, self.ring_f.p),
        }
    }

    /// Advances one frame. `latest`: the newest caption. `busy`: Panoram is transcribing, deciding
    /// or acting.
    pub fn step(&mut self, dt: f32, voice: Reading, busy: bool, latest: &Shown) {
        self.t += dt;
        let t = self.t;
        let dpi = self.dpi;
        self.busy = busy;
        // Speaking again takes the last answer down, so the bar shows it's listening rather than
        // looking stuck on the old reply. A question waiting for an answer stays up.
        if voice.active && !self.voice_on {
            if self.content.as_ref().is_some_and(|c| c.kind == Kind::Message && c.tone != Tone::Confirm && !c.pinned) {
                self.content = None;
            }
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
        // Cards leave with their message; the player and a checkout stay until they're done.
        if self.media.has_cards() && !self.content.as_ref().is_some_and(|c| c.kind == Kind::Message) {
            self.media.set_cards(None, dpi, 0.0);
        }
        self.media.reduce = self.reduce;
        let max_w = self.max_text_w();
        self.media.sync(dpi, max_w);

        // Open while in use; close once nothing holds it.
        let in_use = t < self.voice_until || busy || self.content.is_some() || self.hovered || self.drag.is_some() || self.intro_until.is_some() || self.media.holds();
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
        let block = self.block();
        let (mw, mh) = self.media.size();
        let gap = if block.is_some() && mh > 0.0 { crate::bar_media::TOP_GAP * dpi } else { 0.0 };
        let ready = !self.closing && t >= self.open_at && self.intro_until.is_none();
        let (tw, th) = match block {
            // During Panoram's start, only the circle: text in the big bar would look broken, so
            // anything to say waits until it has settled at its usual size.
            Some(b) if ready => {
                ((TEXT_X + TEXT_RIGHT) * dpi + (b.w as f32).max(mw), (b.h as f32 + gap + mh + 2.0 * TEXT_TOP * dpi).max(circle))
            }
            None if ready && mh > 0.0 => ((TEXT_X + TEXT_RIGHT) * dpi + mw, (mh + 2.0 * TEXT_TOP * dpi).max(circle)),
            _ => (circle, circle),
        };
        // Place: under the pointer while dragged, else from the spot.
        let (a, g) = (self.area, EDGE_GAP * dpi);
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
            if !holding && (self.zoom.p - 1.0).abs() < 0.005 && self.zoom.v.abs() < 0.05 && self.x.resting(tx, dpi) && self.y.resting(ty, dpi) {
                self.zoom = Spring::at(1.0);
                self.intro_until = None;
            }
        }
        // Closing, position and size share the no-bounce spring, so the anchored side stays put.
        let (mk, mz) = if self.drag.is_some() { (DRAG_K, DRAG_Z) } else if self.closing { (k, 1.0) } else { (k, z) };
        self.x.step(tx, dt, mk, mz);
        self.y.step(ty, dt, mk, mz);
        let (ring, ring_f) = self.ring_target();
        self.ring.step(ring, dt, k, z);
        self.ring_f.step(ring_f, dt, k, z);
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
        if self.closing && self.w.p < circle + 1.5 * dpi && self.h.p < circle + 1.5 * dpi {
            if self.reduce {
                self.fade -= dt / 0.15;
            } else {
                self.shrink += dt / POP;
            }
            if self.fade <= 0.0 || self.shrink >= 1.0 {
                self.shown = false;
                self.closing = false;
                self.backdrop = None;
                self.content = None;
                self.held = None;
                self.steps.clear();
            }
        }

        let tone = self.content.as_ref().map_or(Tone::Normal, |c| c.tone);
        let want = match tone {
            Tone::Normal => BLUE,
            Tone::Warning => ORANGE,
            Tone::Confirm => RED,
            Tone::Success => GREEN,
        };
        let e = 1.0 - (-8.0 * dt).exp();
        for (c, w) in self.colors.iter_mut().zip(want) {
            for (v, wv) in c.iter_mut().zip(w) {
                *v += (wv - *v) * e;
            }
        }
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
        self.w = Spring::at(circle);
        self.h = Spring::at(circle);
        let (a, g) = (self.area, EDGE_GAP * self.dpi);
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

    /// Whether the next frame would look different from this one.
    pub fn animating(&self) -> bool {
        if !self.shown {
            return false;
        }
        let (tx, ty, tw, th) = self.target;
        let d = self.dpi;
        let moving = !(self.x.resting(tx, d) && self.y.resting(ty, d) && self.w.resting(tw, d) && self.h.resting(th, d));
        let popping = self.grow_in < 1.0 || self.shrink > 0.0 || self.fade < 1.0 || self.closing;
        let revealing = self.content.as_ref().is_some_and(|c| c.reveal && self.t < c.revealed_at);
        let want = match self.content.as_ref().map_or(Tone::Normal, |c| c.tone) {
            Tone::Normal => BLUE,
            Tone::Warning => ORANGE,
            Tone::Confirm => RED,
            Tone::Success => GREEN,
        };
        let recolouring = self.colors.iter().zip(want).any(|(c, w)| c.iter().zip(w).any(|(a, b)| (a - b).abs() > 0.5));
        let waves = self.voice_on || self.level > 0.01;
        let (ring, ring_f) = self.ring_target();
        let ringing = (self.ring.p - ring).abs() > 0.002 || self.ring.v.abs() > 0.01 || (self.ring_f.p - ring_f).abs() > 0.001 || self.ring_f.v.abs() > 0.01;
        let opening = self.t < self.open_at + 0.05 || self.intro_until.is_some();
        let media = self.media.animating();
        moving || popping || revealing || recolouring || waves || ringing || self.busy || opening || self.drag.is_some() || media
    }

    /// Where the media area starts on screen (under the words).
    fn media_origin(&self) -> (f32, f32) {
        let dpi = self.dpi;
        let below = self.block().map_or(0.0, |b| b.h as f32 + crate::bar_media::TOP_GAP * dpi);
        (self.x.p + TEXT_X * dpi, self.y.p + TEXT_TOP * dpi + below)
    }

    /// The checkout's room on screen, once the bar has settled around it (None while it moves).
    pub fn checkout_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let (rx, ry, rw, rh) = self.media.checkout_room()?;
        let (tx, ty, tw, th) = self.target;
        let d = self.dpi;
        let settled = self.shown && !self.closing && self.x.resting(tx, d) && self.y.resting(ty, d) && self.w.resting(tw, d) && self.h.resting(th, d);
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
        let w = ((TEXT_X + TEXT_RIGHT + MAX_TEXT_W + 4.0).max(CIRCLE * INTRO_ZOOM) * dpi * (1.0 + MAX_STRETCH) + m).ceil() as usize + 2;
        let h = ((area.b - area.t) * 0.6 + 2.0 * TEXT_TOP * dpi + LINE * dpi + crate::checkout::HEIGHT * dpi) * (1.0 + MAX_STRETCH) + m;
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
        let (x, y, w, h) = (self.x.p, self.y.p, self.w.p, self.h.p);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        // Squash and stretch: longer along the way it's moving, by its speed; same area.
        let speed = self.x.v.hypot(self.y.v) / dpi;
        let st = if self.reduce { 0.0 } else { (speed * 0.00005).min(MAX_STRETCH) };
        let ang = self.y.v.atan2(self.x.v);
        let (sa, ca) = ang.sin_cos();
        let rad = (CIRCLE / 2.0 * dpi).min(h / 2.0);
        let [c0, col, c2] = self.colors;
        let fade = self.fade.clamp(0.0, 1.0);

        // Orb.
        let breath = if self.busy && !self.reduce { 1.0 + 0.07 * (t * std::f32::consts::TAU / 1.6).sin() } else { 1.0 };
        let listen = if self.voice_on && !self.closing && !self.reduce { self.level.min(1.0) } else { 0.0 };
        // Under half of today's usage left: the orb shrinks slightly and the ring shows round it.
        let ring = self.ring.p.clamp(0.0, 1.2);
        let ring_f = self.ring_f.p.clamp(0.0, 1.0);
        let orb_r = ORB_R * dpi * breath * (1.0 + 0.12 * listen) * (1.0 - RING_SHRINK * self.ring.p.max(0.0));
        let ring_on = ring > 0.01;
        let ring_r = RING_R * dpi;
        let ring_half = RING_W / 2.0 * dpi;
        let ring_col = usage_colour(ring_f);
        let ring_a = ring.min(1.0);
        let sweep_end = ring_f * std::f32::consts::TAU;
        // The arc's round ends: at the top, and where it stops.
        let (cap_x, cap_y) = (ring_r * sweep_end.sin(), -ring_r * sweep_end.cos());
        let (orb_x, orb_y) = (x + ORB_C * dpi, y + ORB_C * dpi);
        // The orb is bubbly, never a plain disc: its edge ripples with your voice's pitch, the
        // light colour sweeps round its rim with the third catching the other side, and a shine
        // sits top left. While you speak, waves roll out from it (kept inside the bar).
        let (hl_x, hl_y) = (orb_x - 0.35 * orb_r, orb_y - 0.4 * orb_r);
        let amp = if self.reduce { 0.0 } else { 0.018 + 0.06 * listen };
        let p = self.pitch;
        // Worked out once per frame for each of ORB_ANGLES directions, so each pixel only looks
        // up its direction: the edge's radius, where the rim's colour sweep is, and the waves'
        // wobble.
        let mut edge = [0f32; ORB_ANGLES];
        let mut sweep = [0f32; ORB_ANGLES];
        let mut wobble = [0f32; ORB_ANGLES];
        for k in 0..ORB_ANGLES {
            let th = k as f32 / ORB_ANGLES as f32 * std::f32::consts::TAU - std::f32::consts::PI;
            let w = 0.5 * (2.0 * th + t * 0.9).sin()
                + (1.0 - p) * (3.0 * th + t * 2.1).sin()
                + p * (6.0 * th - t * 3.4).sin()
                + 0.25 * p * (8.0 * th + t * 4.7).sin();
            edge[k] = orb_r * (1.0 + amp * w);
            sweep[k] = 0.5 + 0.5 * (th + t * 0.8).sin();
            wobble[k] = 1.0 + 0.04 * (4.0 * th + t * 2.3).sin();
        }
        let orb_reach = (orb_r * (1.0 + amp * 2.0) + 14.0 * dpi).max(if ring_on { ring_r + ring_half + dpi } else { 0.0 });
        let rings: Vec<(f32, f32, f32)> = (0..2)
            .map(|i| {
                let life = 1.0 - (t * (0.7 + 0.5 * p) + i as f32 * 0.5).fract();
                (orb_r + 1.5 * dpi + (1.0 - life) * 10.0 * dpi, listen * life * life * 0.8, life)
            })
            .filter(|r| r.1 > 0.01)
            .collect();

        // Text: shown once the bar has widened past the orb, faded at the right and bottom edges
        // while the bar is still growing or shrinking, never closer than 14 px to the edge.
        let block = self.block();
        let reveal = self.content.as_ref().filter(|c| c.reveal).map(|c| c.shown_at);
        let widen = ((w - 72.0 * dpi) / (50.0 * dpi)).clamp(0.0, 1.0);
        let (tw, th) = (self.target.2, self.target.3);
        let gx = ((tw - w).abs() / (30.0 * dpi)).min(1.0);
        let gy = ((th - h).abs() / (20.0 * dpi)).min(1.0);
        let (ex, fade_x) = (x + w - 14.0 * dpi, 40.0 * dpi * gx);
        let (ey, fade_y) = (y + h - 6.0 * dpi, 22.0 * dpi * gy);
        let (text_x, text_y) = (x + TEXT_X * dpi, y + TEXT_TOP * dpi);
        let word_alpha: Vec<f32> = match (block, reveal) {
            (Some(b), Some(at)) => (0..b.words).map(|i| ((t - at - i as f32 * WORD_GAP) / WORD_FADE).clamp(0.0, 1.0)).collect(),
            _ => Vec::new(),
        };

        let sdf = |lx: f32, ly: f32| {
            let qx = lx.abs() - (w / 2.0 - rad);
            let qy = ly.abs() - (h / 2.0 - rad);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad
        };

        // Cards, the player and the checkout's room (bar_media.rs), under the words.
        let has_media = !self.media.is_empty() && widen > 0.0;
        let (media_x, media_y) = self.media_origin();

        for j in 0..bh {
            let py = oy + j as f32 + 0.5;
            for i in 0..bw {
                let px = ox + i as f32 + 0.5;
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
                if cover > 0.0 {
                    // Frosted: what's behind, blurred and darkened; plain dark without a picture.
                    match &self.backdrop {
                        Some(bd) => over(&mut c, &mut a, mix(bd.at(px, py), BAR_FILL, BLUR_TINT), cover),
                        None => over(&mut c, &mut a, BAR_FILL, cover * 0.95),
                    }
                    let (bx, by) = (cx + lx, cy + ly);
                    // The orb, its soft light, and the waves while you speak.
                    let (dx, dy) = (bx - orb_x, by - orb_y);
                    if dx.abs() < orb_reach && dy.abs() < orb_reach && dx.hypot(dy) < orb_reach {
                        let od = dx.hypot(dy);
                        let k = (((dy.atan2(dx) + std::f32::consts::PI) / std::f32::consts::TAU * ORB_ANGLES as f32) as usize)
                            .min(ORB_ANGLES - 1);
                        let (re, u) = (edge[k], sweep[k]);
                        // The ring: a faint full track, and a round-ended arc from the top,
                        // clockwise, to what's left.
                        if ring_on {
                            let track = (ring_half + 0.5 - (od - ring_r).abs()).clamp(0.0, 1.0);
                            if track > 0.0 {
                                over(&mut c, &mut a, [255.0; 3], track * 0.14 * ring_a * cover);
                            }
                            if ring_f > 0.002 {
                                let mut ang = dx.atan2(-dy);
                                if ang < 0.0 {
                                    ang += std::f32::consts::TAU;
                                }
                                let dist = if ang <= sweep_end {
                                    (od - ring_r).abs()
                                } else {
                                    dx.hypot(dy + ring_r).min((dx - cap_x).hypot(dy - cap_y))
                                };
                                let arc = (ring_half + 0.5 - dist).clamp(0.0, 1.0);
                                if arc > 0.0 {
                                    over(&mut c, &mut a, ring_col, arc * ring_a * cover);
                                }
                            }
                        }
                        if od > re {
                            let g = (-(od - re) / ((3.0 + 6.0 * listen) * dpi)).exp() * (0.3 + 0.45 * listen);
                            over(&mut c, &mut a, mix(col, c0, 0.3 + 0.5 * u), g * cover);
                        }
                        for &(rr, ra, life) in &rings {
                            let rr = rr * wobble[k];
                            let ring = (1.0 - (od - rr).abs() / ((0.8 + 1.2 * listen) * dpi)).clamp(0.0, 1.0);
                            if ring > 0.0 {
                                over(&mut c, &mut a, mix(c0, c2, 1.0 - life), ring * ra * cover);
                            }
                        }
                        let oc = (re - od + 0.5).clamp(0.0, 1.0);
                        if oc > 0.0 {
                            // Deep core, the light colour sweeping round the rim, the third on the other side.
                            let rel = (od / re.max(1.0)).min(1.0);
                            let mut bc = mix(col, c0, smoothstep(0.2, 1.0, rel) * (0.35 + 0.65 * u));
                            bc = mix(bc, c2, smoothstep(0.5, 1.0, rel) * 0.75 * (1.0 - u));
                            let hd = (bx - hl_x).hypot(by - hl_y) / (0.55 * orb_r);
                            bc = mix(bc, [255.0; 3], (1.0 - hd).max(0.0).powi(2) * 0.6);
                            over(&mut c, &mut a, bc, oc * 0.96 * cover);
                        }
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
                                let ta = m as f32 / 255.0 * wa * widen * fr * fb * cover;
                                if ta > 0.0 {
                                    let is_link = b.word[k] > 0 && b.link.get(b.word[k] as usize - 1).is_some_and(|&l| l > 0);
                                    over(&mut c, &mut a, if is_link { LINK_COLOUR } else { [255.0; 3] }, ta);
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
    }
}

/// The usage ring (part H, approved in the part P mock-up): shown under half left, around an orb
/// 17% smaller, 21 px from its centre, 3 px wide.
const RING_FROM: f32 = 0.5;
const RING_SHRINK: f32 = 0.17;
const RING_R: f32 = 21.0;
const RING_W: f32 = 3.0;

/// The ring's colour for what's left: green at half, orange at a quarter, red at none, blended in
/// OKLCH so it stays bright between them (no muddy brown). The bar's own green, orange and red.
pub(crate) fn usage_colour(left: f32) -> [f32; 3] {
    let f = left.clamp(0.0, 0.5);
    let (a, b, t) = if f < 0.25 { (RED[1], ORANGE[1], f / 0.25) } else { (ORANGE[1], GREEN[1], (f - 0.25) / 0.25) };
    let (p, q) = (oklch(a), oklch(b));
    let mut dh = q[2] - p[2];
    if dh > std::f32::consts::PI {
        dh -= std::f32::consts::TAU;
    }
    if dh < -std::f32::consts::PI {
        dh += std::f32::consts::TAU;
    }
    let (l, c, h) = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + dh * t);
    from_oklab([l, c * h.cos(), c * h.sin()])
}

/// sRGB (0-255) to OKLCH: lightness, chroma, hue in radians.
fn oklch(c: [f32; 3]) -> [f32; 3] {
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

/// Paints `src` at alpha `sa` over the straight colour `c` with alpha `a`.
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

pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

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
            if PRESSED.swap(false, Ordering::Relaxed) && !bar.press(mx, my) {
                ReleaseCapture();
            }
            if bar.dragging() {
                bar.drag_to(mx, my);
            }
            if RELEASED.swap(false, Ordering::Relaxed) && bar.release() {
                match bar.take_link() {
                    Some(url) => open_page(url),
                    None => captions.open_chat(),
                }
            }
            if let Some(cmd) = captions.take_command() {
                bar.apply(cmd);
            }
            if let Some(hold) = super::take_intro() {
                bar.intro(hold);
            }
            let was_shown = bar.shown();
            bar.set_usage(crate::projord::ring_fraction());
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
            if crate::checkout::is_open() {
                crate::checkout::place(bar.checkout_rect());
            }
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
                        if let Some(g) = &ingame {
                            g.write(&frame, fw as u32, fh as u32, fx, fy, screen, true);
                        }
                        drawn = Some(rect);
                    }
                }
                None => {
                    if on_screen {
                        ShowWindow(hwnd, SW_HIDE);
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
                FRAME.saturating_sub(now.elapsed())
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

    /// Under half of today's usage left: the ring springs in and the orb shrinks; above half,
    /// nothing extra. Its colour goes green, orange, red, bright all the way.
    #[test]
    fn usage_ring_shows_under_half() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.set_usage(Some(0.8));
        run(&mut bar, 1.0, TALK, false, &none);
        assert!(bar.ring.p.abs() < 0.01, "no ring above half");
        bar.set_usage(Some(0.2));
        run(&mut bar, 2.0, TALK, false, &none);
        assert!((bar.ring.p - 1.0).abs() < 0.01 && (bar.ring_f.p - 0.2).abs() < 0.01);
        bar.set_usage(None);
        run(&mut bar, 2.0, TALK, false, &none);
        assert!(bar.ring.p.abs() < 0.01, "no ring when usage isn't counted");

        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1.5);
        assert!(close(usage_colour(0.5), GREEN[1]), "{:?}", usage_colour(0.5));
        assert!(close(usage_colour(0.25), ORANGE[1]), "{:?}", usage_colour(0.25));
        assert!(close(usage_colour(0.0), RED[1]), "{:?}", usage_colour(0.0));
        // Between orange and green it stays bright: no muddy brown, as a plain RGB mix gives.
        let mid = usage_colour(0.375);
        let plain = mix(ORANGE[1], GREEN[1], 0.5);
        assert!(oklch(mid)[1] > oklch(plain)[1] + 0.02, "{mid:?}");
    }

    /// Panoram's start: big in the middle while the intro plays, then to its spot and its usual
    /// size on the spring, with no jump on any frame, then closed as usual.
    #[test]
    fn intro_holds_in_the_middle_then_glides_to_its_spot() {
        let none = Shown::default();
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(3.0);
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

    /// Something to say during the start waits: the big bar never shows text.
    #[test]
    fn no_text_while_big() {
        let mut bar = Bar::new(1.0, AREA);
        bar.intro(1.0);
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
        bar.intro(0.0);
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
        // Docked: centred at the top, 16 px down.
        let cx = bar.x.p + bar.w.p / 2.0;
        assert!((cx - 960.0).abs() < 2.0 && (bar.y.p - 24.0).abs() < 1.0, "docked top middle: {cx} {}", bar.y.p);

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
        assert!(bar.w.p <= (TEXT_X + TEXT_RIGHT + MAX_TEXT_W + 4.0) * 1.5, "no wider than the longest line");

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
        assert!((bar.colors[1][0] - ORANGE[1][0]).abs() < 2.0, "orange for a warning");
        let ask = shown(2, "Delete 3 files from Downloads? Say yes or no.", true, Tone::Confirm);
        run(&mut bar, 1.5, QUIET, false, &ask);
        save(&bar, "6-confirm");
        assert!((bar.colors[1][1] - RED[1][1]).abs() < 2.0, "red to confirm");
        // A question stays up until answered, well past a normal reading time.
        run(&mut bar, 30.0, QUIET, false, &ask);
        assert!(bar.shown() && bar.content.is_some(), "the question should still be up");
        let ok = shown(3, "Deleted.", true, Tone::Normal);
        run(&mut bar, 1.5, QUIET, false, &ok);
        assert!((bar.colors[1][2] - BLUE[1][2]).abs() < 2.0, "blue again");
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
    fn a_new_question_takes_the_old_answer_down() {
        let mut bar = Bar::new(1.0, AREA);
        run(&mut bar, 1.0, QUIET, false, &shown(1, "Hugging Face is a privately held company.", true, Tone::Normal));
        assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message));
        // Asking again: the old answer goes, and the bar says it's listening.
        run(&mut bar, 0.5, TALK, false, &shown(1, "Hugging Face is a privately held company.", true, Tone::Normal));
        assert!(bar.content.is_none(), "the old answer stayed up while listening");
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
        assert!((bar.x.p - EDGE_GAP).abs() < 1.0, "snapped to the left edge: {}", bar.x.p);
        assert!(bar.take_spot_changed());
        // The spot survives a restart.
        let saved = bar.saved_spot();
        let mut again = Bar::new(1.0, AREA);
        again.restore_spot(&saved);
        assert_eq!(again.anchor, bar.anchor);
        // By voice: bottom right, then a little left, then back to the dock.
        bar.apply(BarCommand::Spot { top: false, col: Col::Right });
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!((bar.x.p + bar.w.p - (AREA.r - EDGE_GAP)).abs() < 1.0);
        assert!((bar.y.p + bar.h.p - (AREA.b - EDGE_GAP)).abs() < 1.0);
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
        let (sx, sy) = (bar.x.p + TEXT_X + x as f32, bar.y.p + TEXT_TOP + y as f32);
        assert_eq!(bar.link_at(sx, sy), Some(crate::config::TERMS_URL));
        assert_eq!(bar.link_at(bar.x.p + TEXT_X + 2.0, bar.y.p + TEXT_TOP + 10.0), None, "\"Before\" isn't a link");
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

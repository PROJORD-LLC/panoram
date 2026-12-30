//! Pano's bubble has one style set (owner, Dec 23, 2026): everything drawn inside it (the words,
//! the widgets: the list, the player and video, the checkout's room, the Wallet card's frame;
//! source icons, stop-sign warnings) takes its sizes, gaps, corners, colours and icons from here,
//! and nothing sets its own. A new need is added here first, so everything can use it;
//! [`tests::nothing_sets_its_own`] fails when a drawing file defines its own.
//!
//! Sizes are logical pixels at 100% display scaling (times the display's scale when drawn). Each
//! follows from the closed bubble, the orb and the text, as its comment says.
//!
//! Colours and icons are Projord's own: `assets/projord-look.json`, which projord-accounts
//! (`scripts/look-export.mjs`) writes from accounts.projord.com's colours (`site/src/accounts.css`,
//! dark scheme, since the bubble is always dark), its icon set (`site/src/glyphs.js`) and its orb
//! colours (`shared/look.js`), read when Panoram is built. It's never edited here: change the
//! site and export again. `tests::look_is_projords` checks the copy against projord-accounts.
//!
//! The layout every element follows:
//!
//! ```text
//! ╭──────────────────────────────────────────────╮
//! │ (orb)  words, in the one text style           │   PAD all round
//! │ ╭──────────────────────────────────────────╮ │   GAP between blocks
//! │ │ [PIC]  Name   details                    │ │   a panel spans the bubble: PAD inside, CORNER
//! │ │ ──────────────────────────────────────── │ │   rows: GAP apart, a hairline in the middle
//! │ │ [PIC]  Name   details                    │ │   columns: GAP apart, all centred on the row
//! │ ╰──────────────────────────────────────────╯ │
//! ╰──────────────────────────────────────────────╯
//! ```

use std::collections::HashMap;
use std::sync::LazyLock;

// --- Sizes ----------------------------------------------------------------------------------------

/// The closed bubble: a circle just holding the orb (the approved mock-up). The bubble with one
/// line of words is this tall.
pub const CIRCLE: f32 = 56.0;
/// The orb's radius (orb.rs owns the orb).
pub const ORB_R: f32 = crate::orb::ORB_R;
/// The orb's centre, from the bubble's left and top edges: the middle of the circle.
pub const ORB_C: f32 = CIRCLE / 2.0;
/// The farthest the orb draws from its centre at its largest, glow included (orb.rs).
pub const ORB_REACH: f32 = crate::orb::ORB_REACH;
/// The one text size, in the one weight (the approved mock-up).
pub const TEXT_PX: f32 = 20.0;
/// Line spacing: 1.4 times the text size, as the mock-up's lines.
pub const LINE: f32 = 28.0;
/// A timer's clock (widgets/timer.rs), the one text drawn larger (owner, Dec 26, 2026): twice the
/// text size, in the same weight, its line one picture tall so it sits level with the timer's ring.
pub const CLOCK_PX: f32 = 2.0 * TEXT_PX;
pub const CLOCK_LINE: f32 = 2.0 * LINE;
/// The timer's ring's square: as tall as its clock and the label under it.
pub const CLOCK_RING: f32 = CLOCK_LINE + LINE;
/// The one padding, from the bubble's edge to what's in it, on every side, and from a panel's
/// edge to what's in it. It's what centres one line of words on the orb: (CIRCLE − LINE) / 2.
pub const PAD: f32 = (CIRCLE - LINE) / 2.0;
/// Where everything beside the orb starts, from the bubble's left edge: one PAD past the orb's
/// edge, the same room the orb has above and below it.
pub const CONTENT_X: f32 = ORB_C + ORB_R + PAD;
/// The one gap between blocks (the words and a panel, two panels, two rows, two columns): the
/// same room as the padding, so blocks sit as far apart as they sit from the bubble's edge.
pub const GAP: f32 = PAD;
/// Half the gap: either side of a hairline between rows, and between things in one line (source
/// icons and the words they start).
pub const HALF: f32 = GAP / 2.0;
/// The bubble's corner: its ends are round, half the circle.
pub const BUBBLE_R: f32 = CIRCLE / 2.0;
/// The one corner, for panels and pictures: the bubble's corner less the padding, so a panel's
/// corner runs parallel to the bubble's, PAD from it all the way round.
pub const CORNER: f32 = BUBBLE_R - PAD;
/// The one picture size: the closed bubble's circle, so a plan's orb in it is drawn at Pano's own
/// orb's size, with the same room round it.
pub const PIC: f32 = CIRCLE;
/// A picture's corner: CORNER at PIC and larger; a smaller picture (a source icon) keeps the same
/// shape, its corner scaled down with it.
pub fn corner_for(size: f32) -> f32 {
    CORNER * (size / PIC).min(1.0)
}
/// A source icon starting the words: one line tall.
pub const ICON: f32 = LINE;
/// Each further source icon is this far on from the one under it: it covers a half-gap of it.
pub const ICON_STEP: f32 = ICON - HALF;
/// An icon in a line of words (such as the clock before a usage line): as tall as the text's size,
/// as the Plans page sets its icons at its text's size.
pub const GLYPH: f32 = TEXT_PX;
/// The icons' outline, in their 24-unit grid: as the Plans page draws its usage lines' icons
/// (projord-accounts site/src/plans.js, `stroke: 2`).
pub const GLYPH_STROKE: f32 = 2.0;
/// The thinnest line (a hairline between rows): one pixel at 100%.
pub const HAIRLINE: f32 = 1.0;
/// Every ring and track (the usage ring round the orb and in a list's picture, a timer's ring, a
/// clock face's rim, the player's and flight's tracks): one width, the orb's ring's (orb.rs).
pub const TRACK: f32 = crate::orb::RING_W;
/// The usage ring round a picture's orb: the orb's own ring, its radius and its width (orb.rs).
pub const RING_R: f32 = crate::orb::RING_R;
/// The longest line of words: ten pictures wide (about 60 letters, an easy line to read).
pub const MAX_TEXT_W: f32 = 10.0 * PIC;
/// The narrowest a column of words gets on a small screen: four lines' height wide (about 10 letters).
pub const MIN_TEXT_W: f32 = 4.0 * LINE;
/// A block's width when it has one of its own (the payment card, the player at its narrowest):
/// half the longest line of words, five pictures wide.
pub const BLOCK_W: f32 = MAX_TEXT_W / 2.0;
/// A video's picture is no taller than four pictures (no more room than a list of four items).
pub const VIDEO_MAX_H: f32 = 4.0 * PIC;
/// The checkout's room: the narrowest Stripe's checkout page lays out without crowding (440), and
/// its card form's height with the plan's summary above it (600).
pub const CHECKOUT_W: f32 = 440.0;
pub const CHECKOUT_H: f32 = 600.0;
/// How far the bubble sits from the screen's edges: the same padding.
pub const EDGE: f32 = PAD;

// --- Colours ----------------------------------------------------------------------------------------

/// Projord's look, from assets/projord-look.json.
pub struct Look {
    /// The words (accounts.css `--text`).
    pub text: [f32; 3],
    /// The bubble's own colour under the frost (`--background`).
    pub fill: [f32; 3],
    /// Links (`--blue`).
    pub link: [f32; 3],
    /// Secondary words (an older step, the line under a message, a code's box): `--text-secondary`,
    /// as an opacity of `text` over `fill`.
    pub dim: f32,
    /// A panel (`--surface`), as an opacity of `text` over `fill`: the panel is the bubble lit a
    /// little, so the frost still shows through it.
    pub panel: f32,
    /// A stand-in tile (a site's icon not here yet): `--app-icon`, Projord's dark icon tile.
    pub tile: [f32; 3],
    /// A hairline, a track's or ring's empty part (`--border`), as an opacity of `text` over `fill`.
    pub line: f32,
    /// Status colours (`--green`, `--amber`, `--red`): on time or done, late, cancelled.
    pub green: [f32; 3],
    pub amber: [f32; 3],
    pub red: [f32; 3],
    /// Each orb's colours (highlight, body, rim): the plans', the credit token's and Pano's tones.
    orbs: HashMap<String, [[f32; 3]; 3]>,
    glyphs: HashMap<String, Vec<Shape>>,
}

/// White light: the shine on an orb or a card, as the Plans page draws it.
pub const LIGHT: [f32; 3] = [255.0; 3];

static LOOK: LazyLock<Look> = LazyLock::new(|| parse(include_str!(concat!(env!("OUT_DIR"), "/projord-look.json"))).expect("assets/projord-look.json"));

/// The looks pack's look while one is in use (packs.rs), else null: the built-in one.
static PACKED: std::sync::atomic::AtomicPtr<Look> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
/// The update path's generation the looks pack was last read at.
static READ_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// Projord's look: the looks pack's when one is in use and reads whole, else the built-in one.
/// Asked for every pixel, so it costs two atomic reads until a new version is in use.
pub fn look() -> &'static Look {
    use std::sync::atomic::Ordering;
    if cfg!(test) {
        return &LOOK;
    }
    let generation = crate::updates::generation();
    if READ_AT.swap(generation, Ordering::AcqRel) != generation {
        // A new version may be in use: read the pack once. The look it replaces is kept (a pixel
        // may be drawing with it); a version changes seldom.
        let packed = crate::packs::looks().and_then(|t| parse(&t)).map_or(std::ptr::null_mut(), |l| Box::into_raw(Box::new(l)));
        PACKED.store(packed, Ordering::Release);
    }
    let p = PACKED.load(Ordering::Acquire);
    if p.is_null() {
        &LOOK
    } else {
        // SAFETY: set only from Box::into_raw above and never freed.
        unsafe { &*p }
    }
}

impl Look {
    /// An orb's colours by name: a plan ("free", "plus", "pro", "max", "enterprise"), "token", or
    /// Pano's tones "pro" (blue), "plus" (green), "warning" (orange) and "stop" (red). Pano's
    /// blue for a name that isn't there.
    pub fn orb(&self, name: &str) -> [[f32; 3]; 3] {
        self.orbs.get(name).or_else(|| self.orbs.get("pro")).copied().unwrap_or([LIGHT; 3])
    }
}

fn hex(s: &str) -> Option<[f32; 3]> {
    let s = s.strip_prefix('#')?;
    let v = u32::from_str_radix(s, 16).ok().filter(|_| s.len() == 6)?;
    Some([(v >> 16) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32])
}

/// How opaque `text` over `fill` must be to look like `want`, by their average channels.
fn opacity(want: [f32; 3], text: [f32; 3], fill: [f32; 3]) -> f32 {
    let avg = |c: [f32; 3]| (c[0] + c[1] + c[2]) / 3.0;
    ((avg(want) - avg(fill)) / (avg(text) - avg(fill)).max(1.0)).clamp(0.0, 1.0)
}

fn parse(json: &str) -> Option<Look> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let c = |k: &str| v["colours"][k].as_str().and_then(hex);
    let (text, fill) = (c("text")?, c("background")?);
    let orbs = v["orbs"]
        .as_object()?
        .iter()
        .filter_map(|(k, p)| {
            let p: Vec<[f32; 3]> = p.as_array()?.iter().filter_map(|c| Some([c[0].as_f64()? as f32, c[1].as_f64()? as f32, c[2].as_f64()? as f32])).collect();
            Some((k.clone(), [*p.first()?, *p.get(1)?, *p.get(2)?]))
        })
        .collect();
    let glyphs = v["glyphs"].as_object()?.iter().map(|(k, g)| (k.clone(), g.as_array().map(|a| a.iter().filter_map(Shape::from_json).collect()).unwrap_or_default())).collect();
    Some(Look {
        text,
        fill,
        link: c("blue")?,
        dim: opacity(c("text-secondary")?, text, fill),
        panel: opacity(c("surface")?, text, fill),
        line: opacity(c("border")?, text, fill),
        tile: c("app-icon")?,
        green: c("green")?,
        amber: c("amber")?,
        red: c("red")?,
        orbs,
        glyphs,
    })
}

// --- Icons --------------------------------------------------------------------------------------------

/// One part of an icon, in its 24-unit grid (glyphs.js: a path, a circle, an ellipse or a rect).
#[derive(Clone, Debug)]
enum Shape {
    Path(String),
    Circle(f32, f32, f32, bool),
    Ellipse(f32, f32, f32, f32),
    Rect(f32, f32, f32, f32, f32, bool),
}

impl Shape {
    fn from_json(v: &serde_json::Value) -> Option<Shape> {
        if let Some(p) = v.as_str() {
            return Some(Shape::Path(p.to_string()));
        }
        let n = |k: &str| -> Option<Vec<f32>> { v.get(k)?.as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect()) };
        let fill = v.get("fill").and_then(|f| f.as_bool()).unwrap_or(false);
        if let Some(c) = n("c") {
            return Some(Shape::Circle(*c.first()?, *c.get(1)?, *c.get(2)?, fill));
        }
        if let Some(e) = n("e") {
            return Some(Shape::Ellipse(*e.first()?, *e.get(1)?, *e.get(2)?, *e.get(3)?));
        }
        let r = n("r")?;
        Some(Shape::Rect(*r.first()?, *r.get(1)?, *r.get(2)?, *r.get(3)?, r.get(4).copied().unwrap_or(0.0), fill))
    }
}

/// An icon drawn at a size: its coverage per pixel, `size` x `size`.
pub struct Glyph {
    pub size: usize,
    pub alpha: Vec<f32>,
}

/// One of Projord's icons ("clock", "check", ...) drawn `size` pixels square, as the site draws
/// them: round-capped outlines GLYPH_STROKE wide in a 24-unit grid. None for a name not in the set.
pub fn glyph(name: &str, size: usize) -> Option<Glyph> {
    let shapes = look().glyphs.get(name)?;
    let mut lines: Vec<[f32; 4]> = Vec::new();
    let mut fills: Vec<&Shape> = Vec::new();
    for s in shapes {
        match s {
            Shape::Path(d) => lines.extend(path_lines(d)),
            Shape::Circle(cx, cy, r, fill) => {
                if *fill {
                    fills.push(s);
                }
                lines.extend(ring(*cx, *cy, *r, *r));
            }
            Shape::Ellipse(cx, cy, rx, ry) => lines.extend(ring(*cx, *cy, *rx, *ry)),
            Shape::Rect(x, y, w, h, r, fill) => {
                if *fill {
                    fills.push(s);
                }
                lines.extend(rounded_rect(*x, *y, *w, *h, *r));
            }
        }
    }
    let k = size as f32 / 24.0;
    let half = GLYPH_STROKE / 2.0 * k;
    let mut alpha = vec![0f32; size * size];
    for j in 0..size {
        for i in 0..size {
            let (px, py) = (i as f32 + 0.5, j as f32 + 0.5);
            let (u, v) = (px / k, py / k);
            let mut d = f32::MAX;
            for l in &lines {
                d = d.min(seg_dist(u, v, l) * k);
            }
            let mut a = (half + 0.5 - d).clamp(0.0, 1.0);
            for f in &fills {
                let inside = match f {
                    Shape::Circle(cx, cy, r, _) => (r - (u - cx).hypot(v - cy)) * k,
                    Shape::Rect(x, y, w, h, _, _) => ((u - x).min(x + w - u).min(v - y).min(y + h - v)) * k,
                    _ => -1.0,
                };
                a = a.max((inside + 0.5).clamp(0.0, 1.0));
            }
            alpha[j * size + i] = a;
        }
    }
    Some(Glyph { size, alpha })
}

fn seg_dist(x: f32, y: f32, l: &[f32; 4]) -> f32 {
    let (dx, dy) = (l[2] - l[0], l[3] - l[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((x - l[0]) * dx + (y - l[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (x - l[0] - t * dx).hypot(y - l[1] - t * dy)
}

/// How finely curves are cut into straight lines: pieces per curve.
const CURVE_STEPS: usize = 16;

fn ring(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<[f32; 4]> {
    let n = 4 * CURVE_STEPS;
    (0..n)
        .map(|i| {
            let (a, b) = (i as f32 / n as f32 * std::f32::consts::TAU, (i + 1) as f32 / n as f32 * std::f32::consts::TAU);
            [cx + rx * a.cos(), cy + ry * a.sin(), cx + rx * b.cos(), cy + ry * b.sin()]
        })
        .collect()
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<[f32; 4]> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut out = vec![[x + r, y, x + w - r, y], [x + w, y + r, x + w, y + h - r], [x + w - r, y + h, x + r, y + h], [x, y + h - r, x, y + r]];
    for (cx, cy, from) in [(x + w - r, y + r, -0.25), (x + w - r, y + h - r, 0.0), (x + r, y + h - r, 0.25), (x + r, y + r, 0.5)] {
        for i in 0..CURVE_STEPS {
            let a = (from + 0.25 * i as f32 / CURVE_STEPS as f32) * std::f32::consts::TAU;
            let b = (from + 0.25 * (i + 1) as f32 / CURVE_STEPS as f32) * std::f32::consts::TAU;
            out.push([cx + r * a.cos(), cy + r * a.sin(), cx + r * b.cos(), cy + r * b.sin()]);
        }
    }
    out
}

/// An SVG path's outline as straight lines: M L H V C S Q T A Z, absolute and relative.
fn path_lines(d: &str) -> Vec<[f32; 4]> {
    // Tokens: command letters and numbers ("-.5", "1e-3", ".5.5" is two numbers).
    let mut toks: Vec<Result<char, f32>> = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() && c != 'e' && c != 'E' {
            toks.push(Ok(c));
            i += 1;
        } else if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let start = i;
            let mut seen_dot = c == '.';
            i += 1;
            while i < b.len() {
                let ch = b[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else if (ch == 'e' || ch == 'E') && i + 1 < b.len() {
                    i += 1;
                    if b[i] == b'-' || b[i] == b'+' {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            toks.push(Err(d[start..i].parse().unwrap_or(0.0)));
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut last_ctrl: Option<(f32, f32)> = None;
    let mut cmd = 'M';
    let mut k = 0;
    let line = |out: &mut Vec<[f32; 4]>, x0: f32, y0: f32, x1: f32, y1: f32| out.push([x0, y0, x1, y1]);
    while k < toks.len() {
        if let Ok(c) = toks[k] {
            cmd = c;
            k += 1;
            if c == 'Z' || c == 'z' {
                line(&mut out, x, y, sx, sy);
                x = sx;
                y = sy;
                last_ctrl = None;
            }
            continue;
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let mut take = |n: usize| -> Option<Vec<f32>> {
            let v: Vec<f32> = toks.get(k..k + n)?.iter().map(|t| t.err()).collect::<Option<_>>()?;
            k += n;
            Some(v)
        };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let Some(v) = take(2) else { break };
                x = ox + v[0];
                y = oy + v[1];
                sx = x;
                sy = y;
                last_ctrl = None;
                // Pairs after a move are lines.
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let Some(v) = take(2) else { break };
                let (nx, ny) = (ox + v[0], oy + v[1]);
                line(&mut out, x, y, nx, ny);
                x = nx;
                y = ny;
                last_ctrl = None;
            }
            'H' => {
                let Some(v) = take(1) else { break };
                let nx = if rel { x + v[0] } else { v[0] };
                line(&mut out, x, y, nx, y);
                x = nx;
                last_ctrl = None;
            }
            'V' => {
                let Some(v) = take(1) else { break };
                let ny = if rel { y + v[0] } else { v[0] };
                line(&mut out, x, y, x, ny);
                y = ny;
                last_ctrl = None;
            }
            'C' | 'S' | 'Q' | 'T' => {
                let up = cmd.to_ascii_uppercase();
                let n = match up {
                    'C' => 6,
                    'S' | 'Q' => 4,
                    _ => 2,
                };
                let Some(v) = take(n) else { break };
                let mirror = last_ctrl.map_or((x, y), |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy));
                // As a cubic: two control points and the end.
                let (c1, c2, end, ctrl) = match up {
                    'C' => ((ox + v[0], oy + v[1]), (ox + v[2], oy + v[3]), (ox + v[4], oy + v[5]), (ox + v[2], oy + v[3])),
                    'S' => (mirror, (ox + v[0], oy + v[1]), (ox + v[2], oy + v[3]), (ox + v[0], oy + v[1])),
                    'Q' | 'T' => {
                        let q = if up == 'Q' { (ox + v[0], oy + v[1]) } else { mirror };
                        let end = if up == 'Q' { (ox + v[2], oy + v[3]) } else { (ox + v[0], oy + v[1]) };
                        ((x + 2.0 / 3.0 * (q.0 - x), y + 2.0 / 3.0 * (q.1 - y)), (end.0 + 2.0 / 3.0 * (q.0 - end.0), end.1 + 2.0 / 3.0 * (q.1 - end.1)), end, q)
                    }
                    _ => unreachable!(),
                };
                let (mut px, mut py) = (x, y);
                for s in 1..=CURVE_STEPS {
                    let t = s as f32 / CURVE_STEPS as f32;
                    let u = 1.0 - t;
                    let qx = u * u * u * x + 3.0 * u * u * t * c1.0 + 3.0 * u * t * t * c2.0 + t * t * t * end.0;
                    let qy = u * u * u * y + 3.0 * u * u * t * c1.1 + 3.0 * u * t * t * c2.1 + t * t * t * end.1;
                    line(&mut out, px, py, qx, qy);
                    px = qx;
                    py = qy;
                }
                x = end.0;
                y = end.1;
                last_ctrl = Some(ctrl);
            }
            'A' => {
                let Some(v) = take(7) else { break };
                let (nx, ny) = (ox + v[5], oy + v[6]);
                out.extend(arc(x, y, v[0], v[1], v[2], v[3] != 0.0, v[4] != 0.0, nx, ny));
                x = nx;
                y = ny;
                last_ctrl = None;
            }
            _ => k += 1,
        }
    }
    out
}

/// An SVG elliptical arc as straight lines (the SVG spec's endpoint to centre conversion).
#[allow(clippy::too_many_arguments)]
fn arc(x1: f32, y1: f32, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool, x2: f32, y2: f32) -> Vec<[f32; 4]> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || (x1 == x2 && y1 == y2) {
        return vec![[x1, y1, x2, y2]];
    }
    let (s, c) = rot_deg.to_radians().sin_cos();
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (c * dx + s * dy, -s * dx + c * dy);
    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut co = (num / den.max(1e-9)).sqrt();
    if large == sweep {
        co = -co;
    }
    let (cxp, cyp) = (co * rx * y1p / ry, -co * ry * x1p / rx);
    let (cx, cy) = (c * cxp - s * cyp + (x1 + x2) / 2.0, s * cxp + c * cyp + (y1 + y2) / 2.0);
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        a
    };
    let t1 = ang(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dt = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f32::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f32::consts::TAU;
    }
    let n = CURVE_STEPS;
    let at = |t: f32| {
        let (st, ct) = t.sin_cos();
        (c * rx * ct - s * ry * st + cx, s * rx * ct + c * ry * st + cy)
    };
    let mut out = Vec::with_capacity(n);
    let mut p = (x1, y1);
    for i in 1..=n {
        let q = if i == n { (x2, y2) } else { at(t1 + dt * i as f32 / n as f32) };
        out.push([p.0, p.1, q.0, q.1]);
        p = q;
    }
    out
}

/// The start of an icon in a line of words: `glyph_word("clock")` put first in a line draws
/// Projord's clock there (overlay.rs `layout`).
pub fn glyph_word(name: &str) -> String {
    format!("{GLYPH_START}{name}")
}

/// Marks a word as an icon's name ([`glyph_word`]).
pub const GLYPH_START: char = '\u{E002}';

#[cfg(test)]
mod tests {
    use super::*;

    /// The values follow from each other as their comments say.
    #[test]
    fn the_set_holds_together() {
        assert_eq!(PAD, 14.0);
        assert_eq!(CONTENT_X, 58.0, "words start where the mock-up put them");
        assert_eq!(PAD + LINE / 2.0, ORB_C, "one line of words is centred on the orb");
        assert_eq!(CORNER + PAD, BUBBLE_R, "a panel's corner runs parallel to the bubble's");
        assert_eq!(GAP, 2.0 * HALF);
        assert!(BLOCK_W >= 280.0 && BLOCK_W <= MAX_TEXT_W);
    }

    #[test]
    fn colours_come_from_projord() {
        let l = look();
        assert_eq!(l.text, [242.0, 243.0, 245.0], "accounts.css dark --text");
        assert_eq!(l.fill, [11.0, 12.0, 15.0]);
        assert_eq!(l.link, [110.0, 168.0, 255.0]);
        assert!(l.panel > 0.03 && l.panel < 0.1, "{}", l.panel);
        assert!(l.line > l.panel && l.line < 0.25, "{}", l.line);
        assert!(l.dim > 0.5 && l.dim < 0.8, "{}", l.dim);
        assert_eq!(l.orb("pro")[1], [18.0, 104.0, 255.0], "Pano's blue");
        for name in ["free", "plus", "pro", "max", "enterprise", "token", "warning", "stop"] {
            assert!(l.orbs.contains_key(name), "{name}");
        }
    }

    /// Panoram's copy of Projord's look is what projord-accounts exports, when that repo is beside
    /// this one (it is on the owner's computer; GitHub's runners check only the copy).
    #[test]
    fn look_is_projords() {
        let theirs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../pa-launch/shared/look.json");
        let Ok(theirs) = std::fs::read_to_string(&theirs) else { return };
        let ours = include_str!("../assets/projord-look.json");
        assert_eq!(
            ours.replace("\r\n", "\n"),
            theirs.replace("\r\n", "\n"),
            "assets/projord-look.json differs from projord-accounts: there, npm run export:look -- --to ../panoram/assets/projord-look.json"
        );
    }

    /// The clock draws as the site's: a ring and its hands, clear in the middle of each gap.
    #[test]
    fn the_clock_is_projords() {
        let g = glyph("clock", 24).expect("the clock is in Projord's icons");
        let at = |x: usize, y: usize| g.alpha[y * 24 + x];
        assert!(at(12, 2) > 0.9, "the ring's top: {}", at(12, 2));
        assert!(at(12, 8) > 0.9, "the hand going up");
        assert!(at(7, 12) < 0.1, "clear between the ring and the hands");
        assert!(at(0, 0) < 0.01);
        for name in ["close", "check", "trash", "settings", "pencil", "sparkles", "at", "mail"] {
            let g = glyph(name, 20).unwrap_or_else(|| panic!("{name}"));
            assert!(g.alpha.iter().any(|&a| a > 0.9), "{name} draws something");
        }
        assert!(glyph("no such icon", 20).is_none());
    }

    /// Files that draw in the bubble take every size, gap, corner and colour from here. Allowed:
    /// motion (timings, springs, how text fades while the bubble grows), the frost, the orb's own
    /// animation, and the insides of a picture (an orb's or token's shape, a card's face from
    /// Projord Wallet), each named below.
    #[test]
    fn nothing_sets_its_own() {
        // (file, functions whose insides are a picture's own drawing, constants that are motion or
        // a picture's own proportions).
        // The bar (src/overlay/): where the bubble goes and how it's handled (springs at rest,
        // dragging, a link's reach, snapping to a spot, moving out of the way), not how anything
        // in it looks.
        const BAR_HANDLING: &[&str] = &["resting", "drag_to", "link_at", "snap", "spot_size", "away", "away_spot"];
        const BAR_MOTION: &[&str] = &[
            "MARGIN", "SPRING_K", "SPRING_Z", "DRAG_K", "DRAG_Z", "MAX_STRETCH", "POP", "INTRO_ZOOM", "WORD_GAP", "WORD_FADE", "STATUS_HOLD",
            "MESSAGE_HOLD", "AFTER_SPEAKING", "VOICE_WAIT", "LINK_WAIT", "NEXT_MAX", "MESSAGE_PER_WORD", "CONFIRM_HOLD", "PLACED_HOLD", "SETTLE",
            "CODE_SCALE", "BLUR_TINT", "BLUR_PAD", "WIDEN_FROM", "WIDEN_OVER", "FADE_X", "FADE_Y", "FADE_X_OVER", "FADE_Y_OVER", "FADE_BOTTOM",
            "TALK_FOR", "CLOSED_WITHIN", "HOLE_SOFT", "NO_FROST",
        ];
        let files: &[(&str, &[&str], &[&str])] = &[
            ("src/overlay/mod.rs", BAR_HANDLING, BAR_MOTION),
            ("src/overlay/bar.rs", BAR_HANDLING, BAR_MOTION),
            ("src/overlay/render.rs", BAR_HANDLING, BAR_MOTION),
            ("src/overlay/text.rs", BAR_HANDLING, BAR_MOTION),
            ("src/overlay/windows.rs", BAR_HANDLING, BAR_MOTION),
            ("src/overlay/other.rs", BAR_HANDLING, BAR_MOTION),
            ("src/bar_media.rs", &[], &[]),
            ("src/widgets/mod.rs", &[], &[]),
            ("src/widgets/list.rs", &["orb_px", "dot", "tokens_px", "paint_pic"], &["NAME_SHARE"]),
            ("src/widgets/player.rs", &["default_cover"], &[]),
            ("src/widgets/timer.rs", &[], &["TICK_DRAW"]),
            ("src/widgets/progress.rs", &[], &["EASE_S", "ARC", "TURNS_PER_S"]),
            // A formula's own proportions, in ems, after TeX's.
            ("src/widgets/maths/mod.rs", &[], &[]),
            ("src/widgets/maths/layout.rs", &[], &["SCRIPT", "SCRIPT2", "BIG_OP", "INTEGRAL", "RULE", "SIGN_ROOM", "FRAC_GAP", "FRAC_SIDE", "LIMIT_GAP", "SCRIPT_GAP", "COLUMN_GAP", "ROW_GAP", "ROOT_GAP", "MATHS_SIZE", "MATHS_BOLD"]),
            ("src/widgets/game.rs", &[], &[]),
            ("src/widgets/flight.rs", &[], &[]),
            ("src/widgets/weather.rs", &["sky_px"], &[]),
            ("src/widgets/picture.rs", &[], &[]),
            ("src/widgets/parts.rs", &[], &[]),
            ("src/widgets/checkout.rs", &[], &[]),
            ("src/widgets/addon/mod.rs", &[], &["SAY_EVERY"]),
            ("src/widgets/addon/sandbox.rs", &[], &[]),
            ("src/icons.rs", &["tile", "letter_mask"], &[]),
            ("src/widgets/wallet_card.rs", &["new", "paint_box", "lit", "pose", "soft", "ease_out", "with_axes"], &["MARGIN", "VIEW", "TURN_Y", "TURN_X"]),
            ("src/stop_signs.rs", &[], &[]),
        ];
        let mut found = Vec::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut all: Vec<(String, &[&str], &[&str])> = files.iter().map(|(f, a, b)| (f.to_string(), *a, *b)).collect();
        if let Ok(dir) = std::fs::read_dir(root.join("src/stop_signs")) {
            for e in dir.flatten() {
                all.push((format!("src/stop_signs/{}", e.file_name().to_string_lossy()), &[], &[]));
            }
        }
        let num = r"\d+(?:\.\d+)?";
        // A size written as a number (one taken from here is fine), or any colour.
        let konst = regex::Regex::new(r"^\s*(?:pub(?:\(crate\))?\s+)?const\s+([A-Z_0-9]+)\s*:\s*(f32\s*=\s*-?\d|\[f32;\s*3\]|\[\[f32;\s*3\];\s*3\])").unwrap();
        let colour = regex::Regex::new(&format!(r"\[\s*{num}\s*,\s*{num}\s*,\s*{num}\s*\]|\[\s*{num}\s*;\s*3\s*\]")).unwrap();
        let px = regex::Regex::new(&format!(r"\b{num}\s*\*\s*(?:dpi|d|self\.dpi)\b|\b(?:dpi|self\.dpi)\s*\*\s*{num}\b")).unwrap();
        let fn_start = regex::Regex::new(r"^\s*(?:pub(?:\([a-z]+\))?\s+)?fn\s+([a-z_0-9]+)").unwrap();
        for (file, pictures, allowed) in &all {
            let Ok(src) = std::fs::read_to_string(root.join(file)) else { continue };
            let mut current = String::new();
            for (n, line) in src.lines().enumerate() {
                if line.starts_with("#[cfg(test)]") {
                    break;
                }
                let code = line.split("//").next().unwrap_or("");
                if let Some(m) = fn_start.captures(code) {
                    current = m[1].to_string();
                }
                let where_ = format!("{file}:{}: {}", n + 1, line.trim());
                if let Some(m) = konst.captures(code) {
                    let kind = &m[2];
                    if !kind.starts_with("f32") || !allowed.contains(&&m[1]) {
                        found.push(where_);
                        continue;
                    }
                }
                if pictures.contains(&current.as_str()) {
                    continue;
                }
                if colour.is_match(code) || px.is_match(code) {
                    found.push(where_);
                }
            }
        }
        // orb.rs: the orb's sizes and animation are its own; its colours come from here.
        let orb = std::fs::read_to_string(root.join("src/orb.rs")).unwrap();
        for (n, line) in orb.lines().enumerate() {
            if line.starts_with("#[cfg(test)]") {
                break;
            }
            if konst.captures(line).is_some_and(|m| !m[2].starts_with("f32")) {
                found.push(format!("src/orb.rs:{}: {}", n + 1, line.trim()));
            }
        }
        assert!(found.is_empty(), "these set their own size, gap, corner or colour; use bar_style (or add it there):\n{}", found.join("\n"));
    }

    #[test]
    fn paths_parse() {
        // Relative moves, implicit lines, arcs and curves end where they should.
        let l = path_lines("m6 6 12 12");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0], [6.0, 6.0, 18.0, 18.0]);
        let l = path_lines("M12 6v6l4 2");
        assert_eq!(l.last().unwrap()[2..], [16.0, 14.0]);
        let l = path_lines("M10 13a5 5 0 0 0 7.54.54");
        let e = l.last().unwrap();
        assert!((e[2] - 17.54).abs() < 1e-3 && (e[3] - 13.54).abs() < 1e-3, "{e:?}");
    }
}

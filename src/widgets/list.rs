//! The list widget (plan part O; "cards" before Dec 23, 2026): a picture beside a few lines, a row
//! per item, under Pano's message, for an answer from a connector ("what plans are there?" shows
//! each plan with its orb). The bar's rules hold: the lines are in the one size and weight, and
//! nothing on it is clicked.
//!
//! Whoever has items to show offers them here just before putting up the message they go with;
//! the bar takes them with that message (bar_media.rs) and they leave with it.
//!
//! Drawn in a panel (the faintly lighter rounded box, PAD inside, spanning the bubble PAD from both
//! its sides): a row per item, every row the same height, GAP apart with a hairline in the middle.
//! Each row is the one row layout: the picture (a plan's orb, the usage orb and ring, a pack's
//! tokens, or the service's own picture, never cropped), the item's name in a column of its own
//! and its other lines in the next, GAP apart, everything centred on the row's middle, so names
//! and prices line up.

use super::{image_px, panel, text_px, At, Fitted, Kind, Picture, Widget};
use crate::bar_style::{look, GAP, HAIRLINE, HALF, ICON, LIGHT, LINE, MIN_TEXT_W, ORB_R, PAD, PIC, RING_R, TEXT_PX, TRACK};
use crate::orb::usage_colour;
use crate::overlay::{layout, mix, over, smoothstep, TextBlock};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What sits at an item's left.
#[derive(Debug, Clone)]
pub enum Pic {
    /// A Projord plan's orb, by plan id ("free", "plus", "pro", "max", "enterprise").
    Orb(String),
    /// What's left of the usage (the day's or the month's): Pano's orb with the usage ring.
    Usage(f32),
    /// A credit pack: a stack of 1 to 3 tokens.
    Tokens(u8),
    /// A picture the service sent (a product, an album cover).
    Image(Arc<Picture>),
    /// No picture (one past the pictures fetched for a long list).
    Blank,
    /// A clock face showing a time of day, in minutes from midnight (Clock's timers and alarms).
    Clock(u16),
}

/// One row of the list.
#[derive(Debug, Clone)]
pub struct Item {
    pub pic: Pic,
    /// The first is the item's name; each is one line of text in the bar's one style.
    pub lines: Vec<String>,
}

/// The most items shown at full size; more are shown in compact rows, never dropped unseen
/// ("scale, don't drop"): a smaller picture and the item's lines on one line. When even those
/// don't fit the bubble, the last row says how many more there are (the AI has them all).
pub const FULL_ROWS: usize = 5;
/// The most pictures fetched for one list (the rest show without one).
pub const MAX_PICTURES: usize = 24;

static OFFERED: Mutex<Option<(Instant, Vec<Item>)>> = Mutex::new(None);

/// Items to show with the next message Pano puts up.
pub fn offer(mut items: Vec<Item>) {
    for c in &mut items {
        c.lines.retain(|l| !l.trim().is_empty());
    }
    items.retain(|c| !c.lines.is_empty());
    if let Ok(mut o) = OFFERED.lock() {
        *o = (!items.is_empty()).then(|| (Instant::now(), items));
    }
}

/// The items offered for the message being put up now, once. Items offered long ago (a message
/// that never came) are dropped.
pub fn take() -> Option<Vec<Item>> {
    let (at, items) = OFFERED.lock().ok()?.take()?;
    (at.elapsed() < Duration::from_secs(5)).then_some(items)
}

/// The widest an item's name gets, of the room there is, so its other lines keep the most.
const NAME_SHARE: f32 = 0.4;

/// The Plans page's effects for each plan's orb, drawn per pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Effects {
    still: bool,
    glow: f32,
    ring: bool,
    breathe: bool,
    /// Small lights circling it (Max).
    parts: usize,
    sweep: f32,
}

fn effects(id: &str) -> Effects {
    match id {
        "free" => Effects { still: true, sweep: 0.8, ..Default::default() },
        "plus" => Effects { glow: 0.3, sweep: 0.8, ..Default::default() },
        "max" => Effects { glow: 0.5, breathe: true, parts: 6, sweep: 1.4, ..Default::default() },
        "enterprise" => Effects { glow: 0.62, breathe: true, ring: true, sweep: 1.7, ..Default::default() },
        _ => Effects { glow: 0.42, breathe: true, ring: true, sweep: 0.8, ..Default::default() },
    }
}

fn pic_view(p: Pic, size: f32) -> PicView {
    match p {
        Pic::Orb(id) => PicView::Orb(look().orb(&id), effects(&id)),
        Pic::Usage(f) => PicView::Usage(f.clamp(0.0, 1.0)),
        Pic::Tokens(n) => PicView::Tokens(n.clamp(1, 3)),
        Pic::Image(p) => PicView::Image(p.fit(size as usize)),
        Pic::Blank => PicView::Blank,
        Pic::Clock(min) => PicView::Clock(min % (24 * 60)),
    }
}

enum PicView {
    Orb([[f32; 3]; 3], Effects),
    Usage(f32),
    Tokens(u8),
    Image(Fitted),
    Blank,
    Clock(u16),
}

/// An item's row, in the panel (pixels from the panel's top left).
pub(crate) struct Row {
    pic: PicView,
    pub(crate) name: TextBlock,
    /// The item's other lines (empty when it has none).
    text: TextBlock,
    pub(crate) y: f32,
}

/// The one row layout's columns, from the panel's left edge, and every row's height.
#[derive(Clone, Copy, Default)]
pub(crate) struct Columns {
    pub(crate) name_x: f32,
    pub(crate) text_x: f32,
    pub(crate) h: f32,
}

/// The list, laid out at the bar's scale.
pub struct List {
    pub(crate) rows: Vec<Row>,
    pub(crate) cols: Columns,
    /// The pictures' size: PIC, or ICON in compact rows.
    pic: f32,
    /// "+N more", when the rows that fit don't hold every item.
    more: Option<(TextBlock, f32)>,
    /// The panel's own size (it's drawn stretched across the bubble).
    w: f32,
    h: f32,
    dpi: f32,
}

impl List {
    /// Lays out `items` within `max_w` and `max_h` (None when there's nothing to show): full rows
    /// for up to FULL_ROWS items that fit, else compact rows, and "+N more" only past what fits.
    pub fn new(items: Vec<Item>, dpi: f32, max_w: f32, max_h: f32) -> Option<List> {
        if items.is_empty() {
            return None;
        }
        if items.len() <= FULL_ROWS {
            let full = Self::lay(items.clone(), dpi, max_w, false, 0);
            if full.h <= max_h {
                return Some(full);
            }
        }
        let compact = Self::lay(items.clone(), dpi, max_w, true, 0);
        if compact.h <= max_h || items.len() == 1 {
            return Some(compact);
        }
        // Rows that fit with the "+N more" row, at least one.
        let row = compact.cols.h + GAP * dpi;
        let fit = (((max_h - 2.0 * PAD * dpi + GAP * dpi) / row).floor() as usize).saturating_sub(1).max(1);
        let more = items.len() - fit.min(items.len());
        Some(Self::lay(items.into_iter().take(fit).collect(), dpi, max_w, true, more))
    }

    fn lay(items: Vec<Item>, dpi: f32, max_w: f32, compact: bool, more: usize) -> List {
        let d = dpi;
        let (pad, gap) = (PAD * d, GAP * d);
        let pic = if compact { ICON * d } else { PIC * d };
        let lay = |lines: &[String], w: f32| {
            if compact {
                // One line: the item's other lines, joined, wrapping to a second when long.
                let joined = lines.join(", ");
                return layout(&[(joined.as_str(), false, 2)], TEXT_PX * d, LINE * d, w, &[]);
            }
            let lines: Vec<(&str, bool, usize)> = lines.iter().map(|l| (l.as_str(), false, 1)).collect();
            layout(&lines, TEXT_PX * d, LINE * d, w, &[])
        };
        let name_x = pad + pic + gap;
        let names: Vec<TextBlock> = items.iter().map(|c| lay(&c.lines[..1], max_w * NAME_SHARE)).collect();
        let names_w = names.iter().map(|n| n.w as f32).fold(0.0, f32::max);
        let text_x = name_x + names_w + gap;
        let text_w = (max_w - text_x - pad).max(MIN_TEXT_W * d);
        let texts: Vec<TextBlock> = items.iter().map(|c| lay(&c.lines[1..], text_w)).collect();
        let h = texts.iter().chain(&names).map(|t| t.h as f32).fold(pic, f32::max);
        let widest = texts.iter().map(|t| t.w as f32).fold(0.0, f32::max);
        let mut rows = Vec::with_capacity(items.len());
        let mut y = pad;
        for ((c, name), text) in items.into_iter().zip(names).zip(texts) {
            rows.push(Row { pic: pic_view(c.pic, pic), name, text, y });
            y += h + gap;
        }
        let more = (more > 0).then(|| {
            let b = layout(&[(format!("+{more} more").as_str(), true, 1)], TEXT_PX * d, LINE * d, max_w, &[]);
            let at = y;
            y += LINE * d + gap;
            (b, at)
        });
        // Without other lines there's no second column.
        let w = if widest > 0.0 { text_x + widest + pad } else { name_x + names_w + pad };
        List { rows, cols: Columns { name_x, text_x, h }, pic, more, w, h: y - gap + pad, dpi }
    }

    fn paint_pic(&self, pic: &PicView, x: f32, y: f32, t: f32, reduce: bool, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let size = PIC * d;
        // Compact rows draw the same picture smaller.
        let (x, y) = if matches!(pic, PicView::Image(_)) { (x, y) } else { (x * size / self.pic, y * size / self.pic) };
        let (cx, cy) = (size / 2.0, size / 2.0 - d);
        match pic {
            PicView::Blank => {}
            PicView::Image(f) => image_px(f, x, y, self.pic, d, c, a, k),
            PicView::Orb(p, e) => {
                let t = if e.still || reduce { 2.0 } else { t };
                let pulse = if e.breathe && !reduce { (std::f32::consts::TAU * t / 1.6).sin() } else { 0.0 };
                orb_px(x - cx, y - cy, ORB_R * d * (1.0 + 0.07 * pulse), *p, *e, pulse, t, d, c, a, k);
            }
            PicView::Usage(f) => {
                // Pano's orb with its usage ring, as the bubble's own orb draws it (orb.rs).
                let blue = look().orb("pro");
                orb_px(x - cx, y - cy, ORB_R * d * (1.0 - crate::orb::RING_SHRINK), blue, Effects { still: true, sweep: 0.8, ..Default::default() }, 0.0, 2.0, d, c, a, k);
                ring_px(x - cx, y - cy, RING_R * d, TRACK / 2.0 * d, *f, c, a, k);
            }
            PicView::Tokens(n) => tokens_px(x - cx, y - cy - 4.0 * d, *n, d, c, a, k),
            PicView::Clock(min) => clock_px(x - cx, y - cy, *min, d, c, a, k),
        }
    }
}

impl Widget for List {
    fn kind(&self) -> Kind {
        Kind::List
    }

    fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }

    /// A pixel of the panel: the panel, the hairlines between rows, and each row's picture, name
    /// and lines, all centred on the row's middle.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let (w, h) = (self.w.max(at.room), self.h);
        if panel(x, y, w, h, d, c, a, k) <= 0.0 {
            return;
        }
        let (pad, pic) = (PAD * d, self.pic);
        let l = self.cols;
        if let Some((b, at)) = &self.more {
            if y >= *at && y < at + LINE * d {
                text_px(b, x - l.name_x, y - at, c, a, k);
                return;
            }
        }
        for (i, r) in self.rows.iter().enumerate() {
            // The hairline, a half-gap above every row but the first.
            let line_y = r.y - HALF * d;
            if i > 0 && y >= line_y - HAIRLINE * d / 2.0 && y < line_y + HAIRLINE * d / 2.0 && x >= pad && x < w - pad {
                over(c, a, look().text, look().line * k);
                return;
            }
            if y < r.y || y >= r.y + l.h {
                continue;
            }
            let ly = y - r.y;
            let mid = |th: usize| (l.h - th as f32) / 2.0;
            if x < l.name_x {
                let py = ly - (l.h - pic) / 2.0;
                if x >= pad && (0.0..pic).contains(&py) {
                    self.paint_pic(&r.pic, x - pad, py, at.t, at.reduce, c, a, k);
                }
            } else if x < l.text_x || r.text.w == 0 {
                text_px(&r.name, x - l.name_x, ly - mid(r.name.h), c, a, k);
            } else {
                text_px(&r.text, x - l.text_x, ly - mid(r.text.h), c, a, k);
            }
            return;
        }
    }

    /// A plan's orb moves (unless it's still, or Reduce Motion is on).
    fn moving(&self, reduce: bool) -> bool {
        !reduce && self.rows.iter().any(|r| matches!(r.pic, PicView::Orb(_, e) if !e.still))
    }
}

/// A plan's orb: Panoram's orb in the plan's colours, with the plan's effects (Plans page).
#[allow(clippy::too_many_arguments)]
fn orb_px(dx: f32, dy: f32, r: f32, p: [[f32; 3]; 3], e: Effects, pulse: f32, t: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let [c0, col, c2] = p;
    let od = dx.hypot(dy);
    let base = ORB_R * d;
    // Behind: the glow.
    if e.glow > 0.0 {
        let gr = r * 1.55;
        if od < gr && od > r * 0.7 {
            let g = (1.0 - (od - r * 0.7) / (gr - r * 0.7)).clamp(0.0, 1.0);
            let kk = if e.breathe { 0.85 + 0.15 * pulse } else { 1.0 };
            over(c, a, mix(col, c0, 0.5), g * g * e.glow * kk * k);
        }
    }
    if e.ring {
        let ring = (0.5 * d + 0.5 - (od - base * 1.42).abs()).clamp(0.0, 1.0);
        if ring > 0.0 {
            over(c, a, c0, ring * (0.3 + 0.1 * pulse) * k);
        }
    }
    // Lights circling it, behind the orb when on the far side.
    let mut front = Vec::new();
    for i in 0..e.parts {
        let ang = t * 0.8 + i as f32 * std::f32::consts::TAU / e.parts as f32;
        let (ex, ey) = (ang.cos() * base * 1.75, ang.sin() * base * 0.5);
        let tl: f32 = -0.35;
        let (px, py) = (ex * tl.cos() - ey * tl.sin(), ex * tl.sin() + ey * tl.cos());
        let z = ang.sin();
        let s = (1.2 + 0.8 * (((i as f32 * 127.1 + 311.7).sin() * 43758.545).fract().abs())) * (1.0 + 0.25 * z) * d;
        if z < 0.0 {
            dot(dx - px, dy - py, s, c0, c, a, k);
        } else {
            front.push((px, py, s));
        }
    }
    // The orb: its rippling edge, the light colour sweeping round the rim, the shine top left.
    let th = dy.atan2(dx);
    let amp = if e.still { 0.0 } else { 0.018 };
    let pp = 0.4;
    let w = 0.5 * (2.0 * th + t * 0.9).sin() + (1.0 - pp) * (3.0 * th + t * 2.1).sin() + pp * (6.0 * th - t * 3.4).sin() + 0.25 * pp * (8.0 * th + t * 4.7).sin();
    let re = r * (1.0 + amp * w);
    let oc = (re - od + 0.5).clamp(0.0, 1.0);
    if oc > 0.0 {
        let u = 0.5 + 0.5 * (th + t * e.sweep).sin();
        let rel = (od / re.max(1.0)).min(1.0);
        let mut bc = mix(col, c0, smoothstep(0.2, 1.0, rel) * (0.35 + 0.65 * u));
        bc = mix(bc, c2, smoothstep(0.5, 1.0, rel) * 0.75 * (1.0 - u));
        let hd = (dx + 0.35 * r).hypot(dy + 0.4 * r) / (0.55 * r);
        bc = mix(bc, LIGHT, (1.0 - hd).max(0.0).powi(2) * 0.6);
        over(c, a, bc, oc * 0.97 * k);
    }
    for (px, py, s) in front {
        dot(dx - px, dy - py, s, c0, c, a, k);
    }
}

fn dot(dx: f32, dy: f32, s: f32, col: [f32; 3], c: &mut [f32; 3], a: &mut f32, k: f32) {
    let dd = dx.hypot(dy) / (s * 3.0);
    if dd < 1.0 {
        over(c, a, mix(col, LIGHT, 0.5), (1.0 - dd).powi(2) * 0.95 * k);
    }
}

/// What's left of the usage, as a ring round the orb: a faint full track, and an arc from the top,
/// clockwise, in the usage ring's colour (overlay.rs).
fn ring_px(dx: f32, dy: f32, r: f32, half: f32, f: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let od = dx.hypot(dy);
    let on = (half + 0.5 - (od - r).abs()).clamp(0.0, 1.0);
    if on <= 0.0 {
        return;
    }
    over(c, a, look().text, on * look().line * k);
    let mut ang = dx.atan2(-dy);
    if ang < 0.0 {
        ang += std::f32::consts::TAU;
    }
    if ang <= f * std::f32::consts::TAU {
        over(c, a, usage_colour(f), on * k);
    }
}

/// A clock face: the usage ring's track as its rim, and two hands in the text colour.
fn clock_px(dx: f32, dy: f32, min: u16, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let (r, half) = (RING_R * d, TRACK / 2.0 * d);
    let rim = (half + 0.5 - (dx.hypot(dy) - r).abs()).clamp(0.0, 1.0);
    if rim > 0.0 {
        over(c, a, look().text, rim * look().line * k);
    }
    let hand = |turn: f32, len: f32| -> f32 {
        // How close (dx, dy) is to the segment from the centre along `turn` (0 is 12 o'clock).
        let (ux, uy) = ((turn * std::f32::consts::TAU).sin(), -(turn * std::f32::consts::TAU).cos());
        let t = (dx * ux + dy * uy).clamp(0.0, len);
        (half + 0.5 - (dx - ux * t).hypot(dy - uy * t)).clamp(0.0, 1.0)
    };
    let (h, m) = (f32::from(min / 60 % 12), f32::from(min % 60));
    let on = hand((h + m / 60.0) / 12.0, r * 0.5).max(hand(m / 60.0, r * 0.78));
    if on > 0.0 {
        over(c, a, look().text, on * k);
    }
}

/// A stack of `n` tokens in the orb's material, lit from the top left.
fn tokens_px(dx: f32, dy: f32, n: u8, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let [c0, col, c2] = look().orb("token");
    let (rx, ry, h) = (12.5 * d, 5.2 * d, 3.6 * d);
    let shift = [0.0, 1.2, -0.8];
    // Bottom token first; the ones above cover it.
    for i in 0..n as usize {
        let (x, y) = (dx - shift[i] * d, dy - (7.0 * d - i as f32 * (h + 1.6 * d) - (3 - n) as f32 * 2.2 * d));
        // The side: between the top face and the same ellipse `h` lower.
        let ex = x / rx;
        if ex.abs() <= 1.0 {
            let half = ry * (1.0 - ex * ex).sqrt();
            if y >= 0.0 && y <= h + half {
                let shade = mix(mix(col, look().fill, 0.35), c0, (0.5 - ex * 0.5) * 0.4);
                over(c, a, shade, k);
            }
        }
        // The top face.
        let fd = (x / rx).hypot(y / ry);
        let face = ((1.0 - fd) * rx + 0.5).clamp(0.0, 1.0);
        if face > 0.0 {
            let u = 0.5 + 0.5 * (y.atan2(x) - 2.2).sin();
            let mut fc = mix(col, c0, (1.0 - fd) * 0.4 + 0.3 * u);
            fc = mix(fc, c2, 0.3 * (1.0 - u) * fd);
            let hl = ((x + rx * 0.4) / (rx * 0.6)).hypot((y + ry * 0.35) / (ry * 0.6));
            fc = mix(fc, LIGHT, (1.0 - hl).max(0.0) * 0.65);
            // The inset ring.
            let ring = (1.0 - ((fd - 0.66).abs() * rx / (0.6 * d))).clamp(0.0, 1.0);
            fc = mix(fc, mix(c0, LIGHT, 0.4), ring * 0.55);
            over(c, a, fc, face * k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offered_items_go_with_one_message() {
        offer(vec![
            Item { pic: Pic::Orb("pro".into()), lines: vec!["Pro".into(), "$20 a month".into(), "".into(), "x".into(), "y".into()] },
            Item { pic: Pic::Tokens(1), lines: vec![" ".into()] },
        ]);
        let got = take().expect("offered");
        assert_eq!(got.len(), 1, "an item with nothing to say is dropped");
        assert_eq!(got[0].lines, vec!["Pro", "$20 a month", "x", "y"], "every line kept");
        assert!(take().is_none(), "taken once");
    }

    fn pack(n: usize) -> Vec<Item> {
        (0..n).map(|i| Item { pic: Pic::Tokens(1), lines: vec![format!("Pack {i}"), "$5".into()] }).collect()
    }

    /// Scale, don't drop: up to FULL_ROWS at full size, more in compact rows, and only past what
    /// fits the bubble a "+N more" row, so no item goes unseen silently.
    #[test]
    fn long_lists_scale_instead_of_dropping() {
        let full = List::new(pack(FULL_ROWS), 1.0, 560.0, f32::INFINITY).unwrap();
        assert_eq!((full.rows.len(), full.pic, full.more.is_none()), (FULL_ROWS, PIC, true));
        let many = List::new(pack(12), 1.0, 560.0, f32::INFINITY).unwrap();
        assert_eq!((many.rows.len(), many.pic, many.more.is_none()), (12, ICON, true), "compact, all shown");
        let tight = List::new(pack(40), 1.0, 560.0, 400.0).unwrap();
        let (_, h) = tight.size();
        assert!(h <= 400.0, "fits: {h}");
        let shown = tight.rows.len();
        assert!(shown >= 3 && tight.more.is_some(), "{shown} rows and the rest counted");
        let full_tight = List::new(pack(4), 1.0, 560.0, 200.0).unwrap();
        assert_eq!((full_tight.rows.len(), full_tight.pic), (4, ICON), "too tall at full size: compact, not cut");
    }
}

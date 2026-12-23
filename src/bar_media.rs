//! What the bar shows besides words (plan part O): cards (cards.rs), the one audio player
//! (media.rs) and the room for a checkout (checkout.rs). Kept apart from overlay.rs, which draws
//! the bar, the orb and the words; the bar asks this for its size and for each pixel in its area.
//!
//! Under the bar's words, in this order:
//! - **Cards**: a 56 px picture (a plan's orb, the usage orb and ring, a pack's tokens, or the
//!   service's own picture, never cropped, with 6 px corners) and up to three lines beside it, in
//!   the bar's one size and weight. Two or more cards with Projord's own pictures (plans, packs)
//!   are one list instead: a faintly lighter panel with a row per card, each the same height,
//!   split by hairlines; a 48 px picture, the card's name in a column of its own, and its other
//!   lines in the next column, so names and prices line up.
//! - **The audio player**: the cover (or a default one when there's none) to the left; the title
//!   and who it's by; and the track, a single line with rounded ends whose played part fills
//!   smoothly as it plays. A video clip Pano plays (clip/) shows its picture above them, as wide
//!   as the player and at most 220 px tall, with the same rounded corners.
//! - **The checkout's room**: left empty (clear), with the checkout's own window in it.

use crate::cards::{Card, Fitted, Pic};
use crate::orb::usage_colour;
use crate::overlay::{layout, mix, over, smoothstep, TextBlock};

const PIC: f32 = 56.0;
const PIC_GAP: f32 = 14.0;
const ROW_GAP: f32 = 10.0;
/// Between the words above and this.
pub const TOP_GAP: f32 = 12.0;
const CORNER: f32 = 6.0;
const TRACK_H: f32 = 4.0;
const PLAYER_MIN_W: f32 = 300.0;
const TEXT_PX: f32 = 20.0;
const LINE: f32 = 28.0;
/// A video's picture is no taller than this (logical px).
const VIDEO_MAX_H: f32 = 220.0;
/// The list of cards (logical px): its picture, the panel's inner margin, the gap between the
/// picture and the names and between the names and the rest, between rows, and its corners.
const LIST_PIC: f32 = 48.0;
const LIST_PAD: f32 = 10.0;
const LIST_COL_GAP: f32 = 16.0;
const LIST_ROW_GAP: f32 = 8.0;
const LIST_CORNER: f32 = 12.0;
/// The orb's radius in a full-size picture (PIC); the rest of the picture is its glow.
const ORB_R: f32 = 16.0;
/// The clock before a usage line: the text's size, and half that before the words, the Plans
/// page's proportions (a 16 px glyph, 8 px gap).
const CLOCK_PX: f32 = TEXT_PX;
const CLOCK_GAP: f32 = TEXT_PX / 2.0;

/// The empty edge of a list's picture around its orb, at 1x: the panel's right padding adds it,
/// so the orbs on the left and the words on the right sit as far from the panel's sides.
fn orb_inset() -> f32 {
    (LIST_PIC - 2.0 * ORB_R * LIST_PIC / PIC) / 2.0
}

/// Highlight, body, rim, as on the Plans page (projord-accounts site/src/orbs.js).
fn palette(id: &str) -> [[f32; 3]; 3] {
    match id {
        "free" => [[226.0, 231.0, 238.0], [106.0, 114.0, 128.0], [176.0, 184.0, 198.0]],
        "plus" => [[160.0, 240.0, 190.0], [22.0, 178.0, 96.0], [150.0, 226.0, 220.0]],
        "max" => [[232.0, 200.0, 255.0], [132.0, 62.0, 236.0], [255.0, 168.0, 228.0]],
        "enterprise" => [[255.0, 240.0, 180.0], [222.0, 158.0, 20.0], [255.0, 210.0, 130.0]],
        "token" => [[248.0, 250.0, 253.0], [146.0, 156.0, 174.0], [168.0, 198.0, 255.0]],
        // Pro, and Pano's own blue.
        _ => [[112.0, 214.0, 255.0], [18.0, 104.0, 255.0], [196.0, 178.0, 255.0]],
    }
}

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
        Pic::Orb(id) => PicView::Orb(palette(&id), effects(&id)),
        Pic::Usage(f) => PicView::Usage(f.clamp(0.0, 1.0)),
        Pic::Tokens(n) => PicView::Tokens(n.clamp(1, 3)),
        Pic::Image(p) => PicView::Image(p.fit(size as usize)),
    }
}

enum PicView {
    Orb([[f32; 3]; 3], Effects),
    Usage(f32),
    Tokens(u8),
    Image(Fitted),
}

struct Row {
    pic: PicView,
    text: TextBlock,
    /// A line with the clock in front (cards::CLOCK), under `text`.
    clocked: Option<TextBlock>,
    y: f32,
    h: f32,
    /// In a list: the card's name, in its own column (`text` then holds the other lines).
    name: Option<TextBlock>,
}

impl Row {
    /// The lines' height together: `text` and the clocked line under it.
    fn detail_h(&self) -> f32 {
        (self.text.h + self.clocked.as_ref().map_or(0, |b| b.h)) as f32
    }

    fn detail_w(&self, d: f32) -> f32 {
        let clocked = self.clocked.as_ref().map_or(0.0, |b| (CLOCK_PX + CLOCK_GAP) * d + b.w as f32);
        (self.text.w as f32).max(clocked)
    }

    /// A pixel of the lines, from their top left.
    fn detail_px(&self, x: f32, y: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let th = self.text.h as f32;
        if y < th {
            text_px(&self.text, x, y, c, a, k);
        } else if let Some(b) = &self.clocked {
            let (icon, y) = (CLOCK_PX * d, y - th);
            if x < icon {
                // On the first line, centred in it.
                clock_px(x, y - (LINE * d - icon) / 2.0, icon, c, a, k);
            } else {
                text_px(b, x - icon - CLOCK_GAP * d, y, c, a, k);
            }
        }
    }
}

/// A card's lines laid out: the plain ones in one block, and the one behind the clock (its marker
/// taken off) in its own, narrower by the clock.
fn lay_lines(lines: &[String], d: f32, w: f32) -> (TextBlock, Option<TextBlock>) {
    let clock = crate::cards::CLOCK;
    let plain: Vec<(&str, bool, usize)> = lines.iter().filter(|l| !l.starts_with(clock)).map(|l| (l.as_str(), false, 1)).collect();
    let text = layout(&plain, TEXT_PX * d, LINE * d, w, &[]);
    let clocked = lines.iter().find_map(|l| l.strip_prefix(clock)).map(|l| {
        let w = (w - (CLOCK_PX + CLOCK_GAP) * d).max(40.0 * d);
        layout(&[(l, false, 1)], TEXT_PX * d, LINE * d, w, &[])
    });
    (text, clocked)
}

/// Where a list's columns are (pixels from the cards' top left).
#[derive(Clone, Copy)]
struct List {
    pic_x: f32,
    pic: f32,
    name_x: f32,
    text_x: f32,
}

struct Player {
    cover: Option<Fitted>,
    text: TextBlock,
    /// The track's place in the player (left, top, width), in pixels from the row's corner.
    track: (f32, f32, f32),
    h: f32,
    now: crate::media::Now,
    /// A video's picture above the row, and the height it takes (0 without one).
    video: Option<Video>,
    top: f32,
}

/// A video clip's picture: its box and the latest frame fitted into it.
struct Video {
    w: f32,
    h: f32,
    frame: Option<Fitted>,
    version: u64,
}

/// Cards, the player and the checkout's room, laid out at the bar's scale.
#[derive(Default)]
pub(crate) struct Media {
    dpi: f32,
    rows: Vec<Row>,
    cards_h: f32,
    cards_w: f32,
    list: Option<List>,
    /// The list's panel is at least this wide: the bubble's inside, so its margins are even.
    pub fill_w: f32,
    player: Option<Player>,
    player_version: u64,
    checkout: bool,
    pub reduce: bool,
    /// A payment card from Projord Wallet (paycard.rs), above the cards, with its message.
    pay: Option<crate::paycard::Shown>,
}

impl Media {
    /// The cards that go with a new message (None takes them down). `max_w` is the room for
    /// cards beside the bar's orb, `list_w` for a list, which spans the bubble.
    pub fn set_cards(&mut self, cards: Option<Vec<Card>>, dpi: f32, max_w: f32, list_w: f32) {
        self.dpi = dpi;
        self.rows.clear();
        self.cards_h = 0.0;
        self.cards_w = 0.0;
        self.list = None;
        self.pay = crate::paycard::take().map(|f| crate::paycard::Shown::new(&f, dpi));
        let Some(cards) = cards else { return };
        if cards.len() > 1 && cards.iter().all(|c| !matches!(c.pic, Pic::Image(_))) {
            self.set_list(cards, dpi, list_w);
            return;
        }
        let (pic, gap) = (PIC * dpi, PIC_GAP * dpi);
        let text_w = (max_w - pic - gap).max(80.0 * dpi);
        let mut y = 0.0;
        for c in cards {
            let (text, clocked) = lay_lines(&c.lines, dpi, text_w);
            let mut row = Row { pic: pic_view(c.pic, pic), text, clocked, y, h: 0.0, name: None };
            row.h = row.detail_h().max(pic);
            self.cards_w = self.cards_w.max(pic + gap + row.detail_w(dpi));
            y += row.h + ROW_GAP * dpi;
            self.rows.push(row);
        }
        self.cards_h = (y - ROW_GAP * dpi).max(0.0);
    }

    /// Cards as one list: every row the same height, names in one column, the rest in the next,
    /// and everything in a row centred on its middle. The panel's padding is LIST_PAD on every
    /// side, plus the orbs' own empty edge on the right, so the words sit as far from the right
    /// side as the orbs from the left. Too narrow, the lines wrap (more rows' height, never less
    /// copy).
    fn set_list(&mut self, cards: Vec<Card>, dpi: f32, max_w: f32) {
        let (pad, pic, gap, col_gap) = (LIST_PAD * dpi, LIST_PIC * dpi, PIC_GAP * dpi, LIST_COL_GAP * dpi);
        let right = pad + orb_inset() * dpi;
        let name_x = pad + pic + gap;
        let names: Vec<TextBlock> = cards.iter().map(|c| layout(&[(c.lines[0].as_str(), false, 1)], TEXT_PX * dpi, LINE * dpi, max_w * 0.4, &[])).collect();
        let text_x = name_x + names.iter().map(|n| n.w as f32).fold(0.0, f32::max) + col_gap;
        let text_w = (max_w - text_x - right).max(80.0 * dpi);
        let mut rows: Vec<Row> = cards
            .into_iter()
            .zip(names)
            .map(|(c, name)| {
                let (text, clocked) = lay_lines(&c.lines[1..], dpi, text_w);
                Row { pic: pic_view(c.pic, pic), text, clocked, y: 0.0, h: 0.0, name: Some(name) }
            })
            .collect();
        let h = rows.iter().map(|r| r.detail_h().max(r.name.as_ref().map_or(0.0, |n| n.h as f32))).fold(pic, f32::max);
        let widest = rows.iter().map(|r| r.detail_w(dpi)).fold(0.0, f32::max);
        let mut y = pad;
        for r in &mut rows {
            (r.y, r.h) = (y, h);
            y += h + LIST_ROW_GAP * dpi;
        }
        self.rows = rows;
        self.cards_h = y - LIST_ROW_GAP * dpi + pad;
        self.cards_w = text_x + widest + right;
        self.list = Some(List { pic_x: pad, pic, name_x, text_x });
    }

    /// Whether the cards are a list, which spans the bubble instead of sitting beside its orb.
    pub fn is_list(&self) -> bool {
        self.list.is_some()
    }

    pub fn has_cards(&self) -> bool {
        !self.rows.is_empty() || self.pay.is_some()
    }

    /// The payment card's room at the top, with the gap under it (0 without one).
    fn pay_h(&self) -> f32 {
        self.pay.as_ref().map_or(0.0, |p| p.box_h + ROW_GAP * self.dpi)
    }

    /// Takes in the latest player and checkout state. Returns whether the size may have changed.
    pub fn sync(&mut self, dpi: f32, max_w: f32) -> bool {
        self.dpi = dpi;
        if let Some(p) = self.pay.as_mut() {
            p.frame(self.reduce);
        }
        let mut changed = false;
        let checkout = crate::checkout::is_open();
        if checkout != self.checkout {
            self.checkout = checkout;
            changed = true;
        }
        match crate::media::shown() {
            Some((now, v)) if v != self.player_version => {
                self.player_version = v;
                let (pic, gap) = (PIC * dpi, PIC_GAP * dpi);
                let text_w = (max_w - pic - gap).max(80.0 * dpi);
                let title = if now.title.trim().is_empty() { crate::media::app_name(&now.app) } else { now.title.clone() };
                let mut lines: Vec<(&str, bool, usize)> = vec![(title.as_str(), false, 1)];
                if !now.artist.trim().is_empty() {
                    lines.push((now.artist.as_str(), false, 1));
                }
                let text = layout(&lines, TEXT_PX * dpi, LINE * dpi, text_w, &[]);
                let w = (text.w as f32).max(PLAYER_MIN_W * dpi - pic - gap).min(text_w);
                let track_y = (text.h as f32 + 8.0 * dpi).max(pic - TRACK_H * dpi - 4.0 * dpi);
                let h = pic.max(track_y + TRACK_H * dpi);
                let cover = now.cover.as_ref().map(|p| p.fit(pic as usize));
                // A video's box: the player's width, the video's shape, no taller than VIDEO_MAX_H.
                let video = crate::clip::state().and_then(|c| c.video).filter(|(vw, vh)| *vw > 0 && *vh > 0).map(|(vw, vh)| {
                    let full = pic + gap + w;
                    let (mut bw, mut bh) = (full, full * vh as f32 / vw as f32);
                    if bh > VIDEO_MAX_H * dpi {
                        bh = VIDEO_MAX_H * dpi;
                        bw = bh * vw as f32 / vh as f32;
                    }
                    let (bw, bh) = (bw.floor(), bh.floor());
                    // The frame already showing carries over a relayout.
                    let old = self.player.as_mut().and_then(|p| p.video.take()).filter(|v| v.w == bw && v.h == bh);
                    old.unwrap_or(Video { w: bw, h: bh, frame: None, version: 0 })
                });
                let top = video.as_ref().map_or(0.0, |v| v.h + ROW_GAP * dpi);
                self.player = Some(Player { cover, text, track: (pic + gap, track_y, w), h: h + top, now, video, top });
                changed = true;
            }
            Some(_) => {}
            None => {
                if self.player.take().is_some() {
                    changed = true;
                }
                self.player_version = 0;
            }
        }
        // A new picture from the video: fitted into its box now, drawn on the next frame.
        if let Some(v) = self.player.as_mut().and_then(|p| p.video.as_mut()) {
            if let Some((pic, version)) = crate::clip::frame().filter(|(_, n)| *n != v.version) {
                v.frame = Some(pic.fit(v.w.max(v.h) as usize));
                v.version = version;
            }
        }
        changed
    }

    /// Whether the bar should stay up for it (a player or a checkout), whatever else expires.
    pub fn holds(&self) -> bool {
        self.player.is_some() || self.checkout
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.player.is_none() && !self.checkout && self.pay.is_none()
    }

    fn player_y(&self) -> f32 {
        if self.rows.is_empty() { 0.0 } else { self.cards_h + ROW_GAP * self.dpi }
    }

    fn checkout_y(&self) -> f32 {
        let y = self.player_y();
        match &self.player {
            Some(p) => y + p.h + ROW_GAP * self.dpi,
            None => y,
        }
    }

    /// Its size in pixels (0, 0 when empty).
    pub fn size(&self) -> (f32, f32) {
        if self.is_empty() {
            return (0.0, 0.0);
        }
        let d = self.dpi;
        let mut w = self.cards_w;
        if let Some(p) = &self.player {
            w = w.max(p.track.0 + p.track.2);
            if let Some(v) = &p.video {
                w = w.max(v.w);
            }
        }
        let mut h = self.checkout_y();
        if self.checkout {
            w = w.max(crate::checkout::WIDTH * d);
            h += crate::checkout::HEIGHT * d;
        } else {
            h -= if self.player.is_some() || !self.rows.is_empty() { ROW_GAP * d } else { 0.0 };
        }
        if let Some(p) = &self.pay {
            w = w.max(p.box_w);
            h = if h > 0.0 || self.checkout { h + self.pay_h() } else { p.box_h };
        }
        (w, h.max(0.0))
    }

    /// The checkout's room, from the media area's top left (x, y, w, h).
    pub fn checkout_room(&self) -> Option<(f32, f32, f32, f32)> {
        self.checkout.then(|| (0.0, self.pay_h() + self.checkout_y(), crate::checkout::WIDTH * self.dpi, crate::checkout::HEIGHT * self.dpi))
    }

    /// Whether the next frame looks different: a moving orb, or a playing track.
    pub fn animating(&self) -> bool {
        let orbs = !self.reduce && self.rows.iter().any(|r| matches!(r.pic, PicView::Orb(_, e) if !e.still));
        orbs || self.player.as_ref().is_some_and(|p| p.now.playing) || self.pay.as_ref().is_some_and(|p| p.animating(self.reduce))
    }

    /// Whether a point (from the media area's top left) is in the checkout's room: drawn clear,
    /// so the checkout's window shows and takes clicks there.
    pub fn in_checkout(&self, x: f32, y: f32) -> bool {
        self.checkout_room().is_some_and(|(rx, ry, rw, rh)| x >= rx && y >= ry && x < rx + rw && y < ry + rh)
    }

    /// Draws the pixel at (x, y) from the media area's top left over `c`/`a`, at opacity `k`.
    pub fn paint(&self, x: f32, y: f32, t: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        // The payment card first, at the top; everything else is below it.
        let y = match &self.pay {
            Some(p) if y >= 0.0 && y < p.box_h => {
                if x >= 0.0 && x < p.box_w {
                    p.paint(x, y, c, a, k);
                }
                return;
            }
            Some(_) => y - self.pay_h(),
            None => y,
        };
        if x < 0.0 || y < 0.0 {
            return;
        }
        let d = self.dpi;
        if let Some(l) = self.list {
            if y < self.cards_h {
                self.paint_list(l, x, y, t, c, a, k);
                return;
            }
        }
        let pic = PIC * d;
        for r in &self.rows {
            if y < r.y || y >= r.y + r.h {
                continue;
            }
            let ly = y - r.y;
            if x < pic {
                let py = ly - (r.h - pic) / 2.0;
                if (0.0..pic).contains(&py) {
                    self.paint_pic(&r.pic, x, py, t, c, a, k);
                }
            } else {
                r.detail_px(x - pic - PIC_GAP * d, ly - ((r.h - r.detail_h()) / 2.0).max(0.0), d, c, a, k);
            }
            return;
        }
        if let Some(p) = &self.player {
            let py = y - self.player_y();
            if let Some(v) = p.video.as_ref().filter(|_| (0.0..p.top).contains(&py)) {
                if let Some(f) = &v.frame {
                    video_px(f, x, py, v.w, v.h, d, c, a, k);
                }
                return;
            }
            let py = py - p.top;
            if (0.0..p.h - p.top).contains(&py) {
                if x < pic {
                    match &p.cover {
                        Some(f) => image_px(f, x, py, pic, d, c, a, k),
                        None => default_cover(x, py, pic, d, c, a, k),
                    }
                } else {
                    text_px(&p.text, x - p.track.0, py, c, a, k);
                    let (tx, ty, tw) = p.track;
                    let frac = p.now.fraction();
                    track_px(x - tx, py - ty, tw, TRACK_H * d, frac, c, a, k);
                }
            }
        }
    }

    /// A pixel of the list: the panel, the hairlines between rows, and each row's picture, name
    /// and lines.
    #[allow(clippy::too_many_arguments)]
    fn paint_list(&self, l: List, x: f32, y: f32, t: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let (w, h) = (self.cards_w.max(self.fill_w), self.cards_h);
        let edge = (rounded(x, y, w, h, LIST_CORNER * d) + 0.5).clamp(0.0, 1.0);
        if edge <= 0.0 {
            return;
        }
        over(c, a, [255.0; 3], 0.06 * edge * k);
        let pad = LIST_PAD * d;
        for (i, r) in self.rows.iter().enumerate() {
            // The hairline in the gap above every row but the first.
            let line_y = r.y - LIST_ROW_GAP * d / 2.0;
            if i > 0 && y >= line_y - 0.5 * d && y < line_y + 0.5 * d && x >= pad && x < w - pad {
                over(c, a, [255.0; 3], 0.12 * k);
                return;
            }
            if y < r.y || y >= r.y + r.h {
                continue;
            }
            let ly = y - r.y;
            if x < l.name_x {
                // The picture, drawn at its full size and scaled down to the list's.
                let s = l.pic / (PIC * d);
                let py = ly - (r.h - l.pic) / 2.0;
                if x >= l.pic_x && (0.0..l.pic).contains(&py) {
                    self.paint_pic(&r.pic, (x - l.pic_x) / s, py / s, t, c, a, k);
                }
            } else if x < l.text_x {
                if let Some(n) = &r.name {
                    text_px(n, x - l.name_x, ly - (r.h - n.h as f32) / 2.0, c, a, k);
                }
            } else {
                r.detail_px(x - l.text_x, ly - (r.h - r.detail_h()) / 2.0, d, c, a, k);
            }
            return;
        }
    }

    fn paint_pic(&self, pic: &PicView, x: f32, y: f32, t: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let size = PIC * d;
        let (cx, cy) = (size / 2.0, size / 2.0 - d);
        match pic {
            PicView::Image(f) => image_px(f, x, y, size, d, c, a, k),
            PicView::Orb(p, e) => {
                let t = if e.still || self.reduce { 2.0 } else { t };
                let pulse = if e.breathe && !self.reduce { (std::f32::consts::TAU * t / 1.6).sin() } else { 0.0 };
                orb_px(x - cx, y - cy, ORB_R * d * (1.0 + 0.07 * pulse), *p, *e, pulse, t, d, c, a, k);
            }
            PicView::Usage(f) => {
                let blue = palette("pro");
                orb_px(x - cx, y - cy, 16.0 * d * 0.83, blue, Effects { still: true, sweep: 0.8, ..Default::default() }, 0.0, 2.0, d, c, a, k);
                ring_px(x - cx, y - cy, 21.0 * d, 1.5 * d, *f, c, a, k);
            }
            PicView::Tokens(n) => tokens_px(x - cx, y - cy - 4.0 * d, *n, d, c, a, k),
        }
    }
}

/// A text block's pixel, white.
fn text_px(b: &TextBlock, x: f32, y: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    if x < 0.0 || y < 0.0 || x as usize >= b.w || y as usize >= b.h {
        return;
    }
    let m = b.alpha[y as usize * b.w + x as usize];
    if m > 0 {
        over(c, a, [255.0; 3], m as f32 / 255.0 * k);
    }
}

/// Projord's clock glyph (pa-launch site/src/glyphs.js: a circle at 12,12 of radius 10 and the
/// hands "M12 6v6l4 2", on a 24-unit square, stroke 2, round ends), `size` px square, white.
fn clock_px(x: f32, y: f32, size: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let u = 24.0 / size;
    let (px, py) = (x * u, y * u);
    if !(-1.0..25.0).contains(&px) || !(-1.0..25.0).contains(&py) {
        return;
    }
    let seg = |ax: f32, ay: f32, bx: f32, by: f32| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (px - ax - t * dx).hypot(py - ay - t * dy)
    };
    let dist = ((px - 12.0).hypot(py - 12.0) - 10.0).abs().min(seg(12.0, 6.0, 12.0, 12.0)).min(seg(12.0, 12.0, 16.0, 14.0));
    // Half the stroke (1 unit) less the distance, in pixels, anti-aliased.
    let cover = ((1.0 - dist) / u + 0.5).clamp(0.0, 1.0);
    if cover > 0.0 {
        over(c, a, [255.0; 3], cover * k);
    }
}

/// How far inside a rounded square of `size` with corner `r` a point is (positive inside).
fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
    let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
    -(qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r)
}

/// A picture, centred in the square, uncropped, with rounded corners.
fn image_px(f: &Fitted, x: f32, y: f32, size: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let (ox, oy) = ((size - f.w as f32) / 2.0, (size - f.h as f32) / 2.0);
    let (ix, iy) = (x - ox, y - oy);
    if ix < 0.0 || iy < 0.0 || ix as usize >= f.w || iy as usize >= f.h {
        return;
    }
    let edge = (rounded(ix, iy, f.w as f32, f.h as f32, CORNER * d) + 0.5).clamp(0.0, 1.0);
    let p = f.px[iy as usize * f.w + ix as usize];
    if p[3] > 0.0 {
        let col = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
        over(c, a, col, p[3] * edge * k);
    }
}

/// A video frame, centred in its box, with rounded corners; black where the frame doesn't reach.
fn video_px(f: &Fitted, x: f32, y: f32, bw: f32, bh: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    if x < 0.0 || y < 0.0 || x >= bw || y >= bh {
        return;
    }
    let edge = (rounded(x, y, bw, bh, CORNER * d) + 0.5).clamp(0.0, 1.0);
    if edge <= 0.0 {
        return;
    }
    let (ox, oy) = ((bw - f.w as f32) / 2.0, (bh - f.h as f32) / 2.0);
    let (ix, iy) = (x - ox, y - oy);
    let col = if ix < 0.0 || iy < 0.0 || ix as usize >= f.w || iy as usize >= f.h {
        [0.0; 3]
    } else {
        let p = f.px[iy as usize * f.w + ix as usize];
        if p[3] > 0.0 { [p[0] / p[3], p[1] / p[3], p[2] / p[3]] } else { [0.0; 3] }
    };
    over(c, a, col, edge * k);
}

/// The cover when there's none: a rounded square in Pano's blue with a soft light, and two notes'
/// worth of shape (a circle and its stem) in white.
fn default_cover(x: f32, y: f32, size: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let edge = (rounded(x, y, size, size, CORNER * d) + 0.5).clamp(0.0, 1.0);
    if edge <= 0.0 {
        return;
    }
    let [c0, col, c2] = palette("pro");
    let u = ((x + y) / (2.0 * size)).clamp(0.0, 1.0);
    let mut bg = mix(mix(c0, col, 0.35 + 0.5 * u), c2, 0.25 * (1.0 - u));
    let hl = ((x - size * 0.3).hypot(y - size * 0.25) / (size * 0.5)).min(1.0);
    bg = mix(bg, [255.0; 3], (1.0 - hl).powi(2) * 0.35);
    over(c, a, bg, edge * k);
    // A note: a round head and a stem.
    let (hx, hy, hr) = (size * 0.42, size * 0.66, size * 0.12);
    let head = (hr - (x - hx).hypot((y - hy) * 1.25) + 0.5).clamp(0.0, 1.0);
    let sx = hx + hr - 1.0 * d;
    let stem = if y > size * 0.26 && y < hy && (x - sx).abs() < 1.5 * d { 1.0 } else { 0.0 };
    let flag = if y > size * 0.26 && y < size * 0.36 && x > sx && x < sx + size * 0.16 - (y - size * 0.26) * 0.6 { 1.0 } else { 0.0 };
    let m = head.max(stem).max(flag);
    if m > 0.0 {
        over(c, a, [255.0; 3], m * 0.92 * edge * k);
    }
}

/// The track: a rounded line; the played part white, the rest faint.
fn track_px(x: f32, y: f32, w: f32, h: f32, frac: Option<f32>, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let r = h / 2.0;
    let (cy, cx) = (y - r, x.clamp(r, (w - r).max(r)));
    let dist = (x - cx).hypot(cy);
    let cover = (r + 0.5 - dist).clamp(0.0, 1.0);
    if cover <= 0.0 {
        return;
    }
    over(c, a, [255.0; 3], 0.22 * cover * k);
    // Unknown length: the whole line faint; known: filled up to where it is, smoothly (the edge is
    // anti-aliased at fractions of a pixel).
    if let Some(f) = frac {
        let end = f * w;
        let fill = (end - x + 0.5).clamp(0.0, 1.0);
        if fill > 0.0 && end > 0.5 {
            over(c, a, [255.0; 3], 0.95 * cover * fill * k);
        }
    }
}

/// A plan's orb: Panoram's orb in the plan's colours, with the plan's effects (Plans page).
#[allow(clippy::too_many_arguments)]
fn orb_px(dx: f32, dy: f32, r: f32, p: [[f32; 3]; 3], e: Effects, pulse: f32, t: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let [c0, col, c2] = p;
    let od = dx.hypot(dy);
    let base = 16.0 * d;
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
        bc = mix(bc, [255.0; 3], (1.0 - hd).max(0.0).powi(2) * 0.6);
        over(c, a, bc, oc * 0.97 * k);
    }
    for (px, py, s) in front {
        dot(dx - px, dy - py, s, c0, c, a, k);
    }
}

fn dot(dx: f32, dy: f32, s: f32, col: [f32; 3], c: &mut [f32; 3], a: &mut f32, k: f32) {
    let dd = dx.hypot(dy) / (s * 3.0);
    if dd < 1.0 {
        over(c, a, mix(col, [255.0; 3], 0.5), (1.0 - dd).powi(2) * 0.95 * k);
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
    over(c, a, [255.0; 3], on * 0.14 * k);
    let mut ang = dx.atan2(-dy);
    if ang < 0.0 {
        ang += std::f32::consts::TAU;
    }
    if ang <= f * std::f32::consts::TAU {
        over(c, a, usage_colour(f), on * k);
    }
}

/// A stack of `n` tokens in the orb's material, lit from the top left.
fn tokens_px(dx: f32, dy: f32, n: u8, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let [c0, col, c2] = palette("token");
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
                let shade = mix(mix(col, [11.0, 12.0, 15.0], 0.35), c0, (0.5 - ex * 0.5) * 0.4);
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
            fc = mix(fc, [255.0; 3], (1.0 - hl).max(0.0) * 0.65);
            // The inset ring.
            let ring = (1.0 - ((fd - 0.66).abs() * rx / (0.6 * d))).clamp(0.0, 1.0);
            fc = mix(fc, mix(c0, [255.0; 3], 0.4), ring * 0.55);
            over(c, a, fc, face * k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::Card;

    #[test]
    fn cards_and_player_take_room() {
        let mut m = Media::default();
        assert_eq!(m.size(), (0.0, 0.0));
        m.set_cards(Some(vec![Card { pic: Pic::Orb("pro".into()), lines: vec!["Pro".into(), "$20 a month".into()] }, Card { pic: Pic::Tokens(2), lines: vec!["$10 pack".into()] }]), 1.0, 560.0, 560.0);
        let (w, h) = m.size();
        assert!(w > LIST_PIC + PIC_GAP && w <= 560.0, "{w}");
        // Two cards are one list: two rows of the picture's height, the gap and the margins.
        assert_eq!(h, LIST_PAD * 2.0 + LIST_PIC * 2.0 + LIST_ROW_GAP);
        assert!(m.animating(), "Pro's orb breathes");
        m.reduce = true;
        assert!(!m.animating());
        m.set_cards(None, 1.0, 560.0, 560.0);
        assert!(m.is_empty());
    }

    /// Plans in a list: every row the same height, whatever its lines, and the names and the
    /// rest each in one column.
    #[test]
    fn a_list_of_plans_is_even() {
        let mut m = Media::default();
        let card = |id: &str, lines: &[&str]| Card { pic: Pic::Orb(id.into()), lines: lines.iter().map(|l| l.to_string()).collect() };
        m.set_cards(
            Some(vec![
                card("free", &["Free", "Costs nothing"]),
                card("pro", &["Pro", "$20 a month, or $200 a year", "\u{E000}7\u{d7} Free's monthly usage"]),
                card("enterprise", &["Enterprise", "Priced for your team"]),
            ]),
            1.0,
            560.0,
            560.0,
        );
        let l = m.list.expect("a list");
        assert!(m.rows.iter().all(|r| r.h == m.rows[0].h), "even rows");
        assert_eq!(m.rows[0].h, 2.0 * LINE, "two lines tall");
        assert!(l.text_x > l.name_x + m.rows[2].name.as_ref().unwrap().w as f32, "the names' column fits the longest");
        let (w, h) = m.size();
        assert!(w <= 560.0 && h < 3.0 * 3.0 * LINE, "{w} x {h}");
        // The panel is faintly lit; its corner is clear; the hairline sits between rows.
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(w - 2.0, h / 2.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.03 && a < 0.1, "{a}");
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(0.5, 0.5, 1.0, &mut c, &mut a, 1.0);
        assert!(a < 0.01, "{a}");
        // The orb is drawn in its smaller square.
        let r = &m.rows[1];
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(l.pic_x + l.pic / 2.0, r.y + r.h / 2.0 - 1.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.9, "{a}");
        // The name and the lines are centred on the row's middle, like the orb.
        let n = r.name.as_ref().unwrap();
        let rows_px = |b: &TextBlock| (0..b.h).filter(|y| b.alpha[y * b.w..(y + 1) * b.w].iter().any(|&v| v > 0)).collect::<Vec<_>>();
        let ink = rows_px(n);
        let name_mid = (r.h - n.h as f32) / 2.0 + (ink[0] + ink[ink.len() - 1]) as f32 / 2.0;
        assert!((name_mid - r.h / 2.0).abs() < 3.0, "name centred: {name_mid} of {}", r.h);
        assert_eq!(r.detail_h(), r.h, "two lines fill the row, centred");
        // The usage line has the clock in front, on its line's middle; the words after it.
        assert!(r.clocked.is_some() && r.text.h as f32 == LINE);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        // The clock's rim at its left, halfway down the second line.
        m.paint(l.text_x + CLOCK_PX * 2.0 / 24.0 + 0.5, r.y + LINE + LINE / 2.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.5, "clock {a}");
        // The words end as far from the panel's right side as the orbs start from its left.
        let widest = m.rows.iter().map(|r| r.detail_w(1.0)).fold(0.0, f32::max);
        assert!((w - (l.text_x + widest) - (LIST_PAD + orb_inset())).abs() < 1e-3);
        assert_eq!(l.pic_x + orb_inset(), LIST_PAD + orb_inset());
        // Stretched to fill the bubble, the panel reaches the new width.
        m.fill_w = w + 40.0;
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(w + 30.0, h / 2.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.03, "{a}");
        let _ = c;
    }

    /// The clock glyph: its rim and hands drawn, its face between them clear.
    #[test]
    fn the_clock_is_drawn() {
        let at = |x: f32, y: f32| {
            let (mut c, mut a) = ([0.0; 3], 0.0);
            clock_px(x, y, 24.0, &mut c, &mut a, 1.0);
            a
        };
        assert!(at(12.5, 2.5) > 0.9, "rim");
        assert!(at(12.5, 9.5) > 0.9, "hour hand");
        assert!(at(14.5, 13.5) > 0.5, "minute hand");
        assert!(at(7.5, 12.5) < 0.01, "face");
        assert!(at(30.0, 12.0) == 0.0, "outside");
    }

    #[test]
    fn draws_an_orb_and_a_card() {
        let mut m = Media::default();
        m.set_cards(Some(vec![Card { pic: Pic::Orb("max".into()), lines: vec!["Max".into()] }]), 1.0, 560.0, 560.0);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(28.0, 27.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.9, "the orb's middle is solid");
        let (mut c2, mut a2) = ([0.0; 3], 0.0);
        m.paint(2.0, 2.0, 1.0, &mut c2, &mut a2, 1.0);
        assert!(a2 < 0.05, "the picture's corner is clear");
    }

    #[test]
    fn the_track_fills_to_where_it_is() {
        let (mut c, mut a) = ([0.0; 3], 0.0);
        track_px(10.0, 2.0, 100.0, 4.0, Some(0.5), &mut c, &mut a, 1.0);
        let played = a;
        let (mut c, mut a) = ([0.0; 3], 0.0);
        track_px(90.0, 2.0, 100.0, 4.0, Some(0.5), &mut c, &mut a, 1.0);
        assert!(played > a + 0.5, "played {played}, ahead {a}");
        let _ = c;
    }
}

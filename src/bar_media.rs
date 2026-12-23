//! What the bar shows besides words (plan part O): cards (cards.rs), the one audio player
//! (media.rs) and the room for a checkout (checkout.rs). Kept apart from overlay.rs, which draws
//! the bar, the orb and the words; the bar asks this for its size and for each pixel in its area.
//!
//! Everything here is built from the bubble's one style set (bar_style.rs): under the words, a
//! GAP apart, in this order:
//! - **Projord Wallet's card** (paycard.rs), centred in the bubble.
//! - **Cards**, in a panel (the faintly lighter rounded box, PAD inside, spanning the bubble PAD
//!   from both its sides): a row per card, every
//!   row the same height, GAP apart with a hairline in the middle. Each row is the one row layout:
//!   the picture (a plan's orb, the usage orb and ring, a pack's tokens, or the service's own
//!   picture, never cropped), the card's name in a column of its own and its other lines in the
//!   next, GAP apart, everything centred on the row's middle, so names and prices line up.
//! - **The audio player**, in a panel too: the cover (or a default one when there's none), the
//!   title and who it's by, and the track under them, a line with rounded ends whose played part
//!   fills smoothly as it plays. A video clip Pano plays (clip/) shows its picture above them, as
//!   wide as the row and at most VIDEO_MAX_H tall, with the one corner.
//! - **A timer** (exact/timer.rs), in a panel too: the time left as a clock over its label, or
//!   "Timer" without one (with "+2" when two more run), and the track under them, full when it starts and emptying as it
//!   runs. Only the next to end shows; it stays up while any runs.
//! - **The checkout's room**: left empty (clear), with the checkout's own window in it.

use crate::bar_style::{
    corner_for, look, BLOCK_W, CHECKOUT_H, CHECKOUT_W, CORNER, GAP, HAIRLINE, HALF, LINE, MIN_TEXT_W, ORB_R, PAD, PIC, RING_R, TEXT_PX, TRACK,
    VIDEO_MAX_H,
};
use crate::cards::{Card, Fitted, Pic};
use crate::orb::usage_colour;
use crate::overlay::{layout, mix, over, smoothstep, TextBlock};

/// How long the bar keeps drawing after a timer's clock changes: a frame or two.
const TICK_DRAW: std::time::Duration = std::time::Duration::from_millis(120);

/// The widest a card's name gets, of the room there is, so its other lines keep the most.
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
    }
}

enum PicView {
    Orb([[f32; 3]; 3], Effects),
    Usage(f32),
    Tokens(u8),
    Image(Fitted),
}

/// A card's row, in the panel (pixels from the panel's top left).
struct Row {
    pic: PicView,
    name: TextBlock,
    /// The card's other lines (empty when it has none).
    text: TextBlock,
    y: f32,
}

/// The one row layout's columns, from the panel's left edge, and every row's height.
#[derive(Clone, Copy, Default)]
struct Columns {
    name_x: f32,
    text_x: f32,
    h: f32,
}

struct Player {
    cover: Option<Fitted>,
    text: TextBlock,
    /// The row's height (the picture's, or the words and track's when taller), and the words'
    /// and the track's tops within it.
    row_h: f32,
    text_y: f32,
    track_y: f32,
    /// The words' and track's width.
    w: f32,
    now: crate::media::Now,
    /// A video's picture above the row (with the gap under it), and the height it takes (0
    /// without one).
    video: Option<Video>,
    top: f32,
}

impl Player {
    /// The panel's size round it.
    fn size(&self, d: f32) -> (f32, f32) {
        let inner = (PIC + GAP) * d + self.w;
        (inner.max(self.video.as_ref().map_or(0.0, |v| v.w)) + 2.0 * PAD * d, self.top + self.row_h + 2.0 * PAD * d)
    }
}

/// A timer's panel (exact/timer.rs): its words, the track under them, and when it ends.
struct TimerView {
    text: TextBlock,
    /// The words' and track's width, the panel's size, and the track's top within its inside.
    w: f32,
    h: f32,
    track_y: f32,
    ends: std::time::Instant,
    total: std::time::Duration,
    /// What the words say (the clock, how many more, the language): laid out again when it changes.
    key: (String, usize, &'static str, Option<String>),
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
    cols: Columns,
    /// The cards' panel (0 x 0 without cards).
    cards_w: f32,
    cards_h: f32,
    player: Option<Player>,
    player_version: u64,
    checkout: bool,
    timer: Option<TimerView>,
    /// When the timer's words last changed: drawn again then (once a second while it runs).
    timer_ticked: Option<std::time::Instant>,
    pub reduce: bool,
    /// A payment card from Projord Wallet (paycard.rs), above the cards, with its message.
    pay: Option<crate::paycard::Shown>,
    /// The room across the bubble inside its padding: panels stretch to it, so they span the
    /// bubble with the same padding on both sides.
    pub fill_w: f32,
}

/// One block under the words: where it starts (y) and its size.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Block {
    Pay,
    Cards,
    Player,
    Timer,
    Checkout,
}

impl Media {
    /// The cards that go with a new message (None takes them down).
    pub fn set_cards(&mut self, cards: Option<Vec<Card>>, dpi: f32, max_w: f32) {
        self.dpi = dpi;
        self.rows.clear();
        self.cards_h = 0.0;
        self.cards_w = 0.0;
        self.cols = Columns::default();
        self.pay = crate::paycard::take().map(|f| crate::paycard::Shown::new(&f, dpi));
        let Some(cards) = cards.filter(|c| !c.is_empty()) else { return };
        let d = dpi;
        let (pad, pic, gap) = (PAD * d, PIC * d, GAP * d);
        let lay = |lines: &[String], w: f32| {
            let lines: Vec<(&str, bool, usize)> = lines.iter().map(|l| (l.as_str(), false, 1)).collect();
            layout(&lines, TEXT_PX * d, LINE * d, w, &[])
        };
        let name_x = pad + pic + gap;
        let names: Vec<TextBlock> = cards.iter().map(|c| lay(&c.lines[..1], max_w * NAME_SHARE)).collect();
        let names_w = names.iter().map(|n| n.w as f32).fold(0.0, f32::max);
        let text_x = name_x + names_w + gap;
        let text_w = (max_w - text_x - pad).max(MIN_TEXT_W * d);
        let texts: Vec<TextBlock> = cards.iter().map(|c| lay(&c.lines[1..], text_w)).collect();
        let h = texts.iter().chain(&names).map(|t| t.h as f32).fold(pic, f32::max);
        let widest = texts.iter().map(|t| t.w as f32).fold(0.0, f32::max);
        let mut y = pad;
        for ((c, name), text) in cards.into_iter().zip(names).zip(texts) {
            self.rows.push(Row { pic: pic_view(c.pic, pic), name, text, y });
            y += h + gap;
        }
        self.cards_h = y - gap + pad;
        // Without other lines there's no second column.
        self.cards_w = if widest > 0.0 { text_x + widest + pad } else { name_x + names_w + pad };
        self.cols = Columns { name_x, text_x, h };
    }

    /// For pictures: the payment card as if it came `s` seconds ago, at that moment's tilt.
    #[cfg(test)]
    pub fn card_age(&mut self, s: f32) {
        if let Some(p) = self.pay.as_mut() {
            p.set_age(s);
            p.frame(self.reduce);
        }
    }

    pub fn has_cards(&self) -> bool {
        !self.rows.is_empty() || self.pay.is_some()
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
                let d = dpi;
                let (pad, pic, gap) = (PAD * d, PIC * d, GAP * d);
                // The words' room: the panel's inside, less the cover and its gap.
                let text_w = (max_w - 2.0 * pad - pic - gap).max(MIN_TEXT_W * d);
                let title = if now.title.trim().is_empty() { crate::media::app_name(&now.app) } else { now.title.clone() };
                let mut lines: Vec<(&str, bool, usize)> = vec![(title.as_str(), false, 1)];
                if !now.artist.trim().is_empty() {
                    lines.push((now.artist.as_str(), false, 1));
                }
                let text = layout(&lines, TEXT_PX * d, LINE * d, text_w, &[]);
                // At least a block wide, panel included.
                let w = (text.w as f32).max(BLOCK_W * d - 2.0 * pad - pic - gap).min(text_w);
                // The words, a half-gap, the track: centred on the row as one.
                let stack = text.h as f32 + (HALF + TRACK) * d;
                let row_h = pic.max(stack);
                let text_y = (row_h - stack) / 2.0;
                let track_y = text_y + text.h as f32 + HALF * d;
                let cover = now.cover.as_ref().map(|p| p.fit(pic as usize));
                // A video's box: the row's width, the video's shape, no taller than VIDEO_MAX_H.
                let video = crate::clip::state().and_then(|c| c.video).filter(|(vw, vh)| *vw > 0 && *vh > 0).map(|(vw, vh)| {
                    let full = pic + gap + w;
                    let (mut bw, mut bh) = (full, full * vh as f32 / vw as f32);
                    if bh > VIDEO_MAX_H * d {
                        bh = VIDEO_MAX_H * d;
                        bw = bh * vw as f32 / vh as f32;
                    }
                    let (bw, bh) = (bw.floor(), bh.floor());
                    // The frame already showing carries over a relayout.
                    let old = self.player.as_mut().and_then(|p| p.video.take()).filter(|v| v.w == bw && v.h == bh);
                    old.unwrap_or(Video { w: bw, h: bh, frame: None, version: 0 })
                });
                let top = video.as_ref().map_or(0.0, |v| v.h + gap);
                self.player = Some(Player { cover, text, row_h, text_y, track_y, w, now, video, top });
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
        changed |= self.sync_timer(dpi, max_w);
        // A new picture from the video: fitted into its box now, drawn on the next frame.
        if let Some(v) = self.player.as_mut().and_then(|p| p.video.as_mut()) {
            if let Some((pic, version)) = crate::clip::frame().filter(|(_, n)| *n != v.version) {
                v.frame = Some(pic.fit(v.w.max(v.h) as usize));
                v.version = version;
            }
        }
        changed
    }

    /// Takes in the next timer to end: laid out again when its words change. Returns whether
    /// the size may have changed.
    fn sync_timer(&mut self, dpi: f32, max_w: f32) -> bool {
        let Some(sign) = crate::exact::timer::sign() else {
            self.timer_ticked = None;
            return self.timer.take().is_some();
        };
        let key = (crate::exact::timer::clock(sign.left), sign.more, sign.lang, sign.label.clone());
        let ends = std::time::Instant::now() + sign.left;
        if let Some(t) = self.timer.as_mut().filter(|t| t.key == key) {
            t.ends = ends;
            return false;
        }
        let d = dpi;
        let pad = PAD * d;
        // What it's for when it was set with a label ("Call mom"), else "Timer".
        let label = sign.label.as_deref().map(|l| l.trim().to_string()).unwrap_or_else(|| crate::exact::say::timer_label(sign.lang).to_string());
        let label = if sign.more > 0 { format!("{label} +{}", sign.more) } else { label };
        let lines: Vec<(&str, bool, usize)> = vec![(key.0.as_str(), false, 1), (label.as_str(), false, 1)];
        let text_w = (max_w - 2.0 * pad).max(MIN_TEXT_W * d);
        let text = layout(&lines, TEXT_PX * d, LINE * d, text_w, &[]);
        // At least a block wide, panel included, so it keeps its size as the clock counts down.
        let w = (text.w as f32).max(BLOCK_W * d - 2.0 * pad).min(text_w);
        let track_y = text.h as f32 + HALF * d;
        let h = track_y + TRACK * d + 2.0 * pad;
        let resized = self.timer.as_ref().is_none_or(|t| t.w != w || t.h != h);
        self.timer = Some(TimerView { text, w, h, track_y, ends, total: sign.total, key });
        self.timer_ticked = Some(std::time::Instant::now());
        resized
    }

    /// Whether the bar should stay up for it (a player, a timer or a checkout), whatever else
    /// expires.
    pub fn holds(&self) -> bool {
        self.player.is_some() || self.timer.is_some() || self.checkout
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.player.is_none() && self.timer.is_none() && !self.checkout && self.pay.is_none()
    }

    /// Where the checkout starts: under the words (the media area starts PAD
    /// in from the bubble's edge, under the orb, so panels can span the bubble).
    fn lead(&self) -> f32 {
        (crate::bar_style::CONTENT_X - PAD) * self.dpi
    }

    /// Each block showing, top to bottom: which, its top (y) and its size, GAP apart. A panel's
    /// size is its own; it's drawn stretched to `fill_w`.
    /// Without allocating: it's asked for every pixel.
    fn blocks(&self) -> impl Iterator<Item = (Block, f32, f32, f32)> {
        let d = self.dpi;
        let lead = self.lead();
        let mut out = [(Block::Pay, 0.0, 0.0, 0.0); 5];
        let mut n = 0;
        let mut y = 0.0;
        let mut add = |b: Block, w: f32, h: f32| {
            out[n] = (b, y, w, h);
            n += 1;
            y += h + GAP * d;
        };
        if let Some(p) = &self.pay {
            // Its box across (room for the tilt and the shadow), the face down, and half a gap
            // under it for the shadow.
            add(Block::Pay, p.box_w, p.face().1 + HALF * d);
        }
        if !self.rows.is_empty() {
            add(Block::Cards, self.cards_w, self.cards_h);
        }
        if let Some(p) = &self.player {
            let (w, h) = p.size(d);
            add(Block::Player, w, h);
        }
        if let Some(t) = &self.timer {
            add(Block::Timer, t.w + 2.0 * PAD * d, t.h);
        }
        if self.checkout {
            add(Block::Checkout, lead + CHECKOUT_W * d, CHECKOUT_H * d);
        }
        out.into_iter().take(n)
    }

    /// Its size in pixels (0, 0 when empty).
    pub fn size(&self) -> (f32, f32) {
        self.blocks().fold((0.0, 0.0), |(w, _), (_, y, bw, bh)| (w.max(bw), y + bh))
    }

    /// The checkout's room, from the media area's top left (x, y, w, h).
    pub fn checkout_room(&self) -> Option<(f32, f32, f32, f32)> {
        let lead = self.lead();
        self.blocks().find(|b| b.0 == Block::Checkout).map(|(_, y, w, h)| (lead, y, w - lead, h))
    }

    /// Whether the next frame looks different: a moving orb, or a playing track.
    #[cfg(test)]
    pub fn animating(&self) -> bool {
        self.animating_besides_card() || self.card_moving()
    }

    /// Whether anything but the payment card moves.
    pub fn animating_besides_card(&self) -> bool {
        let orbs = !self.reduce && self.rows.iter().any(|r| matches!(r.pic, PicView::Orb(_, e) if !e.still));
        // A timer's clock: drawn for a moment each time it changes (a second), not every frame.
        let ticking = self.timer_ticked.is_some_and(|t| t.elapsed() < TICK_DRAW);
        orbs || ticking || self.player.as_ref().is_some_and(|p| p.now.playing)
    }

    /// Whether the payment card tilts.
    pub fn card_moving(&self) -> bool {
        self.pay.as_ref().is_some_and(|p| p.animating(self.reduce))
    }

    /// What the payment card draws on this frame (left, top, right, bottom) from the media
    /// area's top left.
    pub fn card_drawn(&self) -> Option<[f32; 4]> {
        self.pay.as_ref().map(|p| {
            let (l, t) = self.pay_at(p);
            let b = p.drawn();
            [l + b[0], t + b[1], l + b[2], t + b[3]]
        })
    }

    /// Whether a point (from the media area's top left) is in the checkout's room: drawn clear,
    /// so the checkout's window shows and takes clicks there.
    pub fn in_checkout(&self, x: f32, y: f32) -> bool {
        self.checkout && self.checkout_room().is_some_and(|(rx, ry, rw, rh)| x >= rx && y >= ry && x < rx + rw && y < ry + rh)
    }

    /// The payment card's box's top left, from the media area's top left: centred across the
    /// bubble, reaching past its face above for the tilt.
    fn pay_at(&self, p: &crate::paycard::Shown) -> (f32, f32) {
        ((self.fill_w.max(p.box_w) - p.box_w) / 2.0, -(p.box_h - p.face().1) / 2.0)
    }

    /// The payment card's colour at the point (from the media area's top left) where it hides
    /// it completely: the bubble draws nothing else there.
    pub fn solid(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        let p = self.pay.as_ref()?;
        let (l, t) = self.pay_at(p);
        p.solid(x - l, y - t)
    }

    /// Draws the pixel at (x, y) from the media area's top left over `c`/`a`, at opacity `k`.
    pub fn paint(&self, x: f32, y: f32, t: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        // The payment card, centred across the bubble; its box reaches past its face, above and
        // below too, for the tilt and the shadow.
        if let Some(p) = &self.pay {
            let (l, t) = self.pay_at(p);
            let (bx, by) = (x - l, y - t);
            if bx >= 0.0 && by >= 0.0 && bx < p.box_w && by < p.box_h {
                p.paint(bx, by, c, a, k);
            }
            // It's the first block: nothing else is drawn across its rows.
            if y < p.face().1 + HALF * self.dpi {
                return;
            }
        }
        if x < 0.0 || y < 0.0 {
            return;
        }
        for (b, top, w, h) in self.blocks() {
            if y < top || y >= top + h {
                continue;
            }
            let ly = y - top;
            let w = if matches!(b, Block::Cards | Block::Player | Block::Timer) { w.max(self.fill_w) } else { w };
            if x >= w {
                return;
            }
            match b {
                Block::Pay | Block::Checkout => {}
                Block::Cards => self.paint_cards(x, ly, w, t, c, a, k),
                Block::Player => self.paint_player(x, ly, w, h, c, a, k),
                Block::Timer => self.paint_timer(x, ly, w, h, c, a, k),
            }
            return;
        }
    }

    /// The panel: the bubble lit a little, with the one corner. Returns its edge's coverage.
    fn panel(x: f32, y: f32, w: f32, h: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) -> f32 {
        let edge = (rounded(x, y, w, h, CORNER * d) + 0.5).clamp(0.0, 1.0);
        if edge > 0.0 {
            over(c, a, look().text, look().panel * edge * k);
        }
        edge
    }

    /// A pixel of the cards' panel: the panel, the hairlines between rows, and each row's
    /// picture, name and lines, all centred on the row's middle.
    #[allow(clippy::too_many_arguments)]
    fn paint_cards(&self, x: f32, y: f32, w: f32, t: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let h = self.cards_h;
        if Self::panel(x, y, w, h, d, c, a, k) <= 0.0 {
            return;
        }
        let (pad, pic) = (PAD * d, PIC * d);
        let l = self.cols;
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
                    self.paint_pic(&r.pic, x - pad, py, t, c, a, k);
                }
            } else if x < l.text_x || r.text.w == 0 {
                text_px(&r.name, x - l.name_x, ly - mid(r.name.h), c, a, k);
            } else {
                text_px(&r.text, x - l.text_x, ly - mid(r.text.h), c, a, k);
            }
            return;
        }
    }

    /// A pixel of the player's panel: the video above, then the cover, the words and the track.
    #[allow(clippy::too_many_arguments)]
    fn paint_player(&self, x: f32, y: f32, w: f32, h: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let Some(p) = &self.player else { return };
        let d = self.dpi;
        if Self::panel(x, y, w, h, d, c, a, k) <= 0.0 {
            return;
        }
        let (pad, pic, gap) = (PAD * d, PIC * d, GAP * d);
        let (x, y) = (x - pad, y - pad);
        if x < 0.0 || y < 0.0 {
            return;
        }
        if let Some(v) = p.video.as_ref().filter(|_| y < p.top) {
            if let Some(f) = &v.frame {
                video_px(f, x, y, v.w, v.h, d, c, a, k);
            }
            return;
        }
        let y = y - p.top;
        if y >= p.row_h {
            return;
        }
        if x < pic {
            let py = y - (p.row_h - pic) / 2.0;
            if (0.0..pic).contains(&py) {
                match &p.cover {
                    Some(f) => image_px(f, x, py, pic, d, c, a, k),
                    None => default_cover(x, py, pic, d, c, a, k),
                }
            }
        } else {
            let tx = x - pic - gap;
            text_px(&p.text, tx, y - p.text_y, c, a, k);
            track_px(tx, y - p.track_y, p.w, TRACK * d, p.now.fraction(), c, a, k);
        }
    }

    /// A pixel of a timer's panel: the clock and its label, and the track emptying under them.
    #[allow(clippy::too_many_arguments)]
    fn paint_timer(&self, x: f32, y: f32, w: f32, h: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let Some(t) = &self.timer else { return };
        let d = self.dpi;
        if Self::panel(x, y, w, h, d, c, a, k) <= 0.0 {
            return;
        }
        let pad = PAD * d;
        let (x, y) = (x - pad, y - pad);
        if x < 0.0 || y < 0.0 {
            return;
        }
        text_px(&t.text, x, y, c, a, k);
        let left = t.ends.saturating_duration_since(std::time::Instant::now()).as_secs_f32();
        let frac = (left / t.total.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        track_px(x, y - t.track_y, w - 2.0 * pad, TRACK * d, Some(frac), c, a, k);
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
                // Pano's orb with its usage ring, as the bubble's own orb draws it (orb.rs).
                let blue = look().orb("pro");
                orb_px(x - cx, y - cy, ORB_R * d * (1.0 - crate::orb::RING_SHRINK), blue, Effects { still: true, sweep: 0.8, ..Default::default() }, 0.0, 2.0, d, c, a, k);
                ring_px(x - cx, y - cy, RING_R * d, TRACK / 2.0 * d, *f, c, a, k);
            }
            PicView::Tokens(n) => tokens_px(x - cx, y - cy - 4.0 * d, *n, d, c, a, k),
        }
    }
}

/// A text block's pixel, in the text colour.
fn text_px(b: &TextBlock, x: f32, y: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    if x < 0.0 || y < 0.0 || x as usize >= b.w || y as usize >= b.h {
        return;
    }
    let m = b.alpha[y as usize * b.w + x as usize];
    if m > 0 {
        over(c, a, look().text, m as f32 / 255.0 * k);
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
    let edge = (rounded(ix, iy, f.w as f32, f.h as f32, corner_for(size / d) * d) + 0.5).clamp(0.0, 1.0);
    let p = f.px[iy as usize * f.w + ix as usize];
    if p[3] > 0.0 {
        let col = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
        over(c, a, col, p[3] * edge * k);
    }
}

/// A video frame, centred in its box, with the one corner; the bubble's own dark where the frame
/// doesn't reach.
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
        look().fill
    } else {
        let p = f.px[iy as usize * f.w + ix as usize];
        if p[3] > 0.0 { [p[0] / p[3], p[1] / p[3], p[2] / p[3]] } else { look().fill }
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
    let [c0, col, c2] = look().orb("pro");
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

/// The track: a rounded line; the played part in the text colour, the rest as faint as a hairline.
fn track_px(x: f32, y: f32, w: f32, h: f32, frac: Option<f32>, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let r = h / 2.0;
    let (cy, cx) = (y - r, x.clamp(r, (w - r).max(r)));
    let dist = (x - cx).hypot(cy);
    let cover = (r + 0.5 - dist).clamp(0.0, 1.0);
    if cover <= 0.0 {
        return;
    }
    over(c, a, look().text, look().line * cover * k);
    // Unknown length: the whole line faint; known: filled up to where it is, smoothly (the edge is
    // anti-aliased at fractions of a pixel).
    if let Some(f) = frac {
        let end = f * w;
        let fill = (end - x + 0.5).clamp(0.0, 1.0);
        if fill > 0.0 && end > 0.5 {
            over(c, a, look().text, cover * fill * k);
        }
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
    over(c, a, look().text, on * look().line * k);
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
        m.set_cards(Some(vec![Card { pic: Pic::Orb("pro".into()), lines: vec!["Pro".into(), "$20 a month".into()] }, Card { pic: Pic::Tokens(2), lines: vec!["$10 pack".into()] }]), 1.0, 560.0);
        let (w, h) = m.size();
        assert!(w > PIC + GAP && w <= 560.0, "{w}");
        // Two cards in a panel: two rows of the picture's height, the gap and the padding.
        assert_eq!(h, PAD * 2.0 + PIC * 2.0 + GAP);
        assert!(m.animating(), "Pro's orb breathes");
        m.reduce = true;
        assert!(!m.animating());
        m.set_cards(None, 1.0, 560.0);
        assert!(m.is_empty());
    }

    /// Plans in a list: every row the same height, whatever its lines, the names and the rest
    /// each in one column, and the panel's padding the same on every side.
    #[test]
    fn a_list_of_plans_is_even() {
        let mut m = Media::default();
        let card = |id: &str, lines: &[&str]| Card { pic: Pic::Orb(id.into()), lines: lines.iter().map(|l| l.to_string()).collect() };
        m.set_cards(
            Some(vec![
                card("free", &["Free", "Costs nothing"]),
                card("pro", &["Pro", "$20 a month, or $200 a year", "7 times Free's usage"]),
                card("enterprise", &["Enterprise", "Priced for your team"]),
            ]),
            1.0,
            560.0,
        );
        let l = m.cols;
        assert_eq!(l.h, PIC.max(2.0 * LINE), "every row as tall as the tallest");
        assert!(l.text_x >= l.name_x + m.rows[2].name.w as f32 + GAP, "the names' column fits the longest");
        assert_eq!(m.rows[0].y, PAD, "padding above");
        let (w, h) = m.size();
        assert_eq!(h, m.rows[2].y + l.h + PAD, "and below");
        assert!(w <= 560.0, "{w} x {h}");
        // The panel is faintly lit; its corner is clear.
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(w - 2.0, h / 2.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.03 && a < 0.1, "{a}");
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(0.5, 0.5, 1.0, &mut c, &mut a, 1.0);
        assert!(a < 0.01, "{a}");
        // The orb is drawn in the middle of its row's picture.
        let r = &m.rows[1];
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(PAD + PIC / 2.0, r.y + l.h / 2.0 - 1.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.9, "{a}");
        let _ = c;
    }

    #[test]
    fn draws_an_orb_and_a_card() {
        let mut m = Media::default();
        m.set_cards(Some(vec![Card { pic: Pic::Orb("max".into()), lines: vec!["Max".into()] }]), 1.0, 560.0);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(PAD + PIC / 2.0, PAD + PIC / 2.0 - 1.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.9, "the orb's middle is solid");
        let (mut c2, mut a2) = ([0.0; 3], 0.0);
        m.paint(1.0, 1.0, 1.0, &mut c2, &mut a2, 1.0);
        assert!(a2 < 0.05, "the panel's corner is clear");
        // One line and no others: the panel ends PAD after the name.
        assert_eq!(m.size().0, m.cols.name_x + m.rows[0].name.w as f32 + PAD);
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

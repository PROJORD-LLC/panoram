//! Projord's own playing cards, drawn by code: a light face with the rank and suit in the top
//! corner (all that shows when cards overlap), a large suit in the middle, and Projord's icons
//! as the court cards' pictures (a crown for kings, sparkles for queens, a bolt for jacks). The
//! back is Pano's blue orb gradient. Each face is drawn once per size and kept.

use super::rules::{Card, INDEX};
use crate::games::canvas::{mix, scale, smooth, Canvas, Rgb};
use crate::games::palette;

/// Whether a point (in a unit box centred on 0, y down, about -1 to 1) is inside a suit's shape.
fn inside(suit: u8, x: f32, y: f32) -> bool {
    let heart = |x: f32, y: f32| {
        // (x^2 + y^2 - 1)^3 - x^2 y^3 <= 0, with y up, scaled to the box.
        let (x, y) = (x * 1.15, -y * 1.15 + 0.15);
        let a = x * x + y * y - 1.0;
        a * a * a - x * x * y * y * y <= 0.0
    };
    let stem = |x: f32, y: f32| y > 0.25 && y < 1.0 && x.abs() < 0.06 + (y - 0.25) * 0.42;
    match suit {
        // Spade: a heart upside down, on a flared stem.
        0 => heart(x, -y + 0.28) && y < 0.62 || stem(x, y),
        1 => heart(x, y + 0.05),
        // Diamond: a tall rhombus.
        2 => x.abs() / 0.78 + y.abs() <= 1.0,
        // Club: three leaves round a middle, on a flared stem.
        _ => {
            let c = |cx: f32, cy: f32, r: f32| (x - cx).hypot(y - cy) <= r;
            c(0.0, -0.45, 0.4) || c(-0.45, 0.15, 0.4) || c(0.45, 0.15, 0.4) || c(0.0, 0.05, 0.22) || stem(x, y)
        }
    }
}

/// A suit centred on (cx, cy), `size` pixels tall, 4 x 4 samples a pixel.
pub fn pip(c: &mut Canvas, suit: u8, cx: f32, cy: f32, size: f32, col: Rgb, a: f32) {
    let h = size / 2.0;
    c.shade(cx - h - 1.0, cy - h - 1.0, cx + h + 1.0, cy + h + 1.0, |px, py| {
        let mut n = 0;
        for sy in 0..4 {
            for sx in 0..4 {
                let x = (px - 0.5 + (sx as f32 + 0.5) / 4.0 - cx) / h;
                let y = (py - 0.5 + (sy as f32 + 0.5) / 4.0 - cy) / h;
                if inside(suit, x, y) {
                    n += 1;
                }
            }
        }
        (n > 0).then_some((col, a * n as f32 / 16.0))
    });
}

pub fn ink(card: Card) -> Rgb {
    if card.red() {
        palette::card_red()
    } else {
        palette::card_black()
    }
}

/// The corner radius of a card `w` pixels wide.
pub fn radius(w: f32) -> f32 {
    w * 0.09
}

/// A card's face, `w` x `h` pixels.
pub fn face(card: Card, w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h);
    let (wf, hf) = (w as f32, h as f32);
    let r = radius(wf);
    let paper = palette::card_face();
    // The face: a little brighter at the top, the way light falls on it.
    c.shade(0.0, 0.0, wf, hf, |px, py| {
        let d = crate::games::canvas::round_rect_sd(px, py, 0.5, 0.5, wf - 1.0, hf - 1.0, r);
        let k = (0.5 - d).clamp(0.0, 1.0);
        let shade = 1.0 - 0.05 * (py / hf);
        (k > 0.0).then_some((scale(paper, shade), k))
    });
    c.round_rect_line(0.5, 0.5, wf - 1.0, hf - 1.0, r, 1.0, palette::card_edge(), 0.55);
    let ink = ink(card);
    // The corner: rank then suit, on one line so it shows on a card mostly covered.
    let index_px = wf * 0.3;
    let rank = INDEX[card.rank() as usize];
    let left = wf * 0.09;
    let base = wf * 0.08 + index_px * 0.727;
    c.text(rank, left, base, index_px, ink, 1.0);
    let rw = Canvas::text_width(rank, index_px);
    let small = index_px * 0.78;
    pip(&mut c, card.suit(), left + rw + small * 0.62, base - index_px * 0.727 / 2.0, small, ink, 1.0);
    // The middle: a large suit, or the court card's icon over a soft wash of its suit colour.
    let (mx, my) = (wf / 2.0, hf * 0.6);
    match card.rank() {
        10..=12 => {
            let wash = mix(paper, ink, 0.08);
            let (bw, bh) = (wf * 0.7, hf * 0.52);
            c.round_rect(mx - bw / 2.0, my - bh / 2.0, bw, bh, r, wash, 1.0);
            let icon = match card.rank() {
                12 => "crown",
                11 => "sparkles",
                _ => "zap",
            };
            let s = (wf * 0.46) as usize;
            c.glyph(icon, mx - s as f32 / 2.0, my - s as f32 / 2.0 - hf * 0.03, s, ink, 1.0);
            pip(&mut c, card.suit(), mx, my + bh * 0.33, wf * 0.14, ink, 1.0);
        }
        _ => pip(&mut c, card.suit(), mx, my, wf * 0.5, ink, 1.0),
    }
    c
}

/// A card's back: Pano's orb colours, lit from the top left, with a soft ring like the orb's.
pub fn back(w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h);
    let (wf, hf) = (w as f32, h as f32);
    let r = radius(wf);
    let [hi, body, rim] = palette::back();
    let (cx, cy) = (wf / 2.0, hf / 2.0);
    c.shade(0.0, 0.0, wf, hf, |px, py| {
        let d = crate::games::canvas::round_rect_sd(px, py, 0.5, 0.5, wf - 1.0, hf - 1.0, r);
        let k = (0.5 - d).clamp(0.0, 1.0);
        if k <= 0.0 {
            return None;
        }
        // Light from the top left across the body, the rim colour at the far corner.
        let t = ((px / wf) * 0.45 + (py / hf) * 0.55).clamp(0.0, 1.0);
        let mut col = if t < 0.5 { mix(hi, body, smooth(0.0, 0.5, t)) } else { mix(body, rim, smooth(0.5, 1.0, t) * 0.55) };
        // An inset line a little in from the edge.
        let inset = wf * 0.08;
        let di = crate::games::canvas::round_rect_sd(px, py, inset, inset, wf - 2.0 * inset, hf - 2.0 * inset, r * 0.6);
        let line = (1.0 - (di.abs() - 0.5).max(0.0)).clamp(0.0, 1.0);
        col = mix(col, palette::light(), line * 0.35);
        // A soft orb in the middle.
        let rr = (px - cx).hypot(py - cy) / (wf * 0.22);
        let orb = 1.0 - smooth(0.85, 1.0, rr);
        col = mix(col, mix(hi, palette::light(), 0.4), orb * 0.35 * (1.0 - rr * 0.5).max(0.0));
        let ring = (1.0 - ((rr - 1.25).abs() * wf * 0.22 - 0.6).max(0.0)).clamp(0.0, 1.0);
        col = mix(col, palette::light(), ring * 0.25);
        Some((col, k))
    });
    c
}

/// An empty place for a pile: a faint rounded outline, with a suit for a foundation.
pub fn slot(w: usize, h: usize, suit: Option<u8>) -> Canvas {
    let mut c = Canvas::new(w, h);
    let (wf, hf) = (w as f32, h as f32);
    c.round_rect(0.5, 0.5, wf - 1.0, hf - 1.0, radius(wf), palette::text(), palette::panel_alpha());
    c.round_rect_line(0.5, 0.5, wf - 1.0, hf - 1.0, radius(wf), 1.0, palette::text(), palette::line_alpha());
    if let Some(s) = suit {
        pip(&mut c, s, wf / 2.0, hf / 2.0, wf * 0.4, palette::text(), palette::line_alpha() * 1.4);
    }
    c
}

/// The cards drawn at one size, kept until the size changes.
pub struct Deck {
    pub w: usize,
    pub h: usize,
    pub faces: Vec<Canvas>,
    pub back: Canvas,
    pub slot: Canvas,
    pub found: Vec<Canvas>,
}

impl Deck {
    pub fn new(w: usize, h: usize) -> Deck {
        Deck {
            w,
            h,
            faces: (0..52).map(|i| face(Card(i), w, h)).collect(),
            back: back(w, h),
            slot: slot(w, h, None),
            found: (0..4).map(|s| slot(w, h, Some(s))).collect(),
        }
    }
}

//! A payment card in the bubble, as Projord Wallet draws it (wallet.rs; the look comes from
//! Projord, projord-accounts shared/wallet-look.js): the card's front only, on a slight 3D lean,
//! lit like a real card. It comes in leaning a little more and settles, a soft sheen sweeps across
//! it once, and then it holds still (subtle motion; with reduce motion it's still from the start,
//! the sheen resting mid-card).
//!
//! Drawn like the orb, pixel by pixel in the bar's own pass, so it looks the same on every
//! platform. The front (colour, chip and words) is drawn once into a small picture when it
//! arrives; each frame only maps the screen back onto that picture through the lean (a plane seen
//! in perspective), adds the light, and blends. Nothing moves once it has settled, so it costs
//! nothing between frames.

use crate::overlay::{layout, mix, over, smoothstep};
use crate::wallet::Face;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The card's width in the bubble: a block's width in the bubble's style set (bar_style.rs); its
/// height follows the card's shape.
pub const CARD_W: f32 = crate::bar_style::BLOCK_W;
/// Room around it for the lean and the shadow, as a fraction of its width.
const MARGIN: f32 = 0.06;
/// How far the viewer is, as a fraction of the card's width (CSS perspective 900 px on a 360 px card).
const VIEW: f32 = 2.5;

static OFFERED: Mutex<Option<(Instant, Face)>> = Mutex::new(None);

/// A card to show with the next message Pano puts up (as cards.rs's cards).
pub fn offer(face: Face) {
    if let Ok(mut o) = OFFERED.lock() {
        *o = Some((Instant::now(), face));
    }
}

/// The card offered for the message going up now, once; one offered long ago is dropped.
pub fn take() -> Option<Face> {
    let (at, face) = OFFERED.lock().ok()?.take()?;
    (at.elapsed() < Duration::from_secs(5)).then_some(face)
}

/// A card being shown: its front drawn once, and when it arrived.
pub struct Shown {
    /// The card's size in pixels, and the box it's drawn in (with the margin).
    w: f32,
    h: f32,
    pub box_w: f32,
    pub box_h: f32,
    /// The front: straight colour (0-255) per pixel; the words' coverage on their own, so they
    /// can sit a hair above the surface.
    base: Vec<[f32; 3]>,
    ink: Vec<f32>,
    ink_col: [f32; 3],
    sheen: f32,
    corner: f32,
    tilt: f32,
    enter: f32,
    sheen_s: f32,
    dpi: f32,
    start: Instant,
    /// This frame's lean ([`Shown::frame`]), so a pixel never reads the clock.
    now: Pose,
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
    let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// The card's lean at a moment: (about x, about y) in radians, its rise (px) and opacity.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct Pose {
    rx: f32,
    ry: f32,
    rise: f32,
    alpha: f32,
    /// Where the sheen's band is across the card (0 left, 1 right; outside: gone).
    band: f32,
    /// The card's axes after the lean, and its normal.
    ex: [f32; 3],
    ey: [f32; 3],
    n: [f32; 3],
}

impl Pose {
    fn with_axes(mut self) -> Pose {
        let (sa, ca) = self.rx.sin_cos();
        let (sb, cb) = self.ry.sin_cos();
        let (ex, ey) = ([cb, sa * sb, -ca * sb], [0.0, ca, sa]);
        self.n = [ex[1] * ey[2] - ex[2] * ey[1], ex[2] * ey[0] - ex[0] * ey[2], ex[0] * ey[1] - ex[1] * ey[0]];
        self.ex = ex;
        self.ey = ey;
        self
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

impl Shown {
    pub fn new(face: &Face, dpi: f32) -> Shown {
        let l = face.layout;
        let w = (CARD_W * dpi).round();
        let h = (w / l.aspect.max(1.0)).round();
        let (wi, hi) = (w as usize, h as usize);
        let mut base = vec![[0f32; 3]; wi * hi];
        // The surface: a diagonal gradient, top left to bottom right.
        for y in 0..hi {
            for x in 0..wi {
                let u = (x as f32 / w + y as f32 / h) / 2.0;
                base[y * wi + x] = mix(face.from, face.to, u);
            }
        }
        // The chip: gold, lit from the top left, with a faint outline.
        let (cx, cy, cw, ch, cr) = (l.chip.x * w, l.chip.y * h, l.chip.w * w, l.chip.h * w, l.chip.corner * w);
        for y in (cy as usize)..((cy + ch).ceil() as usize).min(hi) {
            for x in (cx as usize)..((cx + cw).ceil() as usize).min(wi) {
                let d = rounded(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy, cw, ch, cr);
                let cover = (0.5 - d).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                let u = ((x as f32 - cx) / cw + (y as f32 - cy) / ch) / 2.0;
                let gold = if u < 0.55 { mix([247.0, 227.0, 161.0], [201.0, 162.0, 74.0], u / 0.55) } else { mix([201.0, 162.0, 74.0], [233.0, 207.0, 134.0], (u - 0.55) / 0.45) };
                let rim = (1.0 - (-d / (1.0 * dpi)).clamp(0.0, 1.0)) * 0.25;
                let px = &mut base[y * wi + x];
                *px = mix(*px, mix(gold, [90.0, 60.0, 10.0], rim), cover);
            }
        }
        // The words, in the bar's font (Inter SemiBold, as the site's 600 weight).
        let mut ink = vec![0f32; wi * hi];
        let mut put = |text: &str, spot: crate::wallet::Spot, right: bool| {
            if text.is_empty() {
                return;
            }
            let px = spot.size * w;
            let b = layout(&[(text, false, 1)], px, px * 1.25, w, &[]);
            // The spot is the baseline (CSS: the box's bottom at y); Inter's baseline sits about
            // 0.8 of the line's height down from the box's top here.
            let top = spot.y * h - px * 1.0;
            let left = if right { spot.x * w - b.w as f32 } else { spot.x * w };
            for by in 0..b.h {
                for bx in 0..b.w {
                    let m = b.alpha[by * b.w + bx];
                    if m == 0 {
                        continue;
                    }
                    let (x, y) = ((left + bx as f32) as isize, (top + by as f32) as isize);
                    if x >= 0 && y >= 0 && (x as usize) < wi && (y as usize) < hi {
                        let o = &mut ink[y as usize * wi + x as usize];
                        *o = o.max(m as f32 / 255.0);
                    }
                }
            }
        };
        put(&face.title, l.title, false);
        put(&face.number, l.number, false);
        put(&face.expiry, l.expiry, false);
        put(&face.network, l.network, true);
        let m = (MARGIN * w).round();
        Shown {
            w,
            h,
            box_w: w + 2.0 * m,
            box_h: h + 2.0 * m,
            base,
            ink,
            ink_col: face.ink,
            sheen: face.sheen,
            corner: l.corner * w,
            tilt: l.tilt_deg.to_radians(),
            enter: l.enter_seconds.max(0.01),
            sheen_s: l.sheen_seconds.max(0.01),
            dpi,
            start: Instant::now(),
            now: Pose::default(),
        }
    }

    /// Works out this frame's lean, once a frame before drawing.
    /// The room round the card's face inside its box, for its lean and shadow: the bubble lines
    /// up the face, not the box, with what's around it.
    pub fn inset(&self) -> f32 {
        (self.box_w - self.w) / 2.0
    }

    pub fn frame(&mut self, reduce: bool) {
        self.now = self.pose(reduce);
    }

    fn since(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }

    /// Whether the next frame looks different (only while it comes in and the sheen sweeps).
    pub fn animating(&self, reduce: bool) -> bool {
        !reduce && self.since() < self.enter * 0.4 + self.sheen_s + 0.05
    }

    fn pose(&self, reduce: bool) -> Pose {
        let rest = (self.tilt * 0.35, -self.tilt * 0.6);
        if reduce {
            return Pose { rx: rest.0, ry: rest.1, rise: 0.0, alpha: 1.0, band: 0.45, ..Default::default() }.with_axes();
        }
        let s = self.since();
        let e = ease_out(s / self.enter);
        let from = (self.tilt * 1.2, -self.tilt * 1.4);
        let sweep = ease_in_out((s - self.enter * 0.4) / self.sheen_s);
        Pose {
            rx: from.0 + (rest.0 - from.0) * e,
            ry: from.1 + (rest.1 - from.1) * e,
            rise: 8.0 * self.dpi * (1.0 - e),
            alpha: e,
            band: -0.35 + 1.7 * sweep,
            ..Default::default()
        }
        .with_axes()
    }

    /// The card's point under the screen point (dx, dy) from the box's centre, through the lean:
    /// (u, v) in the card's own pixels, from its top left.
    fn unproject(&self, p: Pose, dx: f32, dy: f32) -> Option<(f32, f32)> {
        let (ex, ey, n) = (p.ex, p.ey, p.n);
        let f = VIEW * self.w;
        // From the eye at (0, 0, f) through the screen point at z = 0, to the card's plane.
        let d = [dx, dy, -f];
        let denom = n[0] * d[0] + n[1] * d[1] + n[2] * d[2];
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = -(n[2] * f) / denom;
        let x = [t * d[0], t * d[1], f + t * d[2]];
        let u = x[0] * ex[0] + x[1] * ex[1] + x[2] * ex[2];
        let v = x[0] * ey[0] + x[1] * ey[1] + x[2] * ey[2];
        Some((u + self.w / 2.0, v + self.h / 2.0))
    }

    fn sample(&self, u: f32, v: f32) -> ([f32; 3], f32) {
        let (wi, hi) = (self.w as usize, self.h as usize);
        let (x, y) = ((u - 0.5).clamp(0.0, self.w - 1.001), (v - 0.5).clamp(0.0, self.h - 1.001));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(wi - 1), (y0 + 1).min(hi - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |x: usize, y: usize| self.base[y * wi + x];
        let top = mix(px(x0, y0), px(x1, y0), fx);
        let bottom = mix(px(x0, y1), px(x1, y1), fx);
        let ink = |x: usize, y: usize| self.ink[y * wi + x];
        let it = ink(x0, y0) + (ink(x1, y0) - ink(x0, y0)) * fx;
        let ib = ink(x0, y1) + (ink(x1, y1) - ink(x0, y1)) * fx;
        (mix(top, bottom, fy), it + (ib - it) * fy)
    }

    /// Draws the pixel at (x, y) from the box's top left over `c`/`a`, at opacity `k`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, x: f32, y: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let p = self.now;
        if p.alpha <= 0.0 {
            return;
        }
        let k = k * p.alpha;
        let (dx, dy) = (x - self.box_w / 2.0, y - self.box_h / 2.0 + p.rise);
        // The shadow: the card's footprint a little lower, soft.
        let soft = 10.0 * self.dpi;
        if let Some((su, sv)) = self.unproject(p, dx, dy - 7.0 * self.dpi) {
            let d = rounded(su, sv, self.w, self.h, self.corner);
            let s = 1.0 - smoothstep(-soft, soft, d);
            if s > 0.0 {
                over(c, a, [0.0; 3], 0.22 * s * k);
            }
        }
        let Some((u, v)) = self.unproject(p, dx, dy) else { return };
        let cover = (0.5 - rounded(u, v, self.w, self.h, self.corner)).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return;
        }
        // The words sit a hair above the surface: they shift a little against it as it leans.
        let lift = 1.2 * self.dpi / self.tilt.max(0.01);
        let (col, _) = self.sample(u, v);
        let (_, ink) = self.sample(u - p.ry * lift, v + p.rx * lift);
        let mut col = mix(col, self.ink_col, ink);
        // The light: a fixed glow at the top left, and the band sweeping across, which also
        // follows the lean, as a reflection would.
        let (nu, nv) = (u / self.w, v / self.h);
        let glow = (1.0 - ((nu - 0.15) / 1.2).hypot(nv / 0.8)).max(0.0) / 0.55;
        let q = nu * 0.42 + nv * 0.58 - p.ry * 0.8;
        let band = (-((q - p.band) / 0.09).powi(2)).exp();
        let light = (self.sheen * (0.6 * glow.min(1.0) * 0.5 + band * 0.55)).min(0.6);
        col = mix(col, [255.0; 3], light);
        // A hairline of light along the top edge, as on the site's card.
        let edge = (1.0 - v / (1.2 * self.dpi)).clamp(0.0, 1.0) * 0.25;
        col = mix(col, [255.0; 3], edge);
        over(c, a, col, cover * k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face() -> Face {
        let w = crate::wallet::tests::sample();
        w.face(&w.cards[0], &serde_json::json!({ "cards": { "pm_aaaaaaaa": { "nickname": "Travel" } } })).unwrap()
    }

    #[test]
    fn offered_once_with_its_message() {
        offer(face());
        assert!(take().is_some());
        assert!(take().is_none());
    }

    #[test]
    fn settles_and_then_holds_still() {
        let s = Shown::new(&face(), 1.0);
        assert_eq!(s.box_w, CARD_W + 2.0 * (CARD_W * MARGIN).round());
        assert!(!s.animating(true), "reduce motion: still from the start");
        let rest = s.pose(true);
        assert!(rest.rx > 0.0 && rest.ry < 0.0 && rest.alpha == 1.0);
        // Its centre is the front's centre, whatever the lean.
        let (u, v) = s.unproject(rest, 0.0, 0.0).unwrap();
        assert!((u - s.w / 2.0).abs() < 0.01 && (v - s.h / 2.0).abs() < 0.01);
        // A corner of the box is outside the card.
        let mut s = s;
        s.frame(true);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        s.paint(0.0, 0.0, &mut c, &mut a, 1.0);
        assert!(a < 0.05);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        s.paint(s.box_w / 2.0, s.box_h / 2.0, &mut c, &mut a, 1.0);
        assert!(a > 0.99 && c[2] > c[0], "blue in the middle: {c:?}");
    }

    /// Frames of the card coming in, as PNGs, for a look (not a check): `cargo test --profile quick
    /// paycard::tests::frames -- --ignored`; PANORAM_CARD_FRAMES sets the folder.
    #[test]
    #[ignore]
    fn frames() {
        let dir = std::env::var("PANORAM_CARD_FRAMES").unwrap_or_else(|_| std::env::temp_dir().join("panoram-card").display().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let w = crate::wallet::tests::sample();
        let faces = [
            ("visa", w.face(&w.cards[0], &serde_json::json!({ "cards": { "pm_aaaaaaaa": { "nickname": "Travel" } } })).unwrap()),
            ("amex", w.face(&w.cards[1], &serde_json::Value::Null).unwrap()),
            ("gold", w.face(&w.cards[1], &serde_json::json!({ "cards": { "pm_bbbbbbbb": { "nickname": "Work", "finish": "gold" } } })).unwrap()),
        ];
        for (name, f) in faces {
            for (i, at) in [0.15f32, 0.45, 0.9, 1.3, 1.7, 3.0].iter().enumerate() {
                let mut s = Shown::new(&f, 2.0);
                s.start = Instant::now() - Duration::from_secs_f32(*at);
                s.frame(false);
                let (bw, bh) = (s.box_w as u32, s.box_h as u32);
                let mut img = image::RgbaImage::new(bw, bh);
                for y in 0..bh {
                    for x in 0..bw {
                        // On the bubble's dark glass.
                        let (mut c, mut a) = ([28.0, 30.0, 36.0], 1.0);
                        s.paint(x as f32 + 0.5, y as f32 + 0.5, &mut c, &mut a, 1.0);
                        img.put_pixel(x, y, image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255]));
                    }
                }
                img.save(format!("{dir}/{name}-{i}.png")).unwrap();
            }
        }
    }
}

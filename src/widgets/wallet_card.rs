//! The Wallet card widget: a payment card in the bubble, as Projord Wallet draws it (wallet.rs; the look comes from
//! Projord, projord-accounts shared/wallet-look.js): the card's front only, as a card held in 3D,
//! lit like a real one. It comes in and then tilts slowly while it's shown, a few degrees each
//! way, eased like a hand turning it; the sheen and its shadow follow the tilt (subtle motion; with
//! reduce motion it holds still at a slight lean).
//!
//! Drawn like the orb, pixel by pixel in the bar's own pass, so it looks the same on every
//! platform. The front (colour, chip and words) is drawn once into a small picture when it
//! arrives; each frame only maps the screen back onto that picture through the tilt (a plane seen
//! in perspective, sampled smoothly, its edges soft), adds the light, and blends.

use super::{At, Kind, Widget};
use crate::bar_style::HALF;
use crate::overlay::{layout, mix, over, smoothstep};
use crate::wallet::Face;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The card's width in the bubble: a block's width in the bubble's style set (bar_style.rs); its
/// height follows the card's shape.
pub const CARD_W: f32 = crate::bar_style::BLOCK_W;
/// Room around it for the tilt and the shadow, as a fraction of its width.
const MARGIN: f32 = 0.08;
/// One slow turn about the card's upright axis, and about its level one, in seconds: different,
/// so the tilt never repeats exactly.
const TURN_Y: f32 = 10.0;
const TURN_X: f32 = 14.0;
/// How far the viewer is, as a fraction of the card's width (CSS perspective 900 px on a 360 px card).
const VIEW: f32 = 2.5;

#[cfg(not(test))]
static OFFERED: Mutex<Option<(Instant, Face)>> = Mutex::new(None);

// Tests run side by side, each offering and taking on its own thread.
#[cfg(test)]
thread_local! {
    static OFFERED: Mutex<Option<(Instant, Face)>> = const { Mutex::new(None) };
}

#[cfg(not(test))]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, Face)>) -> R) -> Option<R> {
    OFFERED.lock().ok().map(|mut o| f(&mut o))
}

#[cfg(test)]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, Face)>) -> R) -> Option<R> {
    OFFERED.with(|o| o.lock().ok().map(|mut o| f(&mut o)))
}

/// A card to show with the next message Pano puts up (as the list's items, list.rs).
pub fn offer(face: Face) {
    offered(|o| *o = Some((Instant::now(), face)));
}

/// The card offered for the message going up now, once; one offered long ago is dropped.
pub fn take() -> Option<Face> {
    let (at, face) = offered(|o| o.take())??;
    (at.elapsed() < Duration::from_secs(5)).then_some(face)
}

/// A card being shown: its front drawn once, and when it arrived.
pub struct Shown {
    /// The card's size in pixels, and the box it's drawn in (with the margin).
    w: f32,
    h: f32,
    pub box_w: f32,
    pub box_h: f32,
    /// The front as it looks lit, before the tilt's light: straight colour (0-255) per pixel,
    /// words, glow and top edge in.
    base: Vec<[f32; 3]>,
    sheen: f32,
    corner: f32,
    tilt: f32,
    enter: f32,
    /// How long the sheen takes to come up as the card arrives.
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
    /// Where the sheen's band is across the card (0 top left, 1 bottom right) and how strong.
    band: f32,
    sheen: f32,
    /// How much brighter or darker the face is, turned toward or away from the light.
    shade: f32,
    /// Where the shadow falls, from under the card (px).
    shadow: (f32, f32),
    /// What it covers, shadow included, in the box (left, top, right, bottom): nothing to do
    /// outside.
    bounds: [f32; 4],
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
        // The words, then the light that stays put on the card: a glow at the top left and a
        // hairline along the top edge, as on the site's card. Done once, here, so a frame only
        // reads one picture.
        for y in 0..hi {
            for x in 0..wi {
                let (u, v) = (x as f32 + 0.5, y as f32 + 0.5);
                let (nu, nv) = (u / w, v / h);
                let glow = (1.0 - ((nu - 0.15) / 1.2).hypot(nv / 0.8)).max(0.0) / 0.55;
                let edge = (1.0 - v / (1.2 * dpi)).clamp(0.0, 1.0) * 0.25;
                let px = &mut base[y * wi + x];
                *px = mix(*px, face.ink, ink[y * wi + x]);
                *px = mix(*px, [255.0; 3], (face.sheen * 0.3 * glow.min(1.0)).min(0.6));
                *px = mix(*px, [255.0; 3], edge);
            }
        }
        let m = (MARGIN * w).round();
        Shown {
            w,
            h,
            box_w: w + 2.0 * m,
            box_h: h + 2.0 * m,
            base,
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

    /// Works out this frame's tilt, once a frame before drawing.
    pub fn frame(&mut self, reduce: bool) {
        self.now = self.pose(reduce);
        self.now.bounds = self.bounds(self.now);
    }

    /// The box round the card's corners as seen through the tilt, and its shadow's.
    fn bounds(&self, p: Pose) -> [f32; 4] {
        let f = VIEW * self.w;
        let (cx, cy) = (self.box_w / 2.0, self.box_h / 2.0 - p.rise);
        let soft = self.soft();
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (u, v) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
            let (u, v) = (u * self.w, v * self.h);
            let q = [u * p.ex[0] + v * p.ey[0], u * p.ex[1] + v * p.ey[1], u * p.ex[2] + v * p.ey[2]];
            let s = f / (f - q[2]).max(1.0);
            let (x, y) = (cx + q[0] * s, cy + q[1] * s);
            for (x, y, pad) in [(x, y, 1.0), (x + p.shadow.0, y + p.shadow.1, soft)] {
                b = [b[0].min(x - pad), b[1].min(y - pad), b[2].max(x + pad), b[3].max(y + pad)];
            }
        }
        b
    }

    /// How soft the shadow's edge is.
    fn soft(&self) -> f32 {
        8.0 * self.dpi
    }

    /// What the card draws on this frame, shadow included, in its box (left, top, right, bottom).
    pub fn drawn(&self) -> [f32; 4] {
        if self.now.alpha <= 0.0 {
            return [0.0; 4];
        }
        self.now.bounds
    }

    /// For pictures: as if it came `s` seconds ago.
    #[cfg(test)]
    pub fn set_age(&mut self, s: f32) {
        self.start = Instant::now() - Duration::from_secs_f32(s);
    }

    fn since(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }

    /// The tilt `s` seconds after it came (None: reduce motion, a still lean).
    fn tilt_at(&self, s: Option<f32>) -> (f32, f32) {
        let Some(s) = s else { return (self.tilt * 0.35, -self.tilt * 0.6) };
        let tau = std::f32::consts::TAU;
        // Sines turn like a hand does: slowest at each end, easing in and out.
        (self.tilt * (0.3 + 0.3 * (tau * s / TURN_X).sin()), -self.tilt * (tau * s / TURN_Y).cos())
    }

    fn pose(&self, reduce: bool) -> Pose {
        let (rx, ry, rise, alpha, sheen) = if reduce {
            let (rx, ry) = self.tilt_at(None);
            (rx, ry, 0.0, 1.0, 1.0)
        } else {
            // It comes in leaning a little more, rising and fading in, into the slow turn.
            let s = self.since();
            let e = ease_out(s / self.enter);
            let (from, to) = ((self.tilt * 1.2, -self.tilt * 1.4), self.tilt_at(Some(s)));
            (from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e, 8.0 * self.dpi * (1.0 - e), e, ease_in_out(s / self.sheen_s))
        };
        let t = self.tilt.max(0.01);
        let p = Pose {
            rx,
            ry,
            rise,
            alpha,
            // A reflection: the band slides across as the card turns, toward the side turning away.
            band: 0.5 - 0.3 * ry / t + 0.2 * (rx / t - 0.3),
            sheen,
            // Light from the top left, in front: the face brightens turned toward it.
            shade: 0.06 * ((rx - ry) / t - 0.3),
            // The shadow falls lower and leans away from the light as the card turns.
            shadow: (-2.0 * self.dpi * ry / t, (5.0 + 1.5 * rx / t) * self.dpi),
            ..Default::default()
        };
        p.with_axes()
    }

    /// The card's point under the screen point (dx, dy) from the box's centre, through the lean:
    /// (u, v) in the card's own pixels, from its top left.
    fn unproject(&self, p: &Pose, dx: f32, dy: f32) -> Option<(f32, f32)> {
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

    /// Where (u, v) falls between the front's pixels: the four around it and how far along.
    fn texel(&self, u: f32, v: f32) -> (usize, usize, usize, usize, f32, f32) {
        let (wi, hi) = (self.w as usize, self.h as usize);
        let (x, y) = ((u - 0.5).clamp(0.0, self.w - 1.001), (v - 0.5).clamp(0.0, self.h - 1.001));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(wi - 1), (y0 + 1).min(hi - 1));
        (y0 * wi + x0, y0 * wi + x1, y1 * wi + x0, y1 * wi + x1, x - x0 as f32, y - y0 as f32)
    }

    /// The front's colour at (u, v), smoothly between its pixels.
    fn colour(&self, u: f32, v: f32) -> [f32; 3] {
        let (a, b, c, d, fx, fy) = self.texel(u, v);
        let px = &self.base;
        mix(mix(px[a], px[b], fx), mix(px[c], px[d], fx), fy)
    }

    /// How much of the pixel at (u, v) the card covers: 1 well inside, else from its rounded edge.
    fn cover(&self, u: f32, v: f32) -> f32 {
        let (w, h, r) = (self.w, self.h, self.corner);
        if (u >= 1.0 && u <= w - 1.0 && v >= r && v <= h - r) || (u >= r && u <= w - r && v >= 1.0 && v <= h - 1.0) {
            return 1.0;
        }
        (0.5 - rounded(u, v, w, h, r)).clamp(0.0, 1.0)
    }

    /// The card's colour at the pixel (x, y) from the box's top left when it hides that pixel
    /// completely, so nothing under it needs drawing (None: draw it with [`Shown::paint`]).
    pub fn solid(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        let (p, b) = (&self.now, self.now.bounds);
        if p.alpha < 0.999 || x < b[0] || y < b[1] || x > b[2] || y > b[3] {
            return None;
        }
        let (u, v) = self.unproject(p, x - self.box_w / 2.0, y - self.box_h / 2.0 + p.rise)?;
        (self.cover(u, v) >= 1.0).then(|| self.lit(p, u, v))
    }

    /// The face at (u, v), turned a touch brighter toward the light, and a band of light across
    /// it that slides with the tilt, as a reflection would (a smooth bump, cheaper than a bell
    /// curve and the same to the eye).
    fn lit(&self, p: &Pose, u: f32, v: f32) -> [f32; 3] {
        let mut col = self.colour(u, v);
        col = if p.shade < 0.0 { mix(col, [0.0; 3], -p.shade) } else { mix(col, [255.0; 3], p.shade) };
        let q = (u / self.w * 0.42 + v / self.h * 0.58 - p.band) / 0.15;
        let bump = (1.0 - q * q).max(0.0);
        let band = bump * bump * p.sheen;
        if band > 0.0 {
            col = mix(col, [255.0; 3], (self.sheen * band * 0.55).min(0.6));
        }
        col
    }

    /// Its box's top left, from its block's top left: centred across `room`, reaching past its
    /// face above for the tilt.
    pub fn at(&self, room: f32) -> (f32, f32) {
        ((room.max(self.box_w) - self.box_w) / 2.0, -(self.box_h - self.h) / 2.0)
    }

    /// Draws the pixel at (x, y) from the box's top left over `c`/`a`, at opacity `k`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_box(&self, x: f32, y: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let p = &self.now;
        if p.alpha <= 0.0 {
            return;
        }
        let b = p.bounds;
        if x < b[0] || y < b[1] || x > b[2] || y > b[3] {
            return;
        }
        let k = k * p.alpha;
        let (dx, dy) = (x - self.box_w / 2.0, y - self.box_h / 2.0 + p.rise);
        let front = self.unproject(p, dx, dy);
        let cover = front.map_or(0.0, |(u, v)| self.cover(u, v));
        // The shadow, under the card: its footprint a little lower, soft, moving with the tilt
        // (hidden where the card is solid).
        if cover * k < 0.999 {
            let soft = self.soft();
            if let Some((su, sv)) = self.unproject(p, dx - p.shadow.0, dy - p.shadow.1) {
                let d = rounded(su, sv, self.w, self.h, self.corner);
                let s = 1.0 - smoothstep(-soft, soft, d);
                if s > 0.0 {
                    over(c, a, [0.0; 3], 0.22 * s * k);
                }
            }
        }
        let Some((u, v)) = front else { return };
        if cover <= 0.0 {
            return;
        }
        let col = self.lit(p, u, v);
        over(c, a, col, cover * k);
    }
}

impl Widget for Shown {
    fn kind(&self) -> Kind {
        Kind::WalletCard
    }

    /// Its box across (room for the tilt and the shadow), the face down, and half a gap under it
    /// for the shadow.
    fn size(&self) -> (f32, f32) {
        (self.box_w, self.h + HALF * self.dpi)
    }

    /// Its box reaches past the face above and below, for the tilt and the shadow.
    fn reach(&self) -> (f32, f32) {
        let t = self.at(0.0).1;
        (-t, (t + self.box_h - self.size().1).max(0.0))
    }

    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let (l, t) = self.at(at.room);
        let (bx, by) = (x - l, y - t);
        if bx >= 0.0 && by >= 0.0 && bx < self.box_w && by < self.box_h {
            self.paint_box(bx, by, c, a, k);
        }
    }

    /// Always while it's shown, unless motion is reduced.
    fn moving(&self, reduce: bool) -> bool {
        !reduce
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
        assert!(!s.moving(true), "reduce motion: still from the start");
        let rest = s.pose(true);
        assert!(rest.rx > 0.0 && rest.ry < 0.0 && rest.alpha == 1.0);
        // Its centre is the front's centre, whatever the lean.
        let (u, v) = s.unproject(&rest, 0.0, 0.0).unwrap();
        assert!((u - s.w / 2.0).abs() < 0.01 && (v - s.h / 2.0).abs() < 0.01);
        // A corner of the box is outside the card.
        let mut s = s;
        s.frame(true);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        s.paint_box(0.0, 0.0, &mut c, &mut a, 1.0);
        assert!(a < 0.05);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        s.paint_box(s.box_w / 2.0, s.box_h / 2.0, &mut c, &mut a, 1.0);
        assert!(a > 0.99 && c[2] > c[0], "blue in the middle: {c:?}");
    }

    #[test]
    fn tilts_slowly_a_few_degrees() {
        let mut s = Shown::new(&face(), 1.0);
        assert!(s.moving(false));
        let (mut lo, mut hi, mut bands) = (f32::MAX, f32::MIN, (f32::MAX, f32::MIN));
        let mut last = s.tilt_at(Some(0.0));
        for i in 0..2000 {
            let at = 2.0 + i as f32 * 0.01;
            s.start = Instant::now() - Duration::from_secs_f32(at);
            let p = s.pose(false);
            for r in [p.rx, p.ry] {
                assert!(r.abs() <= s.tilt * 1.01, "{at}: {r}");
            }
            // Slow: under a degree a tenth of a second... at 100 fps, a tiny step each frame.
            let now = (p.rx, p.ry);
            if i > 0 {
                assert!((now.0 - last.0).abs() < 0.002 && (now.1 - last.1).abs() < 0.002, "{at}");
            }
            last = now;
            lo = lo.min(p.ry);
            hi = hi.max(p.ry);
            bands = (bands.0.min(p.band), bands.1.max(p.band));
        }
        assert!(hi - lo > s.tilt * 1.5, "it turns both ways: {lo}..{hi}");
        assert!(bands.1 - bands.0 > 0.4, "the sheen follows: {bands:?}");
    }

    /// How long one frame of the card alone takes at 1x and 2x (not a check):
    /// `cargo test --profile quick widgets::wallet_card::tests::frame_time -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn frame_time() {
        for dpi in [1.0, 2.0] {
            let mut s = Shown::new(&face(), dpi);
            s.set_age(4.0);
            s.frame(false);
            let n = 20;
            let at = Instant::now();
            let mut sum = 0.0;
            for _ in 0..n {
                for y in 0..s.box_h as usize {
                    for x in 0..s.box_w as usize {
                        let (mut c, mut a) = ([28.0, 30.0, 36.0], 1.0);
                        s.paint_box(x as f32 + 0.5, y as f32 + 0.5, &mut c, &mut a, 1.0);
                        sum += c[0];
                    }
                }
            }
            println!("{dpi}x: {:.2} ms ({} x {}) {sum}", at.elapsed().as_secs_f64() * 1000.0 / n as f64, s.box_w, s.box_h);
        }
    }

    /// Frames of the card coming in, as PNGs, for a look (not a check): `cargo test --profile quick
    /// widgets::wallet_card::tests::frames -- --ignored`; PANORAM_CARD_FRAMES sets the folder.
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
            for (i, at) in [0.15f32, 0.45, 0.9, 2.0, 3.5, 5.0, 6.5, 8.0, 9.5].iter().enumerate() {
                let mut s = Shown::new(&f, 2.0);
                s.start = Instant::now() - Duration::from_secs_f32(*at);
                s.frame(false);
                let (bw, bh) = (s.box_w as u32, s.box_h as u32);
                let mut img = image::RgbaImage::new(bw, bh);
                for y in 0..bh {
                    for x in 0..bw {
                        // On the bubble's dark glass.
                        let (mut c, mut a) = ([28.0, 30.0, 36.0], 1.0);
                        s.paint_box(x as f32 + 0.5, y as f32 + 0.5, &mut c, &mut a, 1.0);
                        img.put_pixel(x, y, image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255]));
                    }
                }
                img.save(format!("{dir}/{name}-{i}.png")).unwrap();
            }
        }
    }
}

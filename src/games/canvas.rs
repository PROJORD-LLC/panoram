//! A small drawing surface for the game widgets: premultiplied colour, drawn with soft
//! (anti-aliased) edges from distance fields, the way the bubble draws itself. The bubble samples
//! it pixel by pixel ([`Canvas::sample`]) when it paints the game into the bar.
//!
//! Colour is 0 to 255 per channel, premultiplied by alpha (0 to 1), like cards.rs `Fitted`.

pub type Rgb = [f32; 3];

/// What the host draws for the games: text in the bubble's font and Projord's icons. In
/// WebAssembly these are calls out to the host; natively, crate::game_host gives them.
pub trait Ink: Send + Sync {
    /// The coverage of each pixel `s` covers at `px`, baseline starting at (x, y).
    fn text(&self, s: &str, x: f32, y: f32, px: f32, put: &mut dyn FnMut(i64, i64, f32));
    fn width(&self, s: &str, px: f32) -> f32;
    /// An icon's coverage, `size` x `size`, or None for a name not in the set.
    fn glyph(&self, name: &str, size: usize) -> Option<Vec<f32>>;
}

static INK: std::sync::OnceLock<Box<dyn Ink>> = std::sync::OnceLock::new();

/// The host gives its ink once, before any game is drawn.
pub fn set_ink(ink: Box<dyn Ink>) {
    let _ = INK.set(ink);
}

fn ink() -> Option<&'static dyn Ink> {
    INK.get().map(|b| b.as_ref())
}

#[derive(Clone, Default)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
}

#[inline]
pub fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k]
}

#[inline]
pub fn scale(a: Rgb, k: f32) -> Rgb {
    [(a[0] * k).min(255.0), (a[1] * k).min(255.0), (a[2] * k).min(255.0)]
}

/// Signed distance from (px, py) to a rounded rectangle (negative inside).
#[inline]
pub fn round_rect_sd(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let (hx, hy) = (w / 2.0, h / 2.0);
    let qx = (px - x - hx).abs() - (hx - r);
    let qy = (py - y - hy).abs() - (hy - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// A cheap, repeatable hash of a pixel, 0 to 1 (procedural grain).
#[inline]
pub fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65535.0
}

/// Smooth value noise, 0 to 1.
pub fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let a = hash2(xi, yi, seed);
    let b = hash2(xi + 1, yi, seed);
    let c = hash2(xi, yi + 1, seed);
    let d = hash2(xi + 1, yi + 1, seed);
    let top = a + (b - a) * sx;
    let bot = c + (d - c) * sx;
    top + (bot - top) * sy
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0.0; 4]; w * h] }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if self.w != w || self.h != h {
            *self = Canvas::new(w, h);
        }
    }

    pub fn clear(&mut self) {
        self.px.fill([0.0; 4]);
    }

    /// The same pixels as `other` (same size).
    pub fn copy_from(&mut self, other: &Canvas) {
        self.resize(other.w, other.h);
        self.px.copy_from_slice(&other.px);
    }

    /// Paints straight colour `c` at alpha `a` over pixel (i, j).
    #[inline]
    pub fn put(&mut self, i: usize, j: usize, c: Rgb, a: f32) {
        if a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let p = &mut self.px[j * self.w + i];
        let k = 1.0 - a;
        p[0] = c[0] * a + p[0] * k;
        p[1] = c[1] * a + p[1] * k;
        p[2] = c[2] * a + p[2] * k;
        p[3] = a + p[3] * k;
    }

    /// Calls `f` with the centre of each pixel in the box (pixels), painting what it returns:
    /// a straight colour and its alpha.
    pub fn shade(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, mut f: impl FnMut(f32, f32) -> Option<(Rgb, f32)>) {
        let i0 = x0.floor().max(0.0) as usize;
        let j0 = y0.floor().max(0.0) as usize;
        let i1 = (x1.ceil().max(0.0) as usize).min(self.w);
        let j1 = (y1.ceil().max(0.0) as usize).min(self.h);
        for j in j0..j1 {
            let py = j as f32 + 0.5;
            for i in i0..i1 {
                if let Some((c, a)) = f(i as f32 + 0.5, py) {
                    self.put(i, j, c, a);
                }
            }
        }
    }

    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32) {
        self.shade(x - 1.0, y - 1.0, x + w + 1.0, y + h + 1.0, |px, py| {
            let d = round_rect_sd(px, py, x, y, w, h, r);
            let k = (0.5 - d).clamp(0.0, 1.0);
            (k > 0.0).then_some((c, a * k))
        });
    }

    /// An outline `lw` wide, inside the rounded rectangle's edge.
    pub fn round_rect_line(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, lw: f32, c: Rgb, a: f32) {
        self.shade(x - 1.0, y - 1.0, x + w + 1.0, y + h + 1.0, |px, py| {
            let d = round_rect_sd(px, py, x, y, w, h, r);
            let k = (0.5 - d).clamp(0.0, 1.0) * (0.5 + d + lw).clamp(0.0, 1.0);
            (k > 0.0).then_some((c, a * k))
        });
    }

    /// A soft shadow under a rounded rectangle, `blur` pixels wide.
    pub fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, a: f32) {
        let b = blur.max(0.5);
        self.shade(x - b, y - b, x + w + b, y + h + b, |px, py| {
            let d = round_rect_sd(px, py, x, y, w, h, r);
            let k = 1.0 - smooth(-b * 0.5, b, d);
            (k > 0.0).then_some(([0.0; 3], a * k))
        });
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Rgb, a: f32) {
        self.shade(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0, |px, py| {
            let k = (r + 0.5 - (px - cx).hypot(py - cy)).clamp(0.0, 1.0);
            (k > 0.0).then_some((c, a * k))
        });
    }

    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, lw: f32, c: Rgb, a: f32) {
        self.shade(cx - r - lw - 1.0, cy - r - lw - 1.0, cx + r + lw + 1.0, cy + r + lw + 1.0, |px, py| {
            let d = ((px - cx).hypot(py - cy) - r).abs() - lw / 2.0;
            let k = (0.5 - d).clamp(0.0, 1.0);
            (k > 0.0).then_some((c, a * k))
        });
    }

    /// A line with round ends, `lw` wide.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, lw: f32, c: Rgb, a: f32) {
        let h = lw / 2.0 + 1.0;
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        self.shade(x0.min(x1) - h, y0.min(y1) - h, x0.max(x1) + h, y0.max(y1) + h, |px, py| {
            let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
            let d = (px - x0 - t * dx).hypot(py - y0 - t * dy) - lw / 2.0;
            let k = (0.5 - d).clamp(0.0, 1.0);
            (k > 0.0).then_some((c, a * k))
        });
    }

    /// One of Projord's icons ("crown", "zap", ...) `size` pixels square at (x, y), drawn by the
    /// host's [`Ink`].
    pub fn glyph(&mut self, name: &str, x: f32, y: f32, size: usize, c: Rgb, a: f32) {
        let Some(alpha) = ink().and_then(|i| i.glyph(name, size)) else { return };
        let (xi, yi) = (x.round() as i64, y.round() as i64);
        for j in 0..size {
            for i in 0..size {
                let (pi, pj) = (xi + i as i64, yi + j as i64);
                if pi >= 0 && pj >= 0 && (pi as usize) < self.w && (pj as usize) < self.h {
                    self.put(pi as usize, pj as usize, c, a * alpha[j * size + i]);
                }
            }
        }
    }

    /// How wide `s` is in the bubble's font at `px`.
    pub fn text_width(s: &str, px: f32) -> f32 {
        ink().map_or(0.0, |i| i.width(s, px))
    }

    /// `s` at `px`, centred on (cx, cy) (its capital height centred).
    pub fn text_centered(&mut self, s: &str, cx: f32, cy: f32, px: f32, c: Rgb, a: f32) {
        let w = Canvas::text_width(s, px);
        // Inter's capital height is about 0.727 of its size.
        self.text(s, cx - w / 2.0, cy + px * 0.727 / 2.0, px, c, a);
    }

    /// `s` in the bubble's font at `px`, its baseline starting at (x, y).
    pub fn text(&mut self, s: &str, x: f32, y: f32, px: f32, c: Rgb, a: f32) {
        let Some(ink) = ink() else { return };
        ink.text(s, x, y, px, &mut |i, j, cov| {
            if i >= 0 && j >= 0 && (i as usize) < self.w && (j as usize) < self.h {
                self.put(i as usize, j as usize, c, a * cov);
            }
        });
    }

    /// Paints `src` over this canvas with its top-left at (x, y) (whole pixels), at alpha `a`.
    pub fn blit(&mut self, src: &Canvas, x: i64, y: i64, a: f32) {
        let i0 = x.max(0);
        let j0 = y.max(0);
        let i1 = (x + src.w as i64).min(self.w as i64);
        let j1 = (y + src.h as i64).min(self.h as i64);
        for j in j0..j1 {
            let sj = (j - y) as usize;
            for i in i0..i1 {
                let s = src.px[sj * src.w + (i - x) as usize];
                let sa = s[3] * a;
                if sa <= 0.0 {
                    continue;
                }
                let p = &mut self.px[j as usize * self.w + i as usize];
                let k = 1.0 - sa;
                p[0] = s[0] * a + p[0] * k;
                p[1] = s[1] * a + p[1] * k;
                p[2] = s[2] * a + p[2] * k;
                p[3] = sa + p[3] * k;
            }
        }
    }

    /// The straight colour and alpha at a point (pixels), for the bubble to paint.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> Option<(Rgb, f32)> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (i, j) = (x as usize, y as usize);
        if i >= self.w || j >= self.h {
            return None;
        }
        let p = self.px[j * self.w + i];
        (p[3] > 0.002).then(|| ([p[0] / p[3], p[1] / p[3], p[2] / p[3]], p[3]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_have_soft_edges_and_solid_middles() {
        let mut c = Canvas::new(40, 40);
        c.circle(20.0, 20.0, 9.7, [255.0, 0.0, 0.0], 1.0);
        let (col, a) = c.sample(20.0, 20.0).unwrap();
        assert!((a - 1.0).abs() < 1e-4 && (col[0] - 255.0).abs() < 0.01);
        let edge = c.sample(29.0, 20.0).map_or(0.0, |s| s.1);
        assert!(edge > 0.1 && edge < 0.9, "{edge}");
        assert!(c.sample(1.0, 1.0).is_none());
        c.round_rect(2.0, 2.0, 10.0, 10.0, 3.0, [0.0, 255.0, 0.0], 0.5);
        assert!((c.sample(7.0, 7.0).unwrap().1 - 0.5).abs() < 1e-4);
    }

}

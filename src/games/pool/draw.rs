//! Projord's pool table, drawn by code from above with soft light from the top left: dark wood
//! rails, Pano's-blue cloth, pockets with jaws, and balls shaded as spheres in the plans' orb
//! colours, their numbers and stripes turning as they roll. The table is drawn once per size; the
//! balls, cue and guide every frame.

use super::physics::{pockets, Ball, CORNER_MOUTH, H, R, SIDE_MOUTH, W};
use crate::games::canvas::{hash2, mix, noise, scale, smooth, Canvas, Rgb};
use crate::games::palette;

/// The table's measurements in logical pixels for a widget `width` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geo {
    pub width: f32,
    /// From the widget's edge to the cloth: the wood, then the cushion.
    pub border: f32,
    pub cushion: f32,
    /// Logical pixels per metre.
    pub k: f32,
}

impl Geo {
    pub fn new(width: f32) -> Geo {
        let border = (width * 0.058).round();
        let k = (width - 2.0 * border) / W as f32;
        Geo { width, border, cushion: (R as f32 * 1.25 * k).round(), k }
    }
    pub fn height(&self) -> f32 {
        H as f32 * self.k + 2.0 * self.border
    }
    /// Table metres to logical pixels.
    pub fn to_px(&self, p: [f64; 2]) -> (f32, f32) {
        (self.border + p[0] as f32 * self.k, self.border + p[1] as f32 * self.k)
    }
    /// Logical pixels to table metres.
    pub fn to_table(&self, x: f32, y: f32) -> [f64; 2] {
        [((x - self.border) / self.k) as f64, ((y - self.border) / self.k) as f64]
    }
    pub fn ball_r(&self) -> f32 {
        R as f32 * self.k
    }
    /// The spin chooser's middle and radius: on the left rail, halfway down.
    pub fn spin_disc(&self) -> (f32, f32, f32) {
        (self.border * 0.5, self.height() / 2.0, self.border * 0.36)
    }
}

/// The light, from the top left and above.
const LIGHT: [f32; 3] = [-0.42, -0.52, 0.74];

/// The table without balls, `scale` device pixels per logical pixel.
pub fn table(g: &Geo, scale_px: f32) -> Canvas {
    let (w, h) = ((g.width * scale_px).ceil() as usize, (g.height() * scale_px).ceil() as usize);
    let mut c = Canvas::new(w, h);
    let s = scale_px;
    let cloth = palette::cloth();
    let rail = palette::rail();
    let kk = g.k * s;
    let (ox, oy) = (g.border * s, g.border * s);
    let cush = g.cushion * s;
    let corner = palette::style().corner * s;
    let pk = pockets();
    let (wf, hf) = (w as f32, h as f32);
    let (tw, th) = (W as f32 * kk, H as f32 * kk);
    c.shade(0.0, 0.0, wf, hf, |px, py| {
        let edge = crate::games::canvas::round_rect_sd(px, py, 0.0, 0.0, wf, hf, corner);
        let cover = (0.5 - edge).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return None;
        }
        // Table metres (scaled to pixels from the cloth's corner).
        let (tx, ty) = (px - ox, py - oy);
        let out_x = (-tx).max(tx - tw).max(0.0);
        let out_y = (-ty).max(ty - th).max(0.0);
        let out = out_x.max(out_y);
        let grain = |a: f32, b: f32| noise(a / (38.0 * s), b / (2.6 * s), 7) * 0.6 + noise(a / (9.0 * s), b / (1.2 * s), 11) * 0.4;
        let col: Rgb = if out <= 0.0 {
            // Cloth: lit in the middle, a soft shadow along the cushions, a fine weave.
            let (u, v) = (tx / tw - 0.5, ty / th - 0.5);
            let light = 1.06 - 0.22 * (u * u + v * v * 1.6);
            let near = tx.min(tw - tx).min(ty).min(th - ty);
            let shade = 1.0 - 0.22 * (1.0 - smooth(0.0, cush * 0.9, near));
            let weave = 1.0 + (hash2(px as i32, py as i32, 3) - 0.5) * 0.05;
            scale(cloth, light * shade * weave)
        } else if out < cush && !mouth(tx / kk, ty / kk, out / kk) {
            // A cushion: the cloth over rubber, its nose catching the light.
            let t = out / cush;
            let lit = if out_y > out_x { if ty < 0.0 { 1.08 } else { 0.86 } } else if tx < 0.0 { 1.04 } else { 0.9 };
            scale(cloth, lit * (1.12 - 0.3 * t) * (1.0 + (hash2(px as i32, py as i32, 5) - 0.5) * 0.04))
        } else if out < cush {
            // A pocket's mouth: cloth falling away into the dark.
            mix(scale(cloth, 0.7), palette::pocket(), smooth(0.0, cush, out))
        } else {
            // Wood: grain along each rail, a bevel lit from the top left.
            let along_x = out_y > out_x;
            let gr = if along_x { grain(px, py) } else { grain(py, px) };
            let from_out = edge.abs().min(out - cush);
            let bevel = 1.0 + 0.12 * (1.0 - smooth(0.0, 3.0 * s, -edge)) * if py < hf / 2.0 { 1.0 } else { -0.6 } - 0.18 * (1.0 - smooth(0.0, 2.5 * s, out - cush));
            let _ = from_out;
            scale(rail, (0.82 + 0.36 * gr) * bevel)
        };
        Some((col, cover))
    });
    // Pockets: a dark hole with a soft inner edge and a leather rim.
    for p in pk.iter() {
        let (cx, cy) = (ox + p.c[0] as f32 * kk, oy + p.c[1] as f32 * kk);
        let r = p.r as f32 * 0.92 * kk;
        c.ring(cx, cy, r + 1.2 * s, 2.6 * s, scale(rail, 0.55), 0.9);
        c.shade(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0, |px, py| {
            let d = (px - cx).hypot(py - cy);
            let k = (r + 0.5 - d).clamp(0.0, 1.0);
            (k > 0.0).then(|| (mix(palette::pocket(), scale(palette::pocket(), 2.2), smooth(r * 0.55, r, d) * 0.6), k))
        });
    }
    // Sights on the rails.
    let mid = g.border * s * 0.42;
    let dot = 0.0068 * kk;
    let sight = |c: &mut Canvas, x: f32, y: f32| {
        c.circle(x, y, dot * 1.5, scale(rail, 0.6), 0.6);
        c.circle(x, y, dot, palette::text(), 0.7);
    };
    for i in [1, 2, 3, 5, 6, 7] {
        let x = ox + W as f32 * kk * i as f32 / 8.0;
        sight(&mut c, x, mid);
        sight(&mut c, x, hf - mid);
    }
    for j in 1..4 {
        let y = oy + H as f32 * kk * j as f32 / 4.0;
        sight(&mut c, mid, y);
        sight(&mut c, wf - mid, y);
    }
    // The foot spot, where the rack's head sits.
    let (fx, fy) = (ox + super::rules::FOOT[0] as f32 * kk, oy + super::rules::FOOT[1] as f32 * kk);
    c.circle(fx, fy, dot * 0.9, palette::text(), 0.18);
    c
}

/// Whether a point outside the cloth (metres from the cloth's corner, `out` metres beyond its
/// edge) is in a pocket's mouth rather than on a cushion.
fn mouth(tx: f32, ty: f32, out: f32) -> bool {
    let (w, h) = (W as f32, H as f32);
    let along_x = tx.clamp(0.0, w);
    let along_y = ty.clamp(0.0, h);
    let m = CORNER_MOUTH as f32;
    let corner_x = along_x < m - out || along_x > w - m + out;
    let corner_y = along_y < m - out || along_y > h - m + out;
    let side = (tx - w / 2.0).abs() < SIDE_MOUTH as f32 - out * 0.2 && (ty < 0.0 || ty > h);
    let on_long = ty < 0.0 || ty > h;
    (on_long && (corner_x || side)) || (!on_long && corner_y)
}

/// A number drawn once for the balls (alpha in a square `n` pixels a side).
pub struct Numbers {
    pub size: usize,
    pub glyphs: Vec<Canvas>,
}

impl Numbers {
    pub fn new(size: usize) -> Numbers {
        let glyphs = (0..16)
            .map(|n| {
                let mut c = Canvas::new(size, size);
                if n > 0 {
                    let px = size as f32 * if n >= 10 { 0.62 } else { 0.78 };
                    c.text_centered(&n.to_string(), size as f32 / 2.0, size as f32 / 2.0, px, [255.0; 3], 1.0);
                }
                c
            })
            .collect();
        Numbers { size, glyphs }
    }
    fn alpha(&self, n: u8, u: f32, v: f32) -> f32 {
        // u, v from -1 to 1 across the disc.
        let g = &self.glyphs[n as usize];
        let (i, j) = (((u * 0.5 + 0.5) * g.w as f32) as isize, ((v * 0.5 + 0.5) * g.h as f32) as isize);
        if i < 0 || j < 0 || i as usize >= g.w || j as usize >= g.h {
            return 0.0;
        }
        g.px[j as usize * g.w + i as usize][3]
    }
}

/// The soft shadow a ball casts, away from the light.
pub fn ball_shadow(c: &mut Canvas, cx: f32, cy: f32, r: f32, a: f32) {
    let (sx, sy) = (cx + r * 0.32, cy + r * 0.42);
    c.shade(sx - r * 1.6, sy - r * 1.6, sx + r * 1.6, sy + r * 1.6, |px, py| {
        let d = ((px - sx) / 1.08).hypot((py - sy) / 0.98) / r;
        let k = 1.0 - smooth(0.6, 1.35, d);
        (k > 0.0).then_some(([0.0; 3], a * k))
    });
}

/// A ball as a lit sphere at (cx, cy), `r` pixels, turned by its rotation.
pub fn ball(c: &mut Canvas, b: &Ball, cx: f32, cy: f32, r: f32, nums: &Numbers, a: f32) {
    let [hi, body, rim] = palette::ball(b.n);
    let white = palette::ball_white();
    let ink = palette::ball_ink();
    let cue_dot = palette::ball(2)[1];
    let rot = b.rot.map(|row| row.map(|v| v as f32));
    let stripe = b.n >= 9;
    let l = {
        let n = (LIGHT[0] * LIGHT[0] + LIGHT[1] * LIGHT[1] + LIGHT[2] * LIGHT[2]).sqrt();
        [LIGHT[0] / n, LIGHT[1] / n, LIGHT[2] / n]
    };
    let hv = {
        let v = [l[0], l[1], l[2] + 1.0];
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / n, v[1] / n, v[2] / n]
    };
    c.shade(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0, |px, py| {
        let (dx, dy) = ((px - cx) / r, (py - cy) / r);
        let d = dx.hypot(dy);
        let cover = ((1.0 - d) * r + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return None;
        }
        let dz = (1.0 - (d * d).min(1.0)).sqrt();
        let n = [dx.min(1.0), dy.min(1.0), dz];
        // The point on the ball facing us, in the ball's own frame.
        let p = [rot[0][0] * n[0] + rot[0][1] * n[1] + rot[0][2] * n[2], rot[1][0] * n[0] + rot[1][1] * n[1] + rot[1][2] * n[2], rot[2][0] * n[0] + rot[2][1] * n[1] + rot[2][2] * n[2]];
        let mut col = match b.n {
            0 => {
                // The cue ball: four small dots of Pano's blue, so its spin shows.
                let dot = [p[0].abs() > 0.96, p[1].abs() > 0.96].iter().any(|&x| x);
                if dot {
                    cue_dot
                } else {
                    white
                }
            }
            _ => {
                let base = if stripe && p[1].abs() > 0.68 { white } else { body };
                // The number on a white disc at each pole.
                if p[2].abs() > 0.88 {
                    let s = if p[2] > 0.0 { 1.0 } else { -1.0 };
                    let (u, v) = (p[0] * s / 0.47, p[1] / 0.47);
                    let num = nums.alpha(b.n, u, v);
                                        let edge = smooth(0.88, 0.9, p[2].abs());
                    mix(base, mix(white, ink, num), edge)
                } else {
                    base
                }
            }
        };
        // The orb look: the rim colour at the edge, the highlight colour where it's lit.
        let ndl = (n[0] * l[0] + n[1] * l[1] + n[2] * l[2]).max(0.0);
        let rimk = (1.0 - dz).powf(1.6);
        col = mix(col, scale(rim, 0.8), rimk * 0.35);
        col = scale(col, 0.42 + 0.68 * ndl);
        col = mix(col, hi, (ndl * ndl * 0.18).min(0.18));
        let spec = (n[0] * hv[0] + n[1] * hv[1] + n[2] * hv[2]).max(0.0).powf(70.0);
        col = mix(col, palette::light(), (spec * 0.9).min(1.0));
        Some((col, cover * a))
    });
}

/// The cue, its tip `gap` pixels behind the cue ball's edge, pointing along `angle`.
pub fn cue(c: &mut Canvas, cx: f32, cy: f32, r: f32, angle: f32, gap: f32, len: f32, a: f32) {
    let (s, co) = angle.sin_cos();
    let (dx, dy) = (co, s);
    // The tip's centre, then the cue runs back from it.
    let (tx, ty) = (cx - dx * (r + gap), cy - dy * (r + gap));
    let (ex, ey) = (tx - dx * len, ty - dy * len);
    let tip_w = r * 0.34;
    let butt_w = r * 0.62;
    let shaft = palette::cue_shaft();
    let butt = palette::cue_butt();
    let ring = palette::ball(2)[1];
    let tipc = mix(palette::ball(2)[2], palette::fill(), 0.5);
    let ferrule = palette::text();
    // Its shadow on the cloth.
    let (sx, sy) = (r * 0.5, r * 0.7);
    let bb = |x0: f32, y0: f32, x1: f32, y1: f32, m: f32| (x0.min(x1) - m, y0.min(y1) - m, x0.max(x1) + m, y0.max(y1) + m);
    let (x0, y0, x1, y1) = bb(tx + sx, ty + sy, ex + sx, ey + sy, butt_w * 2.0);
    c.shade(x0, y0, x1, y1, |px, py| {
        let (vx, vy) = (px - tx - sx, py - ty - sy);
        let along = -(vx * dx + vy * dy);
        let across = (vx * -dy + vy * dx).abs();
        if along < 0.0 || along > len {
            return None;
        }
        let hw = tip_w + (butt_w - tip_w) * along / len;
        let k = 1.0 - smooth(hw * 0.6, hw * 1.8, across);
        (k > 0.0).then_some(([0.0; 3], 0.25 * a * k))
    });
    let (x0, y0, x1, y1) = bb(tx, ty, ex, ey, butt_w + 2.0);
    c.shade(x0, y0, x1, y1, |px, py| {
        let (vx, vy) = (px - tx, py - ty);
        let along = -(vx * dx + vy * dy);
        let across = vx * -dy + vy * dx;
        if along < -0.5 || along > len + 0.5 {
            return None;
        }
        let hw = tip_w + (butt_w - tip_w) * (along / len).clamp(0.0, 1.0);
        let cover = (hw + 0.5 - across.abs()).clamp(0.0, 1.0) * (along + 0.5).clamp(0.0, 1.0) * (len + 0.5 - along).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return None;
        }
        let f = along / len;
        let col = if f < 0.012 {
            tipc
        } else if f < 0.035 {
            ferrule
        } else if f < 0.62 {
            shaft
        } else if f < 0.64 || (0.96..0.975).contains(&f) {
            ring
        } else {
            butt
        };
        // Round: lit along the side facing the light.
        let t = (across / hw).clamp(-1.0, 1.0);
        let facing = (1.0 - t * t).sqrt() * 0.7 + (-t * (dy * LIGHT[0] - dx * LIGHT[1]).signum()) * 0.25;
        let col = scale(col, 0.55 + 0.55 * facing.max(0.0));
        let spec = (1.0 - ((t + 0.35).abs() / 0.18).min(1.0)).max(0.0);
        Some((mix(col, palette::light(), spec * 0.35), cover * a))
    });
}

/// The aiming guide: dots to where the cue ball meets the first ball (a ring there), and short
/// lines for where each goes after.
pub fn guide(c: &mut Canvas, from: (f32, f32), ghost: (f32, f32), r: f32, object: Option<((f32, f32), (f32, f32))>, cue_after: Option<(f32, f32)>, s: f32) {
    let col = palette::text();
    let (dx, dy) = (ghost.0 - from.0, ghost.1 - from.1);
    let l = dx.hypot(dy);
    if l > 1.0 {
        let (ux, uy) = (dx / l, dy / l);
        let step = r * 1.1;
        let mut d = r * 1.6;
        while d < l - r * 1.2 {
            c.circle(from.0 + ux * d, from.1 + uy * d, (r * 0.13).max(0.8 * s), col, 0.5);
            d += step;
        }
    }
    c.ring(ghost.0, ghost.1, r, 1.2 * s, col, 0.55);
    if let Some((o, dir)) = object {
        c.line(o.0 + dir.0 * r * 1.2, o.1 + dir.1 * r * 1.2, o.0 + dir.0 * r * 5.0, o.1 + dir.1 * r * 5.0, 1.4 * s, col, 0.45);
    }
    if let Some(t) = cue_after {
        c.line(ghost.0 + t.0 * r * 1.2, ghost.1 + t.1 * r * 1.2, ghost.0 + t.0 * r * 3.4, ghost.1 + t.1 * r * 3.4, 1.2 * s, col, 0.28);
    }
}

/// The spin chooser: a small cue ball with a dot where the tip will meet it.
pub fn spin_disc(c: &mut Canvas, cx: f32, cy: f32, r: f32, follow: f32, side: f32, a: f32) {
    let mut b = Ball::new(0, [0.0; 2]);
    b.rot = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
    ball_shadow(c, cx, cy, r, 0.3 * a);
    let nums = Numbers { size: 1, glyphs: vec![Canvas::new(1, 1); 16] };
    ball(c, &b, cx, cy, r, &nums, a);
    c.ring(cx, cy, r * 0.62, 0.8, palette::fill(), 0.18 * a);
    c.circle(cx + side * r * 0.62, cy - follow * r * 0.62, (r * 0.2).max(1.5), palette::ball(2)[1], a);
}

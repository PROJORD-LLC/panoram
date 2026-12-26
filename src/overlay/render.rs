//! Drawing the bar into a pixel buffer, the same on every platform, and where the orb was drawn.

use super::*;

impl Bar {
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
        let style = look();
        let (x, y, w, h) = (self.x.p, self.y.p, self.w.p, self.h.p);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        // Squash and stretch: longer along the way it's moving, by its speed; same area.
        let speed = self.x.v.hypot(self.y.v) / dpi;
        let st = if self.reduce { 0.0 } else { (speed * 0.00005).min(MAX_STRETCH) };
        let ang = self.y.v.atan2(self.x.v);
        let (sa, ca) = ang.sin_cos();
        let rad = (crate::bar_style::BUBBLE_R * dpi).min(h / 2.0);
        let col = self.colors[1];
        let fade = self.fade.clamp(0.0, 1.0);
        // The very first start: the dark circle behind the orb, still growing in (None: full). It
        // grows out from the orb's edge, a thin ring first, thickening to the bar's edge; behind
        // the orb it darkens in step, so the orb alone shows while held.
        let orb_edge = crate::orb::ORB_R * dpi;
        let hole = (self.hole < 1.0).then_some((orb_edge + (rad - orb_edge) * self.hole, self.hole));

        // The orb and its states (orb.rs), worked out once for this frame.
        let confirm = self.content.as_ref().is_some_and(|c| c.tone == Tone::Confirm);
        // Waiting for your yes: red and still, so no breath.
        let breath = if self.busy && !self.reduce && !confirm { 1.0 + 0.07 * (t * std::f32::consts::TAU / 1.6).sin() } else { 1.0 };
        let listen = if self.voice_on && !self.closing && !self.reduce { self.level.min(1.0) } else { 0.0 };
        publish_orb(x + ORB_C * dpi, y + ORB_C * dpi, self.colors, dpi);
        let orb = self.orb.frame(&crate::orb::Look {
            x: x + ORB_C * dpi,
            y: y + ORB_C * dpi,
            dpi,
            t,
            colors: self.colors,
            breath,
            listen,
            pitch: self.pitch,
            reduce: self.reduce,
        });
        // Where a message came from: its icons start the text, which moves over for them.
        let icons_k = self.sources.k.p.clamp(0.0, 1.0);
        let icons_x = x + CONTENT_X * dpi;
        let icons_on = self.sources.len() > 0;

        // Text: shown once the bar has widened past the orb, faded at the right and bottom edges
        // while the bar is still growing or shrinking, never closer than the padding to the edge.
        let block = self.block();
        let widen = ((w - WIDEN_FROM * dpi) / (WIDEN_OVER * dpi)).clamp(0.0, 1.0);
        let (tw, th) = (self.target.2, self.target.3);
        let gx = ((tw - w).abs() / (FADE_X_OVER * dpi)).min(1.0);
        let gy = ((th - h).abs() / (FADE_Y_OVER * dpi)).min(1.0);
        let (ex, fade_x) = (x + w - PAD * dpi, FADE_X * dpi * gx);
        let (ey, fade_y) = (y + h - FADE_BOTTOM * dpi, FADE_Y * dpi * gy);
        let (text_x, text_y) = (x + CONTENT_X * dpi + self.sources.width(dpi) * icons_k + self.lane_icons.width(dpi), y + PAD * dpi);
        let lanes_on = self.lane_icons.on();
        let lane_line = LINE * self.content.as_ref().map_or(1.0, |c| c.fit) * dpi;
        let word_alpha: Vec<f32> = self.content.as_ref().map(|c| c.word_alpha(t)).unwrap_or_default();

        let sdf = |lx: f32, ly: f32| {
            let qx = lx.abs() - (w / 2.0 - rad);
            let qy = ly.abs() - (h / 2.0 - rad);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad
        };

        // The widgets (bar_media.rs), under the words.
        let has_media = !self.media.is_empty() && widen > 0.0;
        let (media_x, media_y) = self.media_origin();
        // The words end above the widgets: while the widgets' top eases down to make room for
        // more lines, the lines not yet clear of it fade in as it passes (at rest, nothing fades).
        let half = crate::bar_style::HALF * dpi;
        let words_end = if has_media { media_y - half } else { f32::INFINITY };

        // Only the payment card tilting, at full size and still otherwise: the last frame, with
        // just the card's box drawn again (a full frame of a big bubble costs many times more).
        // At full size and resting, a pixel under a solid payment card is only the card's.
        let solid_ok = has_media && widen >= 1.0 && (sc - 1.0).abs() < 1e-3 && st < 1e-4 && hole.is_none();
        let still = self.media.card_moving() && !self.animating_besides_card() && (sc - 1.0).abs() < 1e-3 && st < 1e-4;
        let key = still.then(|| self.still_key(ox, oy, bw, bh));
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        // The card's pixels in this frame, a little over (left, top, right, bottom).
        let card = self.media.card_drawn().map_or([0; 4], |b| {
            let px = |v: f32, o: f32, n: usize| ((v - o).max(0.0) as usize).min(n);
            [px(media_x + b[0] - 2.0, ox, bw), px(media_y + b[1] - 2.0, oy, bh), px(media_x + b[2] + 3.0, ox, bw), px(media_y + b[3] + 3.0, oy, bh)]
        });
        let (mut rows, mut cols) = (0..bh, 0..bw);
        if let (Some(k), Some(l)) = (key, last.as_ref()) {
            if l.key == k && l.buf.len() == bw * bh * 4 && buf.len() >= l.buf.len() {
                buf[..l.buf.len()].copy_from_slice(&l.buf);
                // Where it was and where it is now.
                let (i0, j0, i1, j1) = (card[0].min(l.card[0]), card[1].min(l.card[1]), card[2].max(l.card[2]), card[3].max(l.card[3]));
                (rows, cols) = (j0..j1.max(j0), i0..i1.max(i0));
                for j in rows.clone() {
                    buf[(j * bw + cols.start) * 4..(j * bw + cols.end) * 4].fill(0);
                }
            }
        }

        for j in rows {
            let py = oy + j as f32 + 0.5;
            for i in cols.clone() {
                let px = ox + i as f32 + 0.5;
                // Under a solid payment card (bar_media.rs), well inside the bubble, nothing else
                // shows: only the card is drawn.
                if solid_ok
                    && ((px > x + 1.0 && px < x + w - 1.0 && py > y + rad && py < y + h - rad) || (px > x + rad && px < x + w - rad && py > y + 1.0 && py < y + h - 1.0))
                    && px < ex - fade_x
                    && py < ey - fade_y
                {
                    if let Some(c) = self.media.solid(px - media_x, py - media_y) {
                        let o = (j * bw + i) * 4;
                        let a = fade;
                        buf[o..o + 4].copy_from_slice(&[(c[2] * a) as u8, (c[1] * a) as u8, (c[0] * a) as u8, (a * 255.0) as u8]);
                        continue;
                    }
                }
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
                let (bx, by) = (cx + lx, cy + ly);
                if cover > 0.0 {
                    // Frosted: what's behind, blurred and darkened; plain dark without a picture.
                    let fill = match hole {
                        Some((r, k)) if k > 0.0 => {
                            let d = lx.hypot(ly);
                            let behind = k + (1.0 - k) * smoothstep(orb_edge - HOLE_SOFT * dpi, orb_edge, d);
                            cover.min(0.5 - (d - r) * sc) * behind
                        }
                        Some(_) => 0.0,
                        None => cover,
                    };
                    match &self.backdrop {
                        Some(bd) => over(&mut c, &mut a, mix(bd.at(px, py), style.fill, BLUR_TINT), fill),
                        None => over(&mut c, &mut a, style.fill, fill * NO_FROST),
                    }
                    orb.paint(bx, by, cover, &mut c, &mut a);
                    if icons_on && widen > 0.0 {
                        self.sources.paint(bx, by, icons_x, y + ORB_C * dpi, dpi, (widen * 1.5).min(1.0) * cover, &mut c, &mut a);
                    }
                    if lanes_on && widen > 0.0 {
                        self.lane_icons.paint(bx, by, icons_x, text_y, lane_line, (widen * 1.5).min(1.0) * cover, &mut c, &mut a);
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
                                let fm = ((words_end - by) / half).clamp(0.0, 1.0);
                                let ta = m as f32 / 255.0 * wa * widen * fr * fb * fm * cover;
                                if ta > 0.0 {
                                    let is_link = b.word[k] > 0 && b.link.get(b.word[k] as usize - 1).is_some_and(|&l| l > 0);
                                    over(&mut c, &mut a, if is_link { style.link } else { style.text }, ta);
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
        match (key, last.as_mut()) {
            (Some(key), Some(l)) => {
                l.key = key;
                l.card = card;
                l.buf.clear();
                l.buf.extend_from_slice(&buf[..bw * bh * 4]);
            }
            (Some(key), None) => *last = Some(LastFrame { key, buf: buf[..bw * bh * 4].to_vec(), card }),
            (None, _) => *last = None,
        }
    }
}

/// Paints `src` at alpha `sa` over the straight colour `c` with alpha `a`.
#[inline]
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

/// Where the orb is on screen and its colours, from the bar's last frame, for Panoram's on-screen
/// pointer to come out of (pointer.rs).
static ORB_SPOT: std::sync::Mutex<Option<(f32, f32, [[f32; 3]; 3], f32, std::time::Instant)>> = std::sync::Mutex::new(None);

fn publish_orb(x: f32, y: f32, colors: [[f32; 3]; 3], dpi: f32) {
    if let Ok(mut s) = ORB_SPOT.lock() {
        *s = Some((x, y, colors, dpi, std::time::Instant::now()));
    }
}

/// The orb's centre (screen pixels), its colours and scale, while the bar is showing (drawn in
/// the last half second).
pub fn orb_spot() -> Option<((f32, f32), [[f32; 3]; 3], f32)> {
    let s = ORB_SPOT.lock().ok()?;
    let (x, y, c, dpi, at) = (*s)?;
    (at.elapsed().as_secs_f32() < 0.5).then_some(((x, y), c, dpi))
}

/// The orb's colours: the bar's last ones, else its blue.
pub fn orb_colors() -> [[f32; 3]; 3] {
    ORB_SPOT.lock().ok().and_then(|s| s.map(|v| v.2)).unwrap_or_else(|| tone("pro"))
}

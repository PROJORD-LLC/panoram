//! The audio player widget (plan part O, "Media in the bar"): what's playing on this computer
//! (media.rs) or the clip Pano plays (clip/), in a panel: the cover (or a default one when there's
//! none), the title and who it's by, and the track under them, a line with rounded ends whose
//! played part fills smoothly as it plays. A video clip shows its picture above them, as wide as
//! the row and at most VIDEO_MAX_H tall, with the one corner.
//!
//! It comes up by itself when something with a length starts playing and stays until the sound
//! ends, stops or closes, or the person closes it (media.rs).

use super::{image_px, panel, rounded, text_px, At, Fitted, Kind, Widget};
use crate::bar_style::{look, BLOCK_W, CORNER, GAP, HALF, LIGHT, LINE, MIN_TEXT_W, PAD, PIC, TEXT_PX, TRACK, VIDEO_MAX_H};
use crate::ease::mix;
use crate::overlay::{layout, over, TextBlock};

/// A video clip's picture: its box and the latest frame fitted into it.
pub(crate) struct Video {
    w: f32,
    h: f32,
    frame: Option<Fitted>,
    version: u64,
}

pub struct Player {
    cover: Option<Fitted>,
    text: TextBlock,
    /// The row's height (the picture's, or the words and track's when taller), and the words'
    /// and the track's tops within it.
    row_h: f32,
    text_y: f32,
    track_y: f32,
    /// The words' and track's width.
    w: f32,
    pub(crate) now: crate::media::Now,
    /// A video's picture above the row (with the gap under it), and the height it takes (0
    /// without one).
    video: Option<Video>,
    top: f32,
    dpi: f32,
}

impl Player {
    /// Lays out what's playing within `max_w`. `old` is the player showing before, whose video
    /// frame carries over a relayout.
    pub fn new(now: crate::media::Now, dpi: f32, max_w: f32, old: Option<Player>) -> Player {
        let d = dpi;
        let (pad, pic, gap) = (PAD * d, PIC * d, GAP * d);
        // The words' room: the panel's inside, less the cover and its gap.
        let text_w = (max_w - 2.0 * pad - pic - gap).max(MIN_TEXT_W * d);
        let title = if now.title.trim().is_empty() { crate::media::app_name(&now.app) } else { now.title.clone() };
        let mut lines: Vec<(&str, bool, usize)> = vec![(title.as_str(), false, 1)];
        if !now.artist.trim().is_empty() {
            // A clip's credit (a found sound's creator, licence and source) wraps rather than
            // being cut: the licence asks for all of it (scale, don't drop).
            let most = if crate::clip::active() { 3 } else { 1 };
            lines.push((now.artist.as_str(), false, most));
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
        let mut old_video = old.and_then(|p| p.video);
        let video = crate::clip::state().and_then(|c| c.video).filter(|(vw, vh)| *vw > 0 && *vh > 0).map(|(vw, vh)| {
            let full = pic + gap + w;
            let (mut bw, mut bh) = (full, full * vh as f32 / vw as f32);
            if bh > VIDEO_MAX_H * d {
                bh = VIDEO_MAX_H * d;
                bw = bh * vw as f32 / vh as f32;
            }
            let (bw, bh) = (bw.floor(), bh.floor());
            // The frame already showing carries over a relayout.
            let old = old_video.take().filter(|v| v.w == bw && v.h == bh);
            old.unwrap_or(Video { w: bw, h: bh, frame: None, version: 0 })
        });
        let top = video.as_ref().map_or(0.0, |v| v.h + gap);
        Player { cover, text, row_h, text_y, track_y, w, now, video, top, dpi }
    }

    /// A new picture from the video: fitted into its box now, drawn on the next frame.
    pub fn take_frame(&mut self) {
        if let Some(v) = self.video.as_mut() {
            if let Some((pic, version)) = crate::clip::frame().filter(|(_, n)| *n != v.version) {
                v.frame = Some(pic.fit(v.w.max(v.h) as usize));
                v.version = version;
            }
        }
    }
}

impl Widget for Player {
    fn kind(&self) -> Kind {
        Kind::Player
    }

    /// The panel's size round it.
    fn size(&self) -> (f32, f32) {
        let d = self.dpi;
        let inner = (PIC + GAP) * d + self.w;
        (inner.max(self.video.as_ref().map_or(0.0, |v| v.w)) + 2.0 * PAD * d, self.top + self.row_h + 2.0 * PAD * d)
    }

    /// A pixel of the panel: the video above, then the cover, the words and the track.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let (w, h) = self.size();
        if panel(x, y, w.max(at.room), h, d, c, a, k) <= 0.0 {
            return;
        }
        let (pad, pic, gap) = (PAD * d, PIC * d, GAP * d);
        let (x, y) = (x - pad, y - pad);
        if x < 0.0 || y < 0.0 {
            return;
        }
        if let Some(v) = self.video.as_ref().filter(|_| y < self.top) {
            if let Some(f) = &v.frame {
                video_px(f, x, y, v.w, v.h, d, c, a, k);
            }
            return;
        }
        let y = y - self.top;
        if y >= self.row_h {
            return;
        }
        if x < pic {
            let py = y - (self.row_h - pic) / 2.0;
            if (0.0..pic).contains(&py) {
                match &self.cover {
                    Some(f) => image_px(f, x, py, pic, d, c, a, k),
                    None => default_cover(x, py, pic, d, c, a, k),
                }
            }
        } else {
            let tx = x - pic - gap;
            text_px(&self.text, tx, y - self.text_y, c, a, k);
            track_px(tx, y - self.track_y, self.w, TRACK * d, self.now.fraction(), c, a, k);
        }
    }

    /// The track fills on while it plays (what it shows changing, so with Reduce Motion too).
    fn moving(&self, _reduce: bool) -> bool {
        self.now.playing
    }
}

/// A video frame, centred in its box, with the one corner; the bubble's own dark where the frame
/// doesn't reach.
#[allow(clippy::too_many_arguments)]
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
    bg = mix(bg, LIGHT, (1.0 - hl).powi(2) * 0.35);
    over(c, a, bg, edge * k);
    // A note: a round head and a stem.
    let (hx, hy, hr) = (size * 0.42, size * 0.66, size * 0.12);
    let head = (hr - (x - hx).hypot((y - hy) * 1.25) + 0.5).clamp(0.0, 1.0);
    let sx = hx + hr - 1.0 * d;
    let stem = if y > size * 0.26 && y < hy && (x - sx).abs() < 1.5 * d { 1.0 } else { 0.0 };
    let flag = if y > size * 0.26 && y < size * 0.36 && x > sx && x < sx + size * 0.16 - (y - size * 0.26) * 0.6 { 1.0 } else { 0.0 };
    let m = head.max(stem).max(flag);
    if m > 0.0 {
        over(c, a, LIGHT, m * 0.92 * edge * k);
    }
}

/// The track: a rounded line; the played part in the text colour, its end round too, the rest as
/// faint as a hairline.
#[allow(clippy::too_many_arguments)]
pub(super) fn track_px(x: f32, y: f32, w: f32, h: f32, frac: Option<f32>, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let r = h / 2.0;
    let (cy, cx) = (y - r, x.clamp(r, (w - r).max(r)));
    let dist = (x - cx).hypot(cy);
    let cover = (r + 0.5 - dist).clamp(0.0, 1.0);
    if cover <= 0.0 {
        return;
    }
    over(c, a, look().text, look().line * cover * k);
    // Unknown length: the whole line faint; known: filled up to where it is, a rounded line of
    // its own (anti-aliased at fractions of a pixel).
    if let Some(f) = frac {
        let end = f.clamp(0.0, 1.0) * w;
        let fx = x.clamp(r, (end - r).max(r));
        let fill = (r + 0.5 - (x - fx).hypot(cy)).clamp(0.0, 1.0);
        if fill > 0.0 && end > 0.5 {
            over(c, a, look().text, fill * k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

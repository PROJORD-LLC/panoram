//! While Panoram is on, a bubble in Panoram's colors sits at the top center of the screen. It rests
//! at zero size, grows to full size as soon as you start talking, and reacts to your voice: its
//! edge ripples with your pitch and waves roll outward with your volume. When you stop talking it
//! shrinks back to nothing.
//!
//! Just below it, a dark pill captions what Panoram is doing ("Clicking", "Typing “hello”"), one
//! action at a time; it fades away a few seconds after the last one.
//!
//! The bubble is a click-through, always-on-top layered window. When a program comes to the front
//! (or the bubble appears) it's put back on top, so full-screen games that make their own window
//! topmost don't cover it. marked `WDA_EXCLUDEFROMCAPTURE`:
//! Windows draws it for you but leaves it out of every screen capture. So the AI never sees it in
//! screenshots, and the screen-change detector never reacts to it.

#[cfg(windows)]
pub use imp::Overlay;

#[cfg(not(windows))]
pub struct Overlay;
#[cfg(not(windows))]
impl Overlay {
    pub fn show(
        _voice: std::sync::Arc<crate::meter::VoiceMeter>,
        _captions: std::sync::Arc<crate::ui_state::Captions>,
    ) -> Overlay {
        Overlay
    }
    pub fn hide(&self) {}
}

/// Brand colors.
const BLUE: [f32; 3] = [18.0, 104.0, 255.0];
const CYAN: [f32; 3] = [112.0, 214.0, 255.0];
const LAVENDER: [f32; 3] = [196.0, 178.0, 255.0];

/// Sizes at 100% display scaling, in pixels.
const BUBBLE_R: f32 = 26.0;
/// The bubble's square drawing area, and the overlay window's width (wide enough for captions).
const WINDOW: f32 = 220.0;
const WINDOW_W: f32 = 520.0;
const TOP_GAP: f32 = 14.0;

struct Ripple {
    born: f32,
    strength: f32,
    speed: f32,
    phase: f32,
}

const RIPPLE_LIFE: f32 = 1.2;
const ANGLES: usize = 512;

/// The animation state, advanced once per frame.
struct Bubble {
    t: f32,
    scale: f32,
    level: f32,
    pitch: f32,
    hold_until: f32,
    last_ripple: f32,
    ripples: Vec<Ripple>,
    dpi: f32,
}

impl Bubble {
    fn new(dpi: f32) -> Bubble {
        Bubble {
            t: 0.0,
            scale: 0.0,
            level: 0.0,
            pitch: 0.4,
            hold_until: -1.0,
            last_ripple: -10.0,
            ripples: Vec::new(),
            dpi,
        }
    }

    /// `busy`: Panoram is transcribing, deciding or acting. The bubble stays up until it's done
    /// and nobody is talking.
    fn step(&mut self, dt: f32, voice: crate::meter::Reading, busy: bool) {
        self.t += dt;
        let t = self.t;
        if voice.active || busy {
            self.hold_until = t + 0.35;
        }
        let target = if t < self.hold_until { 1.0 } else { 0.0 };
        let k = if target > self.scale { 9.0 } else { 5.0 };
        self.scale += (target - self.scale) * (1.0 - (-k * dt).exp());
        if self.scale < 0.001 && target == 0.0 {
            self.scale = 0.0;
        }

        // Working quietly: a slow, gentle breath (too small to send out waves).
        let lvl_target = if voice.active {
            voice.level
        } else if busy {
            0.035 + 0.03 * (t * 2.6).sin()
        } else {
            0.0
        };
        let k = if lvl_target > self.level { 22.0 } else { 7.0 };
        self.level += (lvl_target - self.level) * (1.0 - (-k * dt).exp());
        self.pitch += (voice.pitch - self.pitch) * (1.0 - (-5.0 * dt).exp());

        // Higher voices send waves out more often; louder ones send stronger, faster waves.
        let interval = 0.55 - 0.33 * self.pitch;
        if self.scale > 0.6 && self.level > 0.08 && t - self.last_ripple >= interval {
            self.last_ripple = t;
            self.ripples.push(Ripple {
                born: t,
                strength: (0.35 + 0.65 * self.level).min(1.0),
                speed: (45.0 + 70.0 * self.level) * self.dpi,
                phase: t * 2.3,
            });
        }
        self.ripples.retain(|r| t - r.born < RIPPLE_LIFE);
    }

    fn visible(&self) -> bool {
        self.scale > 0.0 || !self.ripples.is_empty()
    }

    /// Draws one frame into a cleared, premultiplied BGRA buffer of `w` x `h` pixels, with the
    /// bubble centered horizontally at height `cy`.
    fn render(&self, buf: &mut [u8], w: usize, h: usize, cy: f32) {
        if !self.visible() {
            return;
        }
        let t = self.t;
        let s = self.scale;
        // A slight overshoot while growing makes it feel springy.
        let grow = s * (1.0 + 0.12 * (s * std::f32::consts::PI).sin());
        let r0 = BUBBLE_R * self.dpi * grow * (1.0 + 0.18 * self.level);
        let amp = (0.018 + 0.06 * self.level) * s;
        let p = self.pitch;

        // Edge radius and color mix per angle, computed once per frame.
        let mut edge = [0f32; ANGLES];
        let mut hue = [0f32; ANGLES];
        for (i, (e, h)) in edge.iter_mut().zip(hue.iter_mut()).enumerate() {
            let th = i as f32 / ANGLES as f32 * std::f32::consts::TAU - std::f32::consts::PI;
            let w = 0.5 * (2.0 * th + t * 0.9).sin()
                + (1.0 - p) * (3.0 * th + t * 2.1).sin()
                + p * (6.0 * th - t * 3.4).sin()
                + 0.25 * p * (8.0 * th + t * 4.7).sin();
            *e = r0 * (1.0 + amp * w);
            *h = 0.5 + 0.5 * (th + t * 0.8).sin();
        }

        let cx = w as f32 / 2.0;
        let glow_w = (5.0 + 12.0 * self.level) * self.dpi;
        // Far enough out that the glow has faded to nothing (e^-5 < 1%).
        let glow_reach = if s > 0.0 { r0 * (1.0 + amp) + 5.0 * glow_w } else { 0.0 };
        let max_r = self
            .ripples
            .iter()
            .map(|r| r0.max(6.0 * self.dpi) + (t - r.born) * r.speed + 6.0 * self.dpi)
            .fold(glow_reach, f32::max)
            .min(h as f32 / 2.0);
        let y0 = (cy - max_r).floor().max(0.0) as usize;
        let y1 = ((cy + max_r).ceil() as usize).min(h);
        let x0 = (cx - max_r).floor().max(0.0) as usize;
        let x1 = ((cx + max_r).ceil() as usize).min(w);
        let hl = (cx - 0.35 * r0, cy - 0.4 * r0);
        let glow_w = (5.0 + 12.0 * self.level) * self.dpi;

        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                if d > max_r {
                    continue;
                }
                let th = dy.atan2(dx);
                let ai = (((th + std::f32::consts::PI) / std::f32::consts::TAU * ANGLES as f32) as usize)
                    .min(ANGLES - 1);
                let re = edge[ai];
                let u = hue[ai];

                // Underneath: a soft glow and the outgoing waves.
                let (mut a, mut c) = (0.0f32, [0.0f32; 3]);
                if d > re && s > 0.0 {
                    let g = (-(d - re) / glow_w).exp() * (0.25 + 0.45 * self.level) * s;
                    a = g;
                    c = mix(BLUE, CYAN, 0.3 + 0.5 * u);
                }
                for r in &self.ripples {
                    let age = t - r.born;
                    let life = 1.0 - age / RIPPLE_LIFE;
                    let rr = (r0.max(6.0 * self.dpi) + age * r.speed)
                        * (1.0 + 0.04 * r.strength * (4.0 * th + r.phase).sin());
                    let width = (1.2 + 1.8 * r.strength) * self.dpi;
                    let ring = (1.0 - (d - rr).abs() / width).max(0.0);
                    if ring > 0.0 {
                        let ra = ring * r.strength * life * life * 0.8;
                        let rc = mix(CYAN, LAVENDER, 1.0 - life);
                        // "over" for straight colors
                        let na = ra + a * (1.0 - ra);
                        if na > 0.0 {
                            for k in 0..3 {
                                c[k] = (rc[k] * ra + c[k] * a * (1.0 - ra)) / na;
                            }
                        }
                        a = na;
                    }
                }

                // On top: the bubble itself.
                let cover = (re - d + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    let rel = (d / re.max(1.0)).min(1.0);
                    // Deep blue core, cyan sweeping around the rim, lavender catching the other side.
                    let mut bc = mix(BLUE, CYAN, smoothstep(0.2, 1.0, rel) * (0.35 + 0.65 * u));
                    bc = mix(bc, LAVENDER, smoothstep(0.5, 1.0, rel) * 0.75 * (1.0 - u));
                    let hd = ((x as f32 - hl.0).powi(2) + (y as f32 - hl.1).powi(2)).sqrt() / (0.55 * r0);
                    let spec = (1.0 - hd).max(0.0).powi(2) * 0.6;
                    bc = mix(bc, [255.0; 3], spec);
                    let ba = cover * 0.96;
                    let na = ba + a * (1.0 - ba);
                    for k in 0..3 {
                        c[k] = (bc[k] * ba + c[k] * a * (1.0 - ba)) / na.max(1e-6);
                    }
                    a = na;
                }

                if a > 0.002 {
                    let a = a.min(1.0);
                    let i = (y * w + x) * 4;
                    buf[i] = (c[2] * a) as u8;
                    buf[i + 1] = (c[1] * a) as u8;
                    buf[i + 2] = (c[0] * a) as u8;
                    buf[i + 3] = (a * 255.0) as u8;
                }
            }
        }
    }
}

/// Caption timing, in seconds. A status line ("Clicking", "Thinking…") stays up this long after
/// it last changed, or for as long as Panoram is busy.
const STATUS_HOLD: f32 = 3.0;
/// A message (a reply, a question, a preview) stays up for a base time plus time per word, so
/// there's time to read it: about 150 words a minute.
const MESSAGE_HOLD: f32 = 3.0;
const MESSAGE_PER_WORD: f32 = 0.4;
const CAPTION_IN: f32 = 14.0;
const CAPTION_OUT: f32 = 5.0;
/// Caption sizes at 100% display scaling.
const CAPTION_TEXT_PX: f32 = 16.0;
const CAPTION_H: f32 = 38.0;
const CAPTION_PAD: f32 = 16.0;
/// Space above and below a caption of more than one line.
const CAPTION_VPAD: f32 = 8.0;
/// Longest status line, in lines. Messages have no line limit: they show in full, and when the
/// stack runs out of room the oldest leave early (see `Caption::step`).
const STATUS_LINES: usize = 2;
/// Line height as a multiple of the text size (Inter's ascent, descent and gap).
const LINE_H: f32 = 1.25;
const CAPTION_GAP: f32 = 16.0;
/// Captions shown at once, stacked under the bubble (oldest on top), and the space between them.
const STACK_MAX: usize = 4;
const STACK_GAP: f32 = 6.0;
/// Room below the bubble's square for the stack.
const CAPTION_AREA: f32 = 440.0;

/// A line of text rasterized to an alpha mask.
struct TextMask {
    w: usize,
    h: usize,
    alpha: Vec<u8>,
}

/// Rasterizes one line in Inter SemiBold at `px` pixels, shortened with an ellipsis to fit `max_w`.
fn rasterize(text: &str, px: f32, max_w: f32, max_lines: usize) -> TextMask {
    use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
    let Ok(font) = FontRef::try_from_slice(crate::theme::inter_semibold()) else {
        return TextMask { w: 0, h: 0, alpha: Vec::new() };
    };
    let sf = font.as_scaled(PxScale::from(px));
    let width = |chars: &[char]| -> f32 {
        let mut x = 0.0;
        let mut prev = None;
        for &c in chars {
            let id = font.glyph_id(c);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            x += sf.h_advance(id);
            prev = Some(id);
        }
        x
    };
    // Word-wrap into at most max_lines lines; the last one ends in an ellipsis if text is left.
    let mut lines: Vec<Vec<char>> = vec![Vec::new()];
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut cut = false;
    for (i, word) in words.iter().enumerate() {
        let line = lines.last_mut().expect("one line");
        let mut next = line.clone();
        if !next.is_empty() {
            next.push(' ');
        }
        next.extend(word.chars());
        if width(&next) <= max_w || line.is_empty() {
            *line = next;
        } else if lines.len() < max_lines {
            lines.push(word.chars().collect());
        } else {
            cut = i < words.len();
            break;
        }
    }
    for line in lines.iter_mut() {
        if width(line) > max_w {
            cut = true;
        }
    }
    if cut {
        let last = lines.last_mut().expect("one line");
        while !last.is_empty() && width(last) + width(&['…']) > max_w {
            last.pop();
        }
        while last.last() == Some(&' ') {
            last.pop();
        }
        last.push('…');
    }
    let line_h = (sf.ascent() - sf.descent() + sf.line_gap()).ceil();
    let w = lines.iter().map(|l| width(l)).fold(0.0, f32::max).ceil() as usize + 2;
    let h = (line_h * (lines.len() - 1) as f32 + sf.ascent() - sf.descent()).ceil() as usize + 2;
    let mut alpha = vec![0u8; w * h];
    let glyphs = lines.iter().enumerate().flat_map(|(row, line)| {
        // Each line centered in the block.
        let indent = ((w as f32 - 2.0 - width(line)) / 2.0).max(0.0);
        let mut x = 1.0 + indent;
        let mut prev = None;
        let baseline = 1.0 + sf.ascent() + row as f32 * line_h;
        line.iter()
            .map(|&c| {
                let id = font.glyph_id(c);
                if let Some(p) = prev {
                    x += sf.kern(p, id);
                }
                let at = point(x, baseline);
                x += sf.h_advance(id);
                prev = Some(id);
                (id, at)
            })
            .collect::<Vec<_>>()
    });
    for (id, at) in glyphs {
        let glyph = id.with_scale_and_position(PxScale::from(px), at);
        if let Some(o) = font.outline_glyph(glyph) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cov| {
                let (px_x, px_y) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px_x >= 0 && px_y >= 0 && (px_x as usize) < w && (px_y as usize) < h {
                    let i = px_y as usize * w + px_x as usize;
                    alpha[i] = alpha[i].max((cov.clamp(0.0, 1.0) * 255.0) as u8);
                }
            });
        }
    }
    TextMask { w, h, alpha }
}

/// One caption in the stack.
struct CaptionItem {
    mask: TextMask,
    /// A message (stays its own reading time) rather than a status line (replaced by the next).
    message: bool,
    since: f32,
    hold: f32,
    alpha: f32,
    /// Offset from the top of the stack, eased toward its place.
    y: f32,
    leaving: bool,
}

/// The captions under the bubble. Status lines replace each other in one slot; messages stack
/// below the bubble, oldest on top, each fading after its own reading time, so a reply isn't
/// lost when something else shows up right after it.
struct Caption {
    seen: u64,
    items: Vec<CaptionItem>,
    dpi: f32,
    max_w: f32,
    /// Height the stack may use.
    max_h: f32,
    /// The pointer is over a caption: nothing fades while you read it.
    hovered: bool,
}

impl Caption {
    fn new(dpi: f32, max_w: f32, max_h: f32) -> Caption {
        Caption { seen: 0, items: Vec::new(), dpi, max_w, max_h, hovered: false }
    }

    /// The pointer moved onto or off the captions. Moving off gives what's showing 2 more seconds.
    fn set_hover(&mut self, on: bool, t: f32) {
        if self.hovered && !on {
            for it in self.items.iter_mut().filter(|i| !i.leaving) {
                it.since = it.since.max(t - it.hold + 2.0);
            }
        }
        self.hovered = on;
    }

    /// Whether (x, y), in window pixels, is on a showing caption. `cx`, `top` and `w` as for
    /// `render`.
    fn hit(&self, x: f32, y: f32, cx: f32, top: f32, w: usize) -> bool {
        self.items.iter().filter(|i| !i.leaving && i.alpha > 0.5).any(|i| {
            let pw = (i.mask.w as f32 + 2.0 * CAPTION_PAD * self.dpi).min(w as f32 - 2.0);
            let (t0, ph) = (top + i.y, self.pill_h(&i.mask));
            (x - cx).abs() <= pw / 2.0 && y >= t0 && y <= t0 + ph
        })
    }

    fn pill_h(&self, m: &TextMask) -> f32 {
        (CAPTION_H * self.dpi).max(m.h as f32 + 2.0 * CAPTION_VPAD * self.dpi)
    }

    /// `latest`: (id, text, is a message). `busy`: keep the status line up while Panoram works.
    fn step(&mut self, dt: f32, t: f32, latest: (u64, String, bool), busy: bool) {
        if latest.0 != self.seen {
            self.seen = latest.0;
            let (text, message) = (latest.1, latest.2);
            let status = self.items.iter().rposition(|i| !i.message && !i.leaving);
            if text.trim().is_empty() {
                // Cleared: the status line goes; messages keep their reading time.
                if let Some(s) = status {
                    self.items[s].leaving = true;
                }
            } else {
                // A message gets as many lines as the whole stack area holds.
                let fit = ((self.max_h - 2.0 * CAPTION_VPAD * self.dpi)
                    / (CAPTION_TEXT_PX * self.dpi * LINE_H))
                    .floor()
                    .max(1.0) as usize;
                let lines = if message { fit } else { STATUS_LINES };
                let mask = rasterize(&text, CAPTION_TEXT_PX * self.dpi, self.max_w - 2.0 * CAPTION_PAD * self.dpi, lines);
                let words = text.split_whitespace().count() as f32;
                let hold = if message { MESSAGE_HOLD + words * MESSAGE_PER_WORD } else { STATUS_HOLD };
                let last = self.items.len().checked_sub(1);
                match status {
                    // The status line is the newest caption: change it in place (a reply takes
                    // the place of "Thinking…").
                    Some(s) if Some(s) == last => {
                        let it = &mut self.items[s];
                        it.mask = mask;
                        it.message = message;
                        it.since = t;
                        it.hold = hold;
                    }
                    other => {
                        if let Some(s) = other {
                            self.items[s].leaving = true;
                        }
                        let y = self.stack_bottom() + 6.0 * self.dpi;
                        self.items.push(CaptionItem { mask, message, since: t, hold, alpha: 0.0, y, leaving: false });
                    }
                }
                // Too many: the oldest goes.
                while self.items.iter().filter(|i| !i.leaving).count() > STACK_MAX {
                    if let Some(old) = self.items.iter_mut().find(|i| !i.leaving) {
                        old.leaving = true;
                    }
                }
                // Out of room: the oldest go early, so the newest always shows in full.
                loop {
                    let live: Vec<usize> = (0..self.items.len())
                        .filter(|&i| !self.items[i].leaving)
                        .collect();
                    let used: f32 = live
                        .iter()
                        .map(|&i| self.pill_h(&self.items[i].mask) + STACK_GAP * self.dpi)
                        .sum();
                    if live.len() <= 1 || used <= self.max_h {
                        break;
                    }
                    self.items[live[0]].leaving = true;
                }
            }
        }
        let newest_status = self.items.iter().rposition(|i| !i.message && !i.leaving);
        let hovered = self.hovered;
        for (n, it) in self.items.iter_mut().enumerate() {
            let fresh = t - it.since < it.hold || hovered;
            let kept_busy = !it.message && busy && Some(n) == newest_status;
            if !it.leaving && !fresh && !kept_busy {
                it.leaving = true;
            }
            let (target, k) = if it.leaving { (0.0, CAPTION_OUT) } else { (1.0, CAPTION_IN) };
            it.alpha += (target - it.alpha) * (1.0 - (-k * dt).exp());
        }
        self.items.retain(|i| !(i.leaving && i.alpha < 0.004));
        // Ease each pill to its place; a leaving one gives up its room as it fades.
        let mut acc = 0.0;
        let gap = STACK_GAP * self.dpi;
        let ease = 1.0 - (-12.0 * dt).exp();
        let heights: Vec<f32> = self.items.iter().map(|i| self.pill_h(&i.mask)).collect();
        for (it, h) in self.items.iter_mut().zip(heights) {
            it.y += (acc - it.y) * ease;
            let room = if it.leaving { it.alpha.min(1.0) } else { 1.0 };
            acc += (h + gap) * room;
        }
    }

    fn stack_bottom(&self) -> f32 {
        self.items.iter().map(|i| i.y + self.pill_h(&i.mask) + STACK_GAP * self.dpi).fold(0.0, f32::max)
    }

    fn visible(&self) -> bool {
        self.items.iter().any(|i| i.alpha > 0.0)
    }

    /// Draws the stack centered at `cx`, its top edge at `top`, over what's already in `buf`.
    fn render(&self, buf: &mut [u8], w: usize, h: usize, cx: f32, top: f32) {
        for it in &self.items {
            if it.alpha > 0.0 {
                self.render_pill(buf, w, h, cx, top + it.y, &it.mask, it.alpha);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_pill(&self, buf: &mut [u8], w: usize, h: usize, cx: f32, top: f32, m: &TextMask, alpha: f32) {
        // One line: a full pill. More lines: taller, with the same rounded corners.
        let ph = self.pill_h(m);
        let pw = (m.w as f32 + 2.0 * CAPTION_PAD * self.dpi).min(w as f32 - 2.0);
        let x0 = cx - pw / 2.0;
        let r = (CAPTION_H * self.dpi / 2.0).min(ph / 2.0);
        // Rises 6 px into place as it fades in.
        let top = top + (1.0 - alpha) * 6.0 * self.dpi;
        let tx = (cx - m.w as f32 / 2.0).round() as i32;
        let ty = (top + (ph - m.h as f32) / 2.0).round() as i32;
        const PILL: [f32; 3] = [11.0, 13.0, 18.0];
        let ys = top.floor().max(0.0) as usize;
        let ye = ((top + ph).ceil() as usize).min(h);
        let xs = x0.floor().max(0.0) as usize;
        let xe = ((x0 + pw).ceil() as usize).min(w);
        for y in ys..ye {
            for x in xs..xe {
                // Signed distance to the rounded rectangle.
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let qx = (px - cx).abs() - (pw / 2.0 - r);
                let qy = (py - (top + ph / 2.0)).abs() - (ph / 2.0 - r);
                let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
                let cover = (0.5 - d).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                let pa = cover * 0.92 * alpha;
                let (mx, my) = (x as i32 - tx, y as i32 - ty);
                let ta = if mx >= 0 && my >= 0 && (mx as usize) < m.w && (my as usize) < m.h {
                    m.alpha[my as usize * m.w + mx as usize] as f32 / 255.0 * cover * alpha
                } else {
                    0.0
                };
                // White text over the dark pill, then that over whatever is underneath.
                let sa = ta + pa * (1.0 - ta);
                let col = |k: usize| 255.0 * ta + PILL[k] * pa * (1.0 - ta); // premultiplied
                let i = (y * w + x) * 4;
                let keep = 1.0 - sa;
                buf[i] = (col(2) + buf[i] as f32 * keep).min(255.0) as u8;
                buf[i + 1] = (col(1) + buf[i + 1] as f32 * keep).min(255.0) as u8;
                buf[i + 2] = (col(0) + buf[i + 2] as f32 * keep).min(255.0) as u8;
                buf[i + 3] = (sa * 255.0 + buf[i + 3] as f32 * keep).min(255.0) as u8;
            }
        }
    }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(windows)]
mod imp {
    use super::{Bubble, Caption, BUBBLE_R, CAPTION_AREA, CAPTION_GAP, TOP_GAP, WINDOW, WINDOW_W};
    use crate::meter::VoiceMeter;
    use crate::ui_state::Captions;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDeviceCaps, ReleaseDC,
        SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        DIB_RGB_COLORS, LOGPIXELSX,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
        GetSystemMetrics, GetWindowLongPtrW, IsWindow, LoadCursorW, PeekMessageW, PostMessageW,
        PostQuitMessage, RegisterClassExW, SetCursor, SetWindowDisplayAffinity, SetWindowLongPtrW,
        ShowWindow, UpdateLayeredWindow, GWL_EXSTYLE, HTCLIENT, HTTRANSPARENT, IDC_HAND,
        MA_NOACTIVATE, MSG, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, ULW_ALPHA,
        WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCHITTEST,
        WM_QUIT, WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOOWNERZORDER, SWP_NOSIZE, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    };
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};

    /// Another program came to the front (Windows tells us; nothing is polled).
    static FRONT_CHANGED: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn on_front(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
        FRONT_CHANGED.store(true, Ordering::Relaxed);
    }

    /// When a program comes to the front, the bubble goes back on top then, and again shortly
    /// after: a game often makes its window full screen and topmost a moment after it's in front.
    const RAISE_AFTER: [Duration; 3] = [Duration::ZERO, Duration::from_millis(300), Duration::from_millis(1500)];
    /// A game takes exclusive full screen a moment to a few seconds after it comes to the front.
    const CHECK_AFTER: [Duration; 4] =
        [Duration::from_millis(500), Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(12)];

    /// The pointer is over a caption and Panoram isn't acting: the window takes clicks there.
    static HOT: AtomicBool = AtomicBool::new(false);
    /// A caption was clicked (handled on the next frame).
    static CLICKED: AtomicBool = AtomicBool::new(false);

    #[derive(Default)]
    struct Shared {
        hwnd: AtomicIsize,
        closed: AtomicBool,
    }

    pub struct Overlay {
        shared: Arc<Shared>,
    }

    impl Overlay {
        /// Show the voice bubble, driven by `voice`. Returns immediately; the window lives on its
        /// own thread until [`Overlay::hide`] is called.
        pub fn show(voice: Arc<VoiceMeter>, captions: Arc<Captions>) -> Overlay {
            let shared = Arc::new(Shared::default());
            let s = shared.clone();
            let _ = std::thread::Builder::new()
                .name("overlay".into())
                .spawn(move || unsafe { run(&voice, &captions, &s) });
            Overlay { shared }
        }

        pub fn hide(&self) {
            self.shared.closed.store(true, Ordering::SeqCst);
            let h = self.shared.hwnd.swap(0, Ordering::SeqCst);
            if h != 0 {
                unsafe {
                    PostMessageW(h as HWND, WM_CLOSE, 0, 0);
                }
            }
        }
    }

    impl Drop for Overlay {
        fn drop(&mut self) {
            self.hide();
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // Clicks fall through to whatever is underneath, except on a caption while Panoram
            // isn't acting (see HOT).
            WM_NCHITTEST => {
                if HOT.load(Ordering::Relaxed) {
                    HTCLIENT as LRESULT
                } else {
                    HTTRANSPARENT as LRESULT
                }
            }
            WM_SETCURSOR if HOT.load(Ordering::Relaxed) => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
                1
            }
            // Clicking a caption doesn't take the focus from the app you're in.
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_LBUTTONUP => {
                CLICKED.store(true, Ordering::Relaxed);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn run(voice: &VoiceMeter, captions: &Captions, shared: &Shared) {
        let screen_dc = GetDC(std::ptr::null_mut());
        let dpi = (GetDeviceCaps(screen_dc, LOGPIXELSX as _) as f32 / 96.0).max(1.0);
        // The bubble's square, and the window: that square plus room below for stacked captions.
        let square = (WINDOW * dpi).round() as i32;
        let size = ((WINDOW + CAPTION_AREA) * dpi).round() as i32;
        let width = (WINDOW_W * dpi).round() as i32;
        // Bubble center: near the top edge. The window starts above the screen so the upper half
        // of the waves runs off the top, as if the bubble were hanging from it.
        let center_y = ((BUBBLE_R + TOP_GAP) * dpi).round() as i32;
        let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
        let y = center_y - square / 2;

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("PanoramOverlay");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc); // fails harmlessly if already registered by an earlier start

        let title = wide("Panoram");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            width,
            size,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return;
        }
        // Visible to the user, invisible to screen capture (Windows 10 2004 and later).
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        // 32-bit top-down DIB with premultiplied BGRA, as UpdateLayeredWindow expects.
        let mem_dc = CreateCompatibleDC(screen_dc);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dib.is_null() || bits.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            DestroyWindow(hwnd);
            return;
        }
        let old = SelectObject(mem_dc, dib);
        let buf = std::slice::from_raw_parts_mut(bits as *mut u8, (width * size * 4) as usize);
        let pos = POINT { x, y };
        let sz = SIZE { cx: width, cy: size };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let (w, h, cy) = (width as usize, size as usize, (square / 2) as f32);
        let bubble_rows = (square as usize).min(h);
        let caption_top = cy + (BUBBLE_R + CAPTION_GAP) * dpi;
        // The same picture, shared with a full-screen game that has the overlay loaded (ingame.rs).
        let ingame = crate::ingame::Writer::open();
        let screen = (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32);
        let present = |buf: &mut [u8], bubble: &Bubble, caption: &Caption, visible: bool| {
            buf.fill(0);
            bubble.render(&mut buf[..w * bubble_rows * 4], w, bubble_rows, cy);
            caption.render(buf, w, h, w as f32 / 2.0, caption_top);
            UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
            if let Some(g) = &ingame {
                g.write(buf, w as u32, h as u32, x, y, screen, visible);
            }
        };

        let mut bubble = Bubble::new(dpi);
        let mut caption = Caption::new(
            dpi,
            (WINDOW_W - 40.0) * dpi,
            h as f32 - caption_top - 8.0 * dpi,
        );
        present(buf, &bubble, &caption, false);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        shared.hwnd.store(hwnd as isize, Ordering::SeqCst);

        // Animation loop: about 60 frames a second while the bubble is showing, and a slow idle
        // poll while it's at zero size.
        let mut msg: MSG = std::mem::zeroed();
        let mut last = Instant::now();
        let mut drawn_empty = true;
        // Delivered to this thread while it handles its messages below.
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(on_front),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let raise = || {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        };
        let mut raise_at: Vec<Instant> = Vec::new();
        // When to look whether the program in front took the screen to itself (exclusive full
        // screen), where only the in-game overlay can show the bubble.
        let mut check_at: Vec<Instant> = Vec::new();
        'outer: loop {
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                DispatchMessageW(&msg);
            }
            if shared.closed.load(Ordering::SeqCst) {
                break;
            }
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f32().min(0.1);
            last = now;
            let busy = captions.is_busy();
            bubble.step(dt, voice.read(), busy);
            caption.step(dt, bubble.t, captions.get_full(), busy);
            // Over a caption and Panoram isn't acting: take clicks there and hold the captions.
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            let hot = !busy
                && caption.hit(
                    (p.x - x) as f32,
                    (p.y - y) as f32,
                    w as f32 / 2.0,
                    caption_top,
                    w,
                );
            caption.set_hover(hot, bubble.t);
            if hot != HOT.swap(hot, Ordering::Relaxed) {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let ex = if hot {
                    ex & !(WS_EX_TRANSPARENT as isize)
                } else {
                    ex | WS_EX_TRANSPARENT as isize
                };
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
            }
            if CLICKED.swap(false, Ordering::Relaxed) {
                captions.open_chat();
            }
            if FRONT_CHANGED.swap(false, Ordering::Relaxed) {
                raise_at = RAISE_AFTER.iter().map(|d| now + *d).collect();
                check_at = CHECK_AFTER.iter().map(|d| now + *d).collect();
            }
            if check_at.first().is_some_and(|t| *t <= now) {
                check_at.remove(0);
                #[cfg(windows)]
                crate::ingame::maybe_load(|m| crate::logs::append("overlay", &m));
            }
            if let Some(g) = &ingame {
                g.alive();
            }
            if bubble.visible() || caption.visible() {
                if drawn_empty {
                    raise(); // just appeared: make sure nothing covers it
                }
                if raise_at.first().is_some_and(|t| *t <= now) {
                    raise_at.remove(0);
                    raise();
                }
                present(buf, &bubble, &caption, true);
                drawn_empty = false;
                std::thread::sleep(Duration::from_millis(15));
            } else {
                if !drawn_empty {
                    present(buf, &bubble, &caption, false);
                    drawn_empty = true;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }

        if !hook.is_null() {
            UnhookWinEvent(hook);
        }
        SelectObject(mem_dc, old);
        DeleteObject(dib);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter::Reading;

    /// Draws a few frames of the bubble to PNG files when PANORAM_BUBBLE_DIR is set, to check how
    /// it looks (it's hidden from screenshots, so this is the only way to capture it).
    #[test]
    fn render_frames() {
        let mut b = Bubble::new(1.5);
        let mut cap = Caption::new(1.5, (WINDOW_W - 40.0) * 1.5, CAPTION_AREA * 1.5);
        let square = (WINDOW * 1.5) as usize;
        let size = ((WINDOW + CAPTION_AREA) * 1.5) as usize;
        let width = (WINDOW_W * 1.5) as usize;
        let mut buf = vec![0u8; width * size * 4];
        let dir = std::env::var("PANORAM_BUBBLE_DIR").ok();
        let mut frame = 0;
        // A status line, a long reply, a new status line, then a question: the reply and the
        // question stack, the status lines come and go.
        let script: [(usize, &str, bool); 4] = [
            (20, "Typing \u{201c}play my liked songs\u{201d}", false),
            (50, "I've prepared 16 paid orders from the December 14 export for the tracker's Orders table, with names and dates cleaned up and the order number in Notes. Nine unpaid or refunded orders and one duplicate were left out, and nothing is written yet, so should I add them?", true),
            (70, "Clicking", false),
            (90, "Chrome is open on the profile picker. Which profile should I use, Personal or Work?", true),
        ];
        let mut latest = (0u64, String::new(), false);
        for step in 0..200 {
            let talking = step < 110;
            let level = if talking { 0.45 + 0.4 * ((step as f32) * 0.3).sin().abs() } else { 0.0 };
            b.step(1.0 / 60.0, Reading { level, pitch: (step as f32 / 110.0).min(1.0), active: talking }, false);
            if let Some((_, text, message)) = script.iter().find(|s| s.0 == step) {
                latest = (latest.0 + 1, text.to_string(), *message);
            }
            cap.step(1.0 / 60.0, step as f32 / 60.0, latest.clone(), step < 110);
            buf.fill(0);
            b.render(&mut buf[..width * square * 4], width, square, square as f32 / 2.0);
            cap.render(&mut buf, width, size, width as f32 / 2.0, square as f32 / 2.0 + (BUBBLE_R + CAPTION_GAP) * 1.5);
            if step == 130 {
                let shown = cap.items.iter().filter(|i| i.alpha > 0.5).count();
                assert_eq!(shown, 2, "the reply and the question should both still be up");
                assert!(cap.items.iter().all(|i| i.message), "the status line should be gone once idle");
            }
            if let Some(dir) = &dir {
                if [5, 15, 40, 80, 120, 199].contains(&step) {
                    // Composite onto a light page background to view it.
                    let mut img = image::RgbImage::new(width as u32, size as u32);
                    for (i, px) in img.pixels_mut().enumerate() {
                        let a = buf[i * 4 + 3] as f32 / 255.0;
                        let bg = 240.0 * (1.0 - a);
                        *px = image::Rgb([
                            (buf[i * 4 + 2] as f32 + bg) as u8,
                            (buf[i * 4 + 1] as f32 + bg) as u8,
                            (buf[i * 4] as f32 + bg) as u8,
                        ]);
                    }
                    img.save(format!("{dir}/bubble-{frame}-step{step}.png")).unwrap();
                    frame += 1;
                }
            }
        }
        assert!(!b.visible() || b.scale < 0.2, "bubble should be shrinking after talking stops");
    }

    /// A still of the bubble and its "Thinking…" caption, zoomed in, on a transparent 1920x1080
    /// canvas, top center as on screen: for laying over a screenshot. Run with
    /// `PANORAM_STILL=out.png [PANORAM_STILL_SCALE=2.5] cargo test still_thinking -- --ignored`.
    #[test]
    #[ignore]
    fn still_thinking() {
        let out = std::env::var("PANORAM_STILL").unwrap_or_else(|_| "thinking.png".into());
        let dpi: f32 = std::env::var("PANORAM_STILL_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(2.5);
        let (w, h) = (1920usize, 1080usize);
        let mut b = Bubble::new(dpi);
        let mut cap = Caption::new(dpi, (WINDOW_W - 40.0) * dpi, CAPTION_AREA * dpi);
        let quiet = Reading { level: 0.0, pitch: 0.4, active: false };
        // Settle into the busy breath, caption fully faded in.
        for i in 0..150 {
            b.step(1.0 / 60.0, quiet, true);
            cap.step(1.0 / 60.0, i as f32 / 60.0, (1, "Thinking…".into(), false), true);
        }
        let mut buf = vec![0u8; w * h * 4];
        let cy = (BUBBLE_R + TOP_GAP) * dpi;
        b.render(&mut buf, w, h, cy);
        cap.render(&mut buf, w, h, w as f32 / 2.0, cy + (BUBBLE_R + CAPTION_GAP) * dpi);
        // Premultiplied BGRA to straight RGBA.
        let mut img = image::RgbaImage::new(w as u32, h as u32);
        for (i, px) in img.pixels_mut().enumerate() {
            let a = buf[i * 4 + 3];
            let un = |v: u8| if a == 0 { 0 } else { ((v as f32 * 255.0 / a as f32).round()).min(255.0) as u8 };
            *px = image::Rgba([un(buf[i * 4 + 2]), un(buf[i * 4 + 1]), un(buf[i * 4]), a]);
        }
        img.save(&out).unwrap();
    }

    #[test]
    fn stays_up_while_busy() {
        let mut b = Bubble::new(1.0);
        let quiet = Reading { level: 0.0, pitch: 0.4, active: false };
        // You speak for a second, then Panoram works for 10 s without anyone talking.
        for _ in 0..60 {
            b.step(1.0 / 60.0, Reading { level: 0.5, pitch: 0.4, active: true }, false);
        }
        for i in 0..600 {
            b.step(1.0 / 60.0, quiet, true);
            assert!(b.scale > 0.95, "bubble shrank while Panoram was busy");
            // Waves from the speech fade within a couple of seconds; the breath adds none.
            if i > 150 {
                assert!(b.ripples.is_empty(), "the quiet breath shouldn't send out waves");
            }
        }
        for _ in 0..120 {
            b.step(1.0 / 60.0, quiet, false);
        }
        assert!(b.scale < 0.05, "bubble should shrink once Panoram is idle");

        let mut c = Caption::new(1.0, 400.0, 440.0);
        c.step(0.1, 1.0, (1, "Thinking…".into(), false), true);
        c.step(0.1, 30.0, (1, "Thinking…".into(), false), true);
        assert!(c.visible(), "caption faded while Panoram was busy");
        for i in 0..120 {
            c.step(1.0 / 60.0, 30.0 + i as f32 / 60.0, (2, String::new(), false), false);
        }
        assert!(!c.visible(), "a cleared caption should fade out");
    }

    #[test]
    fn messages_stack_show_in_full_and_stay_by_length() {
        let long = "I've prepared 16 paid orders from the December 14 export for the tracker's Orders table, with names and dates cleaned up and the order number in Notes. Nine unpaid or refunded orders and one duplicate were left out, and nothing is written yet, so should I add them?";
        let mut c = Caption::new(1.0, 480.0, 440.0);
        c.step(0.0, 0.0, (1, long.into(), true), false);
        // Wraps to more than two lines instead of being cut off.
        let line = rasterize("Hello", CAPTION_TEXT_PX, 1000.0, 1).h;
        assert!(c.items[0].mask.h > line * 3, "the reply was cut short");
        c.step(0.0, 1.0, (2, "Added 16 rows to Sales tracker".into(), true), false);
        c.step(0.0, 2.0, (3, "Clicking".into(), false), true);
        assert_eq!(c.items.len(), 3, "messages and the status line stack");
        // Short messages go after a few seconds; long ones stay longer.
        for i in 0..(20 * 60) {
            c.step(1.0 / 60.0, 2.0 + i as f32 / 60.0, (3, "Clicking".into(), false), false);
        }
        assert_eq!(c.items.len(), 1, "only the long reply should still be up after 22 s");
        assert!(c.items[0].message && c.items[0].mask.h > line * 3);
        for i in 0..(10 * 60) {
            c.step(1.0 / 60.0, 22.0 + i as f32 / 60.0, (3, "Clicking".into(), false), false);
        }
        assert!(!c.visible(), "the long reply should be gone after its reading time");
    }

    #[test]
    fn stack_makes_room_and_hover_holds() {
        let para = "This reply is far longer than any reply should be, with sentence after sentence about the spreadsheet, the rows it found, the columns it matched and the ones it left blank. ".repeat(4);
        let mut c = Caption::new(1.0, 480.0, 300.0);
        for (i, t) in [para.as_str(), para.as_str(), "Added 16 rows"]
            .iter()
            .enumerate()
        {
            c.step(0.0, i as f32, (i as u64 + 1, t.to_string(), true), false);
        }
        let live: Vec<&CaptionItem> = c.items.iter().filter(|i| !i.leaving).collect();
        let used: f32 = live.iter().map(|i| c.pill_h(&i.mask) + STACK_GAP).sum();
        assert!(used <= 300.0, "the stack overflows its area: {used}");
        assert!(
            live.last().is_some_and(|i| i.message),
            "the newest message must stay"
        );
        assert_eq!(c.items.len(), 2, "the oldest long reply should make room");
        // No line limit: the long reply shows in more than 8 lines.
        let line = rasterize("Hello", CAPTION_TEXT_PX, 1000.0, 1).h;
        let mut tall = Caption::new(1.0, 480.0, 1000.0);
        tall.step(0.0, 0.0, (1, para.repeat(3), true), false);
        assert!(
            tall.items[0].mask.h > line * 12,
            "a long message was cut short: {} px",
            tall.items[0].mask.h
        );

        // Hovering holds everything; moving off gives 2 more seconds.
        for _ in 0..60 {
            c.step(1.0 / 60.0, 3.0, (3, "Added 16 rows".into(), true), false);
        }
        c.set_hover(true, 100.0);
        c.step(1.0 / 60.0, 100.0, (3, "Added 16 rows".into(), true), false);
        assert!(
            c.items.iter().any(|i| !i.leaving),
            "hovering should keep the captions up"
        );
        let top = c
            .items
            .iter()
            .find(|i| !i.leaving && i.mask.w < 200)
            .unwrap();
        assert!(c.hit(240.0, top.y + 5.0, 240.0, 0.0, 480));
        assert!(
            !c.hit(5.0, top.y + 5.0, 240.0, 0.0, 480),
            "outside the pill is not a hit"
        );
        c.set_hover(false, 100.0);
        c.step(1.0 / 60.0, 101.0, (3, "Added 16 rows".into(), true), false);
        assert!(
            c.items.iter().any(|i| !i.leaving),
            "still up a second after moving off"
        );
        c.step(1.0 / 60.0, 102.5, (3, "Added 16 rows".into(), true), false);
        assert!(
            c.items.iter().all(|i| i.leaving),
            "gone 2 s after moving off"
        );
    }
}

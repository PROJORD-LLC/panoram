//! While Panoram is on, a bubble in Panoram's colors sits at the top center of the screen. It rests
//! at zero size, grows to full size as soon as you start talking, and reacts to your voice: its
//! edge ripples with your pitch and waves roll outward with your volume. When you stop talking it
//! shrinks back to nothing.
//!
//! Just below it, a dark pill captions what Panoram is doing ("Clicking", "Typing “hello”"), one
//! action at a time; it fades away a few seconds after the last one.
//!
//! The bubble is a click-through, always-on-top layered window marked `WDA_EXCLUDEFROMCAPTURE`:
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

/// Caption timing, in seconds: how long one stays up after it last changed, and fade speeds.
const CAPTION_HOLD: f32 = 3.0;
/// Extra time per word, so longer replies stay up long enough to read.
const CAPTION_PER_WORD: f32 = 0.3;
const CAPTION_IN: f32 = 14.0;
const CAPTION_OUT: f32 = 5.0;
/// Caption sizes at 100% display scaling.
const CAPTION_TEXT_PX: f32 = 14.0;
const CAPTION_H: f32 = 34.0;
const CAPTION_PAD: f32 = 16.0;
/// Space above and below a two-line caption.
const CAPTION_VPAD: f32 = 8.0;
/// Longest caption, in lines (replies and questions can need two).
const CAPTION_LINES: usize = 2;
const CAPTION_GAP: f32 = 16.0;

/// A line of text rasterized to an alpha mask.
struct TextMask {
    w: usize,
    h: usize,
    alpha: Vec<u8>,
}

/// Rasterizes one line in Inter SemiBold at `px` pixels, shortened with an ellipsis to fit `max_w`.
fn rasterize(text: &str, px: f32, max_w: f32) -> TextMask {
    use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
    let Ok(font) = FontRef::try_from_slice(crate::theme::INTER_SEMIBOLD) else {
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
    // Word-wrap into at most CAPTION_LINES lines; the last one ends in an ellipsis if text is left.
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
        } else if lines.len() < CAPTION_LINES {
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

/// The action caption under the bubble: one line at a time, fading in and out.
struct Caption {
    seen: u64,
    mask: Option<TextMask>,
    alpha: f32,
    since: f32,
    /// How long the current caption stays up, from its length.
    hold: f32,
    dpi: f32,
    max_w: f32,
}

impl Caption {
    fn new(dpi: f32, max_w: f32) -> Caption {
        Caption { seen: 0, mask: None, alpha: 0.0, since: -100.0, hold: CAPTION_HOLD, dpi, max_w }
    }

    /// `busy`: keep the caption up (no fading) while Panoram is still working.
    fn step(&mut self, dt: f32, t: f32, latest: (u64, String), busy: bool) {
        if latest.0 != self.seen {
            self.seen = latest.0;
            if latest.1.trim().is_empty() {
                // Cleared: fade out what's showing.
                self.since = -100.0;
            } else {
                let text_max = self.max_w - 2.0 * CAPTION_PAD * self.dpi;
                self.mask = Some(rasterize(&latest.1, CAPTION_TEXT_PX * self.dpi, text_max));
                self.hold = CAPTION_HOLD.max(latest.1.split_whitespace().count() as f32 * CAPTION_PER_WORD);
                self.since = t;
            }
        }
        let fresh = t - self.since < self.hold;
        let showing = self.mask.is_some() && self.since > -100.0 && (fresh || busy);
        let (target, k) = if showing { (1.0, CAPTION_IN) } else { (0.0, CAPTION_OUT) };
        self.alpha += (target - self.alpha) * (1.0 - (-k * dt).exp());
        if !showing && self.alpha < 0.004 {
            self.alpha = 0.0;
        }
    }

    fn visible(&self) -> bool {
        self.alpha > 0.0
    }

    /// Draws the pill centered at `cx`, its top edge at `top`, over what's already in `buf`.
    fn render(&self, buf: &mut [u8], w: usize, h: usize, cx: f32, top: f32) {
        let Some(m) = &self.mask else { return };
        if self.alpha <= 0.0 {
            return;
        }
        // One line: a full pill. Two lines: taller, with the same rounded corners.
        let ph = (CAPTION_H * self.dpi).max(m.h as f32 + 2.0 * CAPTION_VPAD * self.dpi);
        let pw = (m.w as f32 + 2.0 * CAPTION_PAD * self.dpi).min(w as f32 - 2.0);
        let x0 = cx - pw / 2.0;
        let r = (CAPTION_H * self.dpi / 2.0).min(ph / 2.0);
        // Rises 6 px into place as it fades in.
        let top = top + (1.0 - self.alpha) * 6.0 * self.dpi;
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
                let pa = cover * 0.92 * self.alpha;
                let (mx, my) = (x as i32 - tx, y as i32 - ty);
                let ta = if mx >= 0 && my >= 0 && (mx as usize) < m.w && (my as usize) < m.h {
                    m.alpha[my as usize * m.w + mx as usize] as f32 / 255.0 * cover * self.alpha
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
    use super::{Bubble, Caption, BUBBLE_R, CAPTION_GAP, TOP_GAP, WINDOW, WINDOW_W};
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
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics, IsWindow,
        PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW, SetWindowDisplayAffinity,
        ShowWindow, UpdateLayeredWindow, HTTRANSPARENT, MSG, PM_REMOVE, SM_CXSCREEN, SW_SHOWNOACTIVATE,
        ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_NCHITTEST, WM_QUIT, WNDCLASSEXW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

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
            // Never take a click: let it fall through to whatever is underneath.
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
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
        let size = (WINDOW * dpi).round() as i32;
        let width = (WINDOW_W * dpi).round() as i32;
        // Bubble center: near the top edge. The window starts above the screen so the upper half
        // of the waves runs off the top, as if the bubble were hanging from it.
        let center_y = ((BUBBLE_R + TOP_GAP) * dpi).round() as i32;
        let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
        let y = center_y - size / 2;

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
        let (w, h, cy) = (width as usize, size as usize, (size / 2) as f32);
        let caption_top = cy + (BUBBLE_R + CAPTION_GAP) * dpi;
        let present = |buf: &mut [u8], bubble: &Bubble, caption: &Caption| {
            buf.fill(0);
            bubble.render(buf, w, h, cy);
            caption.render(buf, w, h, w as f32 / 2.0, caption_top);
            UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
        };

        let mut bubble = Bubble::new(dpi);
        let mut caption = Caption::new(dpi, (WINDOW_W - 40.0) * dpi);
        present(buf, &bubble, &caption);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        shared.hwnd.store(hwnd as isize, Ordering::SeqCst);

        // Animation loop: about 60 frames a second while the bubble is showing, and a slow idle
        // poll while it's at zero size.
        let mut msg: MSG = std::mem::zeroed();
        let mut last = Instant::now();
        let mut drawn_empty = true;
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
            caption.step(dt, bubble.t, captions.get(), busy);
            if bubble.visible() || caption.visible() {
                present(buf, &bubble, &caption);
                drawn_empty = false;
                std::thread::sleep(Duration::from_millis(15));
            } else {
                if !drawn_empty {
                    present(buf, &bubble, &caption);
                    drawn_empty = true;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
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
        let mut cap = Caption::new(1.5, (WINDOW_W - 40.0) * 1.5);
        let size = (WINDOW * 1.5) as usize;
        let width = (WINDOW_W * 1.5) as usize;
        let mut buf = vec![0u8; width * size * 4];
        let dir = std::env::var("PANORAM_BUBBLE_DIR").ok();
        let mut frame = 0;
        for step in 0..200 {
            let talking = step < 110;
            let level = if talking { 0.45 + 0.4 * ((step as f32) * 0.3).sin().abs() } else { 0.0 };
            b.step(1.0 / 60.0, Reading { level, pitch: (step as f32 / 110.0).min(1.0), active: talking }, false);
            if step == 20 {
                cap.step(0.0, b.t, (1, "Typing \u{201c}play my liked songs\u{201d}".into()), false);
            }
            if step == 60 {
                cap.step(0.0, b.t, (2, "Chrome is open on the profile picker. Which profile should I use, Personal or Work, and should I remember it?".into()), false);
            }
            let id = if step < 20 { 0 } else if step < 60 { 1 } else { 2 };
            let text = if step < 60 { "Typing \u{201c}play my liked songs\u{201d}" } else { "Chrome is open on the profile picker. Which profile should I use, Personal or Work, and should I remember it?" };
            cap.step(1.0 / 60.0, b.t, (id, text.into()), false);
            buf.fill(0);
            b.render(&mut buf, width, size, size as f32 / 2.0);
            cap.render(&mut buf, width, size, width as f32 / 2.0, size as f32 / 2.0 + (BUBBLE_R + CAPTION_GAP) * 1.5);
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

        let mut c = Caption::new(1.0, 400.0);
        c.step(0.1, 1.0, (1, "Thinking…".into()), true);
        c.step(0.1, 30.0, (1, "Thinking…".into()), true);
        assert!(c.visible(), "caption faded while Panoram was busy");
        for i in 0..120 {
            c.step(1.0 / 60.0, 30.0 + i as f32 / 60.0, (2, String::new()), false);
        }
        assert!(!c.visible(), "a cleared caption should fade out");
    }
}

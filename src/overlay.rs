//! While Panoram is on, a bubble in Panoram's colors sits at the top center of the screen. It rests
//! at zero size, grows to full size as soon as you start talking, and reacts to your voice: its
//! edge ripples with your pitch and waves roll outward with your volume. When you stop talking it
//! shrinks back to nothing.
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
    pub fn show(_voice: std::sync::Arc<crate::meter::VoiceMeter>) -> Overlay {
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
const WINDOW: f32 = 220.0;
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

    fn step(&mut self, dt: f32, voice: crate::meter::Reading) {
        self.t += dt;
        let t = self.t;
        if voice.active {
            self.hold_until = t + 0.35;
        }
        let target = if t < self.hold_until { 1.0 } else { 0.0 };
        let k = if target > self.scale { 9.0 } else { 5.0 };
        self.scale += (target - self.scale) * (1.0 - (-k * dt).exp());
        if self.scale < 0.001 && target == 0.0 {
            self.scale = 0.0;
        }

        let lvl_target = if voice.active { voice.level } else { 0.0 };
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

    /// Draws one frame into a premultiplied BGRA buffer of `size` x `size` pixels, with the
    /// bubble centered horizontally at height `cy`.
    fn render(&self, buf: &mut [u8], size: usize, cy: f32) {
        buf.fill(0);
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

        let cx = size as f32 / 2.0;
        let glow_w = (5.0 + 12.0 * self.level) * self.dpi;
        // Far enough out that the glow has faded to nothing (e^-5 < 1%).
        let glow_reach = if s > 0.0 { r0 * (1.0 + amp) + 5.0 * glow_w } else { 0.0 };
        let max_r = self
            .ripples
            .iter()
            .map(|r| r0.max(6.0 * self.dpi) + (t - r.born) * r.speed + 6.0 * self.dpi)
            .fold(glow_reach, f32::max)
            .min(size as f32 / 2.0);
        let y0 = (cy - max_r).floor().max(0.0) as usize;
        let y1 = ((cy + max_r).ceil() as usize).min(size);
        let x0 = (cx - max_r).floor().max(0.0) as usize;
        let x1 = ((cx + max_r).ceil() as usize).min(size);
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
                    let i = (y * size + x) * 4;
                    buf[i] = (c[2] * a) as u8;
                    buf[i + 1] = (c[1] * a) as u8;
                    buf[i + 2] = (c[0] * a) as u8;
                    buf[i + 3] = (a * 255.0) as u8;
                }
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
    use super::{Bubble, TOP_GAP, BUBBLE_R, WINDOW};
    use crate::meter::VoiceMeter;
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
        pub fn show(voice: Arc<VoiceMeter>) -> Overlay {
            let shared = Arc::new(Shared::default());
            let s = shared.clone();
            let _ = std::thread::Builder::new()
                .name("overlay".into())
                .spawn(move || unsafe { run(&voice, &s) });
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

    unsafe fn run(voice: &VoiceMeter, shared: &Shared) {
        let screen_dc = GetDC(std::ptr::null_mut());
        let dpi = (GetDeviceCaps(screen_dc, LOGPIXELSX as _) as f32 / 96.0).max(1.0);
        let size = (WINDOW * dpi).round() as i32;
        // Bubble center: near the top edge. The window starts above the screen so the upper half
        // of the waves runs off the top, as if the bubble were hanging from it.
        let center_y = ((BUBBLE_R + TOP_GAP) * dpi).round() as i32;
        let x = (GetSystemMetrics(SM_CXSCREEN) - size) / 2;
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
            size,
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
            biWidth: size,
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
        let buf = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        let pos = POINT { x, y };
        let sz = SIZE { cx: size, cy: size };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let present = |buf: &mut [u8], bubble: &Bubble| {
            bubble.render(buf, size as usize, (size / 2) as f32);
            UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
        };

        let mut bubble = Bubble::new(dpi);
        present(buf, &bubble);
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
            bubble.step(dt, voice.read());
            if bubble.visible() {
                present(buf, &bubble);
                drawn_empty = false;
                std::thread::sleep(Duration::from_millis(15));
            } else {
                if !drawn_empty {
                    present(buf, &bubble);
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
        let size = (WINDOW * 1.5) as usize;
        let mut buf = vec![0u8; size * size * 4];
        let dir = std::env::var("PANORAM_BUBBLE_DIR").ok();
        let mut frame = 0;
        for step in 0..200 {
            let talking = step < 110;
            let level = if talking { 0.45 + 0.4 * ((step as f32) * 0.3).sin().abs() } else { 0.0 };
            b.step(1.0 / 60.0, Reading { level, pitch: (step as f32 / 110.0).min(1.0), active: talking });
            b.render(&mut buf, size, size as f32 / 2.0);
            if let Some(dir) = &dir {
                if [5, 15, 40, 80, 120, 199].contains(&step) {
                    // Composite onto a light page background to view it.
                    let mut img = image::RgbImage::new(size as u32, size as u32);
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
}

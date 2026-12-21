//! An on-screen pointer that shows where Panoram clicks: before each click it glides from the
//! mouse's position to the target, presses with a ring pulsing out from its tip, then fades away.
//!
//! Like the island bar, it's a click-through, always-on-top window left out of screen pictures,
//! so the AI never sees it: Windows' layered window, and on macOS the bar's kind of panel
//! (bar_window). Linux has no way to leave it out of the AI's screenshots, so it isn't shown
//! there.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Seconds: the glide to the target, how long it lingers after the last click, and the fade.
const GLIDE: f32 = 0.32;
const LINGER: f32 = 0.6;
const FADE: f32 = 0.35;
const RING_LIFE: f32 = 0.45;
/// Window size around the tip, at 100% scaling.
const BOX: f32 = 96.0;

#[derive(Clone, Copy)]
struct Motion {
    from: (f32, f32),
    to: (f32, f32),
    start: Instant,
    click_at: Option<Instant>,
    clicks: u8,
}

#[derive(Default)]
struct Shared {
    motion: Mutex<Option<Motion>>,
    closed: std::sync::atomic::AtomicBool,
    #[cfg(windows)]
    hwnd: std::sync::atomic::AtomicIsize,
}

pub struct Pointer {
    shared: Arc<Shared>,
}

impl Pointer {
    pub fn show() -> Arc<Pointer> {
        let shared = Arc::new(Shared::default());
        #[cfg(windows)]
        {
            let s = shared.clone();
            let _ = std::thread::Builder::new()
                .name("pointer".into())
                .spawn(move || unsafe { imp::run(&s) });
        }
        #[cfg(target_os = "macos")]
        {
            let s = shared.clone();
            let _ = std::thread::Builder::new().name("pointer".into()).spawn(move || mac::run(&s));
        }
        Arc::new(Pointer { shared })
    }

    /// No pointer window at all: before the terms are agreed, nothing is clicked.
    pub fn hidden() -> Arc<Pointer> {
        Arc::new(Pointer { shared: Arc::new(Shared::default()) })
    }

    /// Glides from `from` to `to` (physical screen pixels) and returns when it arrives, so the
    /// real click can follow right away.
    pub fn glide(&self, from: (i32, i32), to: (i32, i32)) {
        let now = Instant::now();
        if let Ok(mut m) = self.shared.motion.lock() {
            // If the pointer is still showing, continue from where it is drawn.
            let from = match *m {
                Some(prev) if now.duration_since(prev.start).as_secs_f32() < GLIDE + LINGER => {
                    position(&prev, now)
                }
                _ => (from.0 as f32, from.1 as f32),
            };
            *m = Some(Motion {
                from,
                to: (to.0 as f32, to.1 as f32),
                start: now,
                click_at: None,
                clicks: 0,
            });
        }
        std::thread::sleep(Duration::from_secs_f32(GLIDE));
    }

    /// Plays the press-and-ring at `at`; `count` rings for double and triple clicks.
    pub fn click(&self, at: (i32, i32), count: u8) {
        let now = Instant::now();
        if let Ok(mut m) = self.shared.motion.lock() {
            let at = (at.0 as f32, at.1 as f32);
            let mut motion = match *m {
                Some(prev) if prev.to == at => prev,
                // A click without a glide (e.g. at the current position): appear there.
                _ => Motion {
                    from: at,
                    to: at,
                    start: now - Duration::from_secs_f32(GLIDE),
                    click_at: None,
                    clicks: 0,
                },
            };
            motion.click_at = Some(now);
            motion.clicks = count.clamp(1, 3);
            *m = Some(motion);
        }
    }

    pub fn hide(&self) {
        self.shared.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        #[cfg(windows)]
        imp::close(&self.shared);
    }
}

impl Drop for Pointer {
    fn drop(&mut self) {
        self.hide();
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

fn position(m: &Motion, now: Instant) -> (f32, f32) {
    let k = ease(now.duration_since(m.start).as_secs_f32() / GLIDE);
    (m.from.0 + (m.to.0 - m.from.0) * k, m.from.1 + (m.to.1 - m.from.1) * k)
}

/// Overall opacity at `now`: on during the glide and clicks, then fading out. 0 means hidden.
fn opacity(m: &Motion, now: Instant) -> f32 {
    let last = m.click_at.unwrap_or(m.start + Duration::from_secs_f32(GLIDE));
    let since = now.saturating_duration_since(last).as_secs_f32();
    let appear = (now.duration_since(m.start).as_secs_f32() / 0.08).min(1.0);
    if since < LINGER {
        appear
    } else {
        appear * (1.0 - (since - LINGER) / FADE).max(0.0)
    }
}

/// The arrow, tip at the origin, in pixels at 100% scaling.
const ARROW: [(f32, f32); 4] = [(0.0, 0.0), (20.0, 7.5), (10.5, 10.5), (7.5, 20.0)];

/// Signed distance from `p` to the arrow (negative inside).
fn arrow_sdf(p: (f32, f32), shape: &[(f32, f32); 4]) -> f32 {
    let mut d = f32::MAX;
    let mut inside = false;
    for i in 0..4 {
        let a = shape[i];
        let b = shape[(i + 1) % 4];
        let (ex, ey) = (b.0 - a.0, b.1 - a.1);
        let (wx, wy) = (p.0 - a.0, p.1 - a.1);
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (dx, dy) = (wx - ex * t, wy - ey * t);
        d = d.min((dx * dx + dy * dy).sqrt());
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
            inside = !inside;
        }
    }
    if inside {
        -d
    } else {
        d
    }
}

/// Draws one frame: the arrow with its tip at the center of a `size` x `size` premultiplied BGRA
/// buffer, plus any click rings.
fn render(buf: &mut [u8], size: usize, dpi: f32, m: &Motion, now: Instant) {
    buf.fill(0);
    let alpha = opacity(m, now);
    if alpha <= 0.0 {
        return;
    }
    let c = size as f32 / 2.0;
    let press = m.click_at.map_or(1.0, |at| {
        let a = now.saturating_duration_since(at).as_secs_f32();
        1.0 - 0.16 * (a / 0.16 * std::f32::consts::PI).sin().max(0.0) * (a < 0.16) as u8 as f32
    });
    let k = dpi * press * 1.25;
    let shape = ARROW.map(|(x, y)| (c + x * k, c + y * k));
    let stroke = 1.8 * dpi;
    let rings: Vec<f32> = match m.click_at {
        Some(at) => (0..m.clicks)
            .map(|i| now.saturating_duration_since(at).as_secs_f32() - i as f32 * 0.1)
            .filter(|a| (0.0..RING_LIFE).contains(a))
            .collect(),
        None => Vec::new(),
    };
    const BLUE: [f32; 3] = [18.0, 104.0, 255.0];

    for y in 0..size {
        for x in 0..size {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let (mut a, mut col) = (0.0f32, [0.0f32; 3]);
            let over = |a: &mut f32, col: &mut [f32; 3], sa: f32, sc: [f32; 3]| {
                let na = sa + *a * (1.0 - sa);
                if na > 0.0 {
                    for i in 0..3 {
                        col[i] = (sc[i] * sa + col[i] * *a * (1.0 - sa)) / na;
                    }
                }
                *a = na;
            };
            // Click rings around the tip.
            let dc = ((p.0 - c).powi(2) + (p.1 - c).powi(2)).sqrt();
            for age in &rings {
                let t = age / RING_LIFE;
                let r = (4.0 + 22.0 * ease(t)) * dpi;
                let ring = (1.0 - (dc - r).abs() / (2.0 * dpi)).max(0.0);
                if ring > 0.0 {
                    over(&mut a, &mut col, ring * (1.0 - t) * 0.9, BLUE);
                }
            }
            // Soft shadow, then the white outline, then the blue arrow.
            let ds = arrow_sdf((p.0 - 1.0 * dpi, p.1 - 2.0 * dpi), &shape);
            let shadow = 0.28 * (-(ds - stroke).max(0.0) / (2.5 * dpi)).exp();
            if shadow > 0.003 {
                over(&mut a, &mut col, shadow, [0.0; 3]);
            }
            let d = arrow_sdf(p, &shape);
            let outline = (0.5 - (d - stroke)).clamp(0.0, 1.0);
            if outline > 0.0 {
                over(&mut a, &mut col, outline, [255.0; 3]);
            }
            let fill = (0.5 - d).clamp(0.0, 1.0);
            if fill > 0.0 {
                over(&mut a, &mut col, fill, BLUE);
            }
            let a = (a * alpha).min(1.0);
            if a > 0.002 {
                let i = (y * size + x) * 4;
                buf[i] = (col[2] * a) as u8;
                buf[i + 1] = (col[1] * a) as u8;
                buf[i + 2] = (col[0] * a) as u8;
                buf[i + 3] = (a * 255.0) as u8;
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::{opacity, position, render, Shared, BOX};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDeviceCaps, ReleaseDC,
        SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        DIB_RGB_COLORS, LOGPIXELSX,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IsWindow, PeekMessageW,
        PostMessageW, PostQuitMessage, RegisterClassExW, SetWindowDisplayAffinity, ShowWindow,
        UpdateLayeredWindow, HTTRANSPARENT, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, ULW_ALPHA,
        WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_NCHITTEST, WM_QUIT, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    pub fn close(shared: &Shared) {
        let h = shared.hwnd.swap(0, Ordering::SeqCst);
        if h != 0 {
            unsafe {
                PostMessageW(h as HWND, WM_CLOSE, 0, 0);
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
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

    pub unsafe fn run(shared: &Shared) {
        let screen_dc = GetDC(std::ptr::null_mut());
        let dpi = (GetDeviceCaps(screen_dc, LOGPIXELSX as _) as f32 / 96.0).max(1.0);
        let size = (BOX * dpi).round() as i32;
        let half = size / 2;

        let hinst = GetModuleHandleW(std::ptr::null());
        let class: Vec<u16> = "PanoramPointer".encode_utf16().chain(Some(0)).collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            -size,
            -size,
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
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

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
        let sz = SIZE { cx: size, cy: size };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        buf.fill(0);
        let pos = POINT { x: -size, y: -size };
        UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        shared.hwnd.store(hwnd as isize, Ordering::SeqCst);

        let mut msg: MSG = std::mem::zeroed();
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
            let motion = shared.motion.lock().ok().and_then(|m| *m);
            match motion {
                Some(m) if opacity(&m, now) > 0.0 => {
                    let (x, y) = position(&m, now);
                    render(buf, size as usize, dpi, &m, now);
                    let pos = POINT { x: x.round() as i32 - half, y: y.round() as i32 - half };
                    UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
                    drawn_empty = false;
                    std::thread::sleep(Duration::from_millis(14));
                }
                _ => {
                    if !drawn_empty {
                        buf.fill(0);
                        UpdateLayeredWindow(hwnd, screen_dc, std::ptr::null(), &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
                        drawn_empty = true;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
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

/// macOS: the same pointer in a panel like the bar's. Hands gives positions in points there, as
/// macOS input works in points.
#[cfg(target_os = "macos")]
mod mac {
    use super::{opacity, position, render, Shared, BOX};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    pub fn run(shared: &Shared) {
        let Ok(mut win) = crate::bar_window::Window::open() else { return };
        let dpi = win.scale();
        let size = (BOX * dpi).round() as usize;
        let half = (size / 2) as i32;
        let mut buf = vec![0u8; size * size * 4];
        let mut shown = false;
        while !shared.closed.load(Ordering::SeqCst) {
            let now = Instant::now();
            let motion = shared.motion.lock().ok().and_then(|m| *m);
            match motion {
                Some(m) if opacity(&m, now) > 0.0 => {
                    let (x, y) = position(&m, now);
                    render(&mut buf, size, dpi, &m, now);
                    win.show(&buf, size, size, (x * dpi).round() as i32 - half, (y * dpi).round() as i32 - half);
                    shown = true;
                    std::thread::sleep(Duration::from_millis(14));
                }
                _ => {
                    if shown {
                        win.hide();
                        shown = false;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
        win.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws a few frames of a glide and double click to PNGs when PANORAM_BUBBLE_DIR is set.
    #[test]
    fn render_click_frames() {
        let start = Instant::now();
        let m = Motion {
            from: (0.0, 0.0),
            to: (100.0, 100.0),
            start,
            click_at: Some(start + Duration::from_secs_f32(GLIDE)),
            clicks: 2,
        };
        let size = (BOX * 1.5) as usize;
        let mut buf = vec![0u8; size * size * 4];
        let dir = std::env::var("PANORAM_BUBBLE_DIR").ok();
        for (n, ms) in [100u64, 330, 450, 600, 1200].iter().enumerate() {
            let now = start + Duration::from_millis(*ms);
            render(&mut buf, size, 1.5, &m, now);
            if let Some(dir) = &dir {
                let mut img = image::RgbImage::new(size as u32, size as u32);
                for (i, px) in img.pixels_mut().enumerate() {
                    let a = buf[i * 4 + 3] as f32 / 255.0;
                    let bg = 236.0 * (1.0 - a);
                    *px = image::Rgb([
                        (buf[i * 4 + 2] as f32 + bg) as u8,
                        (buf[i * 4 + 1] as f32 + bg) as u8,
                        (buf[i * 4] as f32 + bg) as u8,
                    ]);
                }
                img.save(format!("{dir}/pointer-{n}-{ms}ms.png")).unwrap();
            }
        }
        assert_eq!(opacity(&m, start + Duration::from_secs(3)), 0.0);
        assert!(opacity(&m, start + Duration::from_millis(200)) > 0.9);
    }
}

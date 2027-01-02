//! An on-screen pointer that shows where Panoram clicks: before each click it glides to the
//! target, presses with a ring pulsing out from its tip, then fades away. While the bar is up it
//! comes out of the orb: it starts as a small orb with the orb's colours and light, and on the way
//! takes the arrow's shape, raised along a crease from its tip to its back. It's liquid like the
//! orb: a click's ring passes through it as a bulge, and it wobbles once after.
//!
//! Like the island bar, it's a click-through, always-on-top window left out of screen pictures,
//! so the AI never sees it: Windows' layered window, and on macOS the bar's kind of panel
//! (bar_window). On Linux it's the bar's kind of window too (X11 or layer-shell); Linux can't
//! leave a window out of screen pictures, so each picture Panoram takes waits for the pointer to
//! be hidden first, and the pointer comes back after it ([`hold_for_capture`]).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Seconds: the glide to the target, how long it lingers after the last click, and the fade.
const GLIDE: f32 = 0.32;
const LINGER: f32 = 0.6;
const FADE: f32 = 0.35;
const RING_LIFE: f32 = crate::ripple::LIFE;
/// Window size around the tip, at 100% scaling.
const BOX: f32 = 96.0;

#[derive(Clone, Copy)]
struct Motion {
    from: (f32, f32),
    to: (f32, f32),
    start: Instant,
    click_at: Option<Instant>,
    clicks: u8,
    /// Came out of the orb: it changes from the orb's round shape into the arrow on the way.
    born: bool,
    colors: [[f32; 3]; 3],
}

#[derive(Default)]
struct Shared {
    motion: Mutex<Option<Motion>>,
    closed: std::sync::atomic::AtomicBool,
    /// Bumped by every glide, click and hide, so a window with nothing to draw sleeps until then
    /// instead of looking every 25 ms.
    changes: std::sync::atomic::AtomicU64,
    changed: std::sync::Condvar,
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
        #[cfg(unix)]
        {
            let s = shared.clone();
            let _ = std::thread::Builder::new().name("pointer".into()).spawn(move || panel::run(&s));
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Ok(mut c) = held::CURRENT.lock() {
            *c = Arc::downgrade(&shared);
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
            // If the pointer is still showing, continue from where it is drawn; else from the
            // orb while the bar shows, else from the mouse.
            let mut born = false;
            let from = match *m {
                Some(prev) if now.duration_since(prev.start).as_secs_f32() < GLIDE + LINGER => {
                    position(&prev, now)
                }
                _ => match orb_start() {
                    Some(orb) => {
                        born = true;
                        orb
                    }
                    None => (from.0 as f32, from.1 as f32),
                },
            };
            *m = Some(Motion {
                from,
                to: (to.0 as f32, to.1 as f32),
                start: now,
                click_at: None,
                clicks: 0,
                born,
                colors: crate::overlay::orb_colors(),
            });
        }
        self.poke();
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
                    born: false,
                    colors: crate::overlay::orb_colors(),
                },
            };
            motion.click_at = Some(now);
            motion.clicks = count.clamp(1, 3);
            *m = Some(motion);
        }
        self.poke();
    }

    pub fn hide(&self) {
        self.shared.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        self.poke();
        #[cfg(windows)]
        imp::close(&self.shared);
    }

    /// Wakes the window's thread: there's something new to draw (or it should close).
    fn poke(&self) {
        {
            // Under the lock the macOS window waits with, so the wake can't fall between its
            // check and its wait.
            let _held = self.shared.motion.lock();
            self.shared.changes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.shared.changed.notify_all();
        #[cfg(windows)]
        imp::wake(&self.shared);
    }
}

impl Drop for Pointer {
    fn drop(&mut self) {
        self.hide();
    }
}

/// Where the pointer starts when it comes out of the orb: the orb's centre while the bar is
/// showing. Windows only, where the bar and the pointer share screen pixels.
fn orb_start() -> Option<(f32, f32)> {
    #[cfg(windows)]
    {
        crate::overlay::orb_spot().map(|(at, _, _)| at)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

use crate::ease::ease_in_out as ease;

fn position(m: &Motion, now: Instant) -> (f32, f32) {
    let k = ease(now.duration_since(m.start).as_secs_f32() / GLIDE);
    (m.from.0 + (m.to.0 - m.from.0) * k, m.from.1 + (m.to.1 - m.from.1) * k)
}

/// Overall opacity at `now`: on during the glide and clicks, then fading out. 0 means hidden.
/// Nothing left to draw until the next glide or click: no motion, or one that has appeared and
/// faded out (one in its first instant also has no opacity yet, but isn't finished).
fn finished(m: Option<&Motion>, now: Instant) -> bool {
    m.is_none_or(|m| now.saturating_duration_since(m.start) > Duration::from_millis(80) && opacity(m, now) <= 0.0)
}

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

/// Signed distance from `p` to a circle at `c` of radius `r`.
fn circle_sdf(p: (f32, f32), c: (f32, f32), r: f32) -> f32 {
    (p.0 - c.0).hypot(p.1 - c.1) - r
}

/// How round it still is: 1 as it leaves the orb, 0 once it's the arrow (on the way there).
fn roundness(m: &Motion, now: Instant) -> f32 {
    if !m.born {
        return 0.0;
    }
    1.0 - ease(now.duration_since(m.start).as_secs_f32() / (GLIDE * 0.85))
}

/// The orb's radius at 100% scaling (orb.rs), which the pointer starts at.
const ORB_R: f32 = 16.0;
/// Seconds of the wobble after a click.
const WOBBLE: f32 = 0.5;

/// Draws one frame: the pointer with its tip at the center of a `size` x `size` premultiplied
/// BGRA buffer, plus any click rings. Lit like the orb (deep core, light rim, a shine top left):
/// a height field, domed over its shape and raised along the crease from the tip to the back,
/// shaded from its slope.
fn render(buf: &mut [u8], size: usize, dpi: f32, m: &Motion, now: Instant) {
    buf.fill(0);
    let alpha = opacity(m, now);
    if alpha <= 0.0 {
        return;
    }
    let c = size as f32 / 2.0;
    let round = roundness(m, now);
    let rings: Vec<f32> = match m.click_at {
        Some(at) => (0..m.clicks)
            .filter_map(|i| Some(now.checked_duration_since(at)?.as_secs_f32() - i as f32 * 0.1))
            .filter(|a| (0.0..RING_LIFE).contains(a))
            .collect(),
        None => Vec::new(),
    };
    // After a click: a quick squash on the press, then a wobble that dies away.
    let wobble = m.click_at.map_or(1.0, |at| {
        let a = now.checked_duration_since(at).map_or(-1.0, |d| d.as_secs_f32());
        if (0.0..WOBBLE).contains(&a) {
            1.0 - 0.12 * (a * std::f32::consts::TAU / 0.2).sin() * (-a / 0.14).exp()
        } else {
            1.0
        }
    });
    let k = dpi * 1.25 * wobble;
    // Soft corners: the arrow drawn smaller and inflated by `soft`, its outline set back along the
    // tip's bisector so the rounded tip still lands on the point it clicks.
    let soft = 2.3 * dpi;
    let back = soft * std::f32::consts::FRAC_1_SQRT_2;
    let shape = ARROW.map(|(x, y)| (c + back + x * k * 0.9, c + back + y * k * 0.9));
    // The circle it starts as: the orb's size, centred where the arrow's middle will be.
    let mid = (c + 9.5 * k * (1.0 - round), c + 9.5 * k * (1.0 - round));
    let orb_r = ORB_R * dpi * (0.6 + 0.4 * round);
    // How far in its highest part is: the orb's centre while round, the arrow's middle after.
    let dome = orb_r * round + 4.6 * k * (1.0 - round);
    // The crease, from the tip to the back notch.
    let notch = (c + 10.5 * k, c + 10.5 * k);
    let ridge_len = (notch.0 - c).hypot(notch.1 - c);
    let ridge_dir = ((notch.0 - c) / ridge_len, (notch.1 - c) / ridge_len);
    let crease = 1.0 - round;
    // The orb's colours (overlay.rs): its light rim colour, its deep core, and the third.
    let [light, deep, third] = m.colors;

    // Signed distance (negative inside), with each ring's bulge as it passes.
    let dist = |p: (f32, f32)| -> f32 {
        let arrow = arrow_sdf(p, &shape) - soft;
        let d = if round > 0.0 { circle_sdf(p, mid, orb_r) * round + arrow * (1.0 - round) } else { arrow };
        let from_tip = (p.0 - c).hypot(p.1 - c);
        // The ring's wave travels out from the tip through the body: only the body swells, so
        // nothing grows outside its shape.
        let near = (1.0 - d.max(0.0) / (1.5 * dpi)).clamp(0.0, 1.0);
        if near <= 0.0 {
            return d;
        }
        let mut bulge = 0.0;
        for age in &rings {
            let t = age / RING_LIFE;
            let r = 30.0 * dpi * ease(t);
            bulge += 1.4 * dpi * (1.0 - t) * (-((from_tip - r) / (3.5 * dpi)).powi(2)).exp();
        }
        d - bulge * near
    };
    // Height at a point: a dome over the shape, plus the crease's ridge.
    let height = |p: (f32, f32)| -> f32 {
        // Inside depth, carried on smoothly just outside so the slope at the edge is even.
        let e = -dist(p);
        // A rounded profile whose slope stays finite at the edge (a sphere's goes upright there
        // and the shine sparkles along it).
        let dome_h = dome * 0.8 * (std::f32::consts::FRAC_PI_2 * (e / dome).clamp(-1.0, 1.0)).sin();
        let (vx, vy) = (p.0 - c, p.1 - c);
        let along = (vx * ridge_dir.0 + vy * ridge_dir.1).clamp(0.0, ridge_len);
        let off = (vx - ridge_dir.0 * along).hypot(vy - ridge_dir.1 * along);
        // A soft rounded ridge, not a fold.
        let ridge = 2.2 * k * (-(off / (2.4 * k)).powi(2)).exp() * crease * (e / (2.0 * dpi)).clamp(0.0, 1.0);
        dome_h + ridge
    };
    // Light from the top left, towards the viewer.
    let light_dir = {
        let (x, y, z) = (-0.45f32, -0.55f32, 0.7f32);
        let n = (x * x + y * y + z * z).sqrt();
        (x / n, y / n, z / n)
    };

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
            // Click ripples around the tip (ripple.rs), in the orb's colour.
            let dc = ((p.0 - c).powi(2) + (p.1 - c).powi(2)).sqrt();
            for age in &rings {
                let ring = crate::ripple::at(*age, dc, crate::ripple::POINTER_REACH, dpi);
                if ring > 0.0 {
                    over(&mut a, &mut col, ring, deep);
                }
            }
            let d = dist(p);
            // A soft shadow below, and the orb's glow round the edge, so it shows on any page.
            if d > 0.0 {
                let ds = dist((p.0 - 1.0 * dpi, p.1 - 2.0 * dpi));
                let shadow = 0.25 * (-ds.max(0.0) / (2.5 * dpi)).exp();
                if shadow > 0.003 {
                    over(&mut a, &mut col, shadow, [0.0; 3]);
                }
                let glow = 0.4 * (-d / (2.5 * dpi)).exp();
                if glow > 0.003 {
                    over(&mut a, &mut col, glow, light);
                }
            }
            let fill = (0.5 - d).clamp(0.0, 1.0);
            if fill > 0.0 {
                // The slope from the height field, as the light sees it.
                let hh = 0.75;
                let h0 = height(p);
                let gx = (height((p.0 + hh, p.1)) - h0) / hh;
                let gy = (height((p.0, p.1 + hh)) - h0) / hh;
                let n = {
                    let (x, y, z) = (-gx, -gy, 1.0f32);
                    let l = (x * x + y * y + z * z).sqrt();
                    (x / l, y / l, z / l)
                };
                let lit = (n.0 * light_dir.0 + n.1 * light_dir.1 + n.2 * light_dir.2).max(0.0);
                // The orb's colouring: the light colour where it faces up, deep where it turns
                // away, the third on the shadowed rim, and a white shine.
                let rim = 1.0 - n.2;
                let mut bc = crate::ease::mix(deep, light, lit.powf(1.4));
                bc = crate::ease::mix(bc, third, (rim * (1.0 - lit)).clamp(0.0, 1.0) * 0.6);
                let half = {
                    let (x, y, z) = (light_dir.0, light_dir.1, light_dir.2 + 1.0);
                    let l = (x * x + y * y + z * z).sqrt();
                    (x / l, y / l, z / l)
                };
                let spec = (n.0 * half.0 + n.1 * half.1 + n.2 * half.2).max(0.0).powi(40);
                // No shine on the outermost pixel, where the slope is only half seen.
                let inner = (-d / (1.2 * dpi)).clamp(0.0, 1.0);
                bc = crate::ease::mix(bc, [255.0; 3], (spec * 0.85 * inner).min(1.0));
                over(&mut a, &mut col, fill * 0.97, bc);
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
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IsWindow, MsgWaitForMultipleObjectsEx,
        PeekMessageW, PostMessageW, PostQuitMessage, MWMO_INPUTAVAILABLE, QS_ALLINPUT, WM_NULL, RegisterClassExW, ShowWindow,
        UpdateLayeredWindow, HTTRANSPARENT, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, ULW_ALPHA,
        WM_CLOSE, WM_DESTROY, WM_NCHITTEST, WM_QUIT, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    /// Wakes the window's thread from its wait for messages.
    pub fn wake(shared: &Shared) {
        let h = shared.hwnd.load(Ordering::SeqCst);
        if h != 0 {
            unsafe {
                PostMessageW(h as HWND, WM_NULL, 0, 0);
            }
        }
    }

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

    /// How long a window with nothing to draw waits at most before looking again.
    const IDLE_CHECK_MS: u32 = 1000;

    pub unsafe fn run(shared: &Shared) {
        let screen_dc = GetDC(std::ptr::null_mut());
        let dpi = (GetDeviceCaps(screen_dc, LOGPIXELSX as _) as f32 / 96.0).max(1.0);
        let size = (BOX * dpi).round() as i32;
        let half = size / 2;

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = crate::win32::wide("PanoramPointer");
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
        crate::screen::left_out::add(hwnd as isize);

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
            let seen = shared.changes.load(Ordering::SeqCst);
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
                    // Nothing to draw: wait for a message (a glide or click posts one) rather
                    // than look every 25 ms.
                    if super::finished(motion.as_ref(), now) && shared.changes.load(Ordering::SeqCst) == seen {
                        MsgWaitForMultipleObjectsEx(0, std::ptr::null(), IDLE_CHECK_MS, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    } else {
                        std::thread::sleep(Duration::from_millis(25));
                    }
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

/// macOS and Linux: the same pointer in a window like the bar's. Hands gives positions in points
/// on macOS, as macOS input works in points, and in pixels on Linux.
#[cfg(unix)]
mod panel {
    use super::{opacity, position, render, Shared, BOX};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    pub fn run(shared: &Shared) {
        let Ok(mut win) = crate::bar_window::Window::open() else { return };
        #[cfg(not(target_os = "macos"))]
        win.not_the_bar();
        let dpi = win.scale();
        // Input positions to the window's pixels.
        let k = if cfg!(target_os = "macos") { dpi } else { 1.0 };
        let size = (BOX * dpi).round() as usize;
        let half = (size / 2) as i32;
        let mut buf = vec![0u8; size * size * 4];
        let mut shown = false;
        while !shared.closed.load(Ordering::SeqCst) {
            let seen = shared.changes.load(Ordering::SeqCst);
            let now = Instant::now();
            let motion = shared.motion.lock().ok().and_then(|m| *m);
            let held = super::held::now();
            match motion {
                Some(m) if opacity(&m, now) > 0.0 && !held => {
                    let (x, y) = position(&m, now);
                    render(&mut buf, size, dpi, &m, now);
                    win.show(&buf, size, size, (x * k).round() as i32 - half, (y * k).round() as i32 - half);
                    shown = true;
                    super::held::shown(true);
                    std::thread::sleep(Duration::from_millis(14));
                }
                _ => {
                    if shown {
                        win.hide();
                        shown = false;
                    }
                    super::held::shown(false);
                    // Nothing to draw: asleep until a glide, click, hide or the end of a screen
                    // picture (or a second passes).
                    if !held && !super::finished(motion.as_ref(), now) {
                        std::thread::sleep(Duration::from_millis(25));
                    } else if let Ok(m) = shared.motion.lock() {
                        let _ = shared.changed.wait_timeout_while(m, Duration::from_secs(1), |_| shared.changes.load(Ordering::SeqCst) == seen);
                    }
                }
            }
        }
        super::held::shown(false);
        win.close();
    }
}

/// Linux: screen pictures wait for the pointer to be hidden, since nothing leaves it out of them.
/// On macOS and Windows the system leaves it out, so nothing waits.
#[cfg(unix)]
mod held {
    #[cfg(not(target_os = "macos"))]
    use std::sync::{Condvar, Mutex, Weak};

    /// (pictures being taken, the pointer is on screen).
    #[cfg(not(target_os = "macos"))]
    static STATE: Mutex<(u32, bool)> = Mutex::new((0, false));
    #[cfg(not(target_os = "macos"))]
    static CHANGED: Condvar = Condvar::new();
    /// The pointer showing now, to wake when a picture starts or ends.
    #[cfg(not(target_os = "macos"))]
    pub static CURRENT: Mutex<Weak<super::Shared>> = Mutex::new(Weak::new());

    /// A screen picture is being taken: the pointer stays hidden.
    pub fn now() -> bool {
        #[cfg(not(target_os = "macos"))]
        return STATE.lock().map(|s| s.0 > 0).unwrap_or(false);
        #[cfg(target_os = "macos")]
        false
    }

    pub fn shown(on: bool) {
        #[cfg(not(target_os = "macos"))]
        if let Ok(mut s) = STATE.lock() {
            if s.1 != on {
                s.1 = on;
                CHANGED.notify_all();
            }
        }
        #[cfg(target_os = "macos")]
        let _ = on;
    }

    #[cfg(not(target_os = "macos"))]
    pub fn poke() {
        let current = CURRENT.lock().ok().and_then(|c| c.upgrade());
        if let Some(s) = current {
            {
                let _held = s.motion.lock();
                s.changes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            s.changed.notify_all();
        }
    }

    /// While kept, the pointer stays off the screen.
    pub struct Hold(());

    #[cfg(not(target_os = "macos"))]
    pub fn hold() -> Hold {
        if let Ok(mut s) = STATE.lock() {
            s.0 += 1;
        }
        poke();
        // Until the pointer's window is hidden; a pointer that stopped answering doesn't hold a
        // picture up for more than a moment.
        if let Ok(s) = STATE.lock() {
            let _ = CHANGED.wait_timeout_while(s, std::time::Duration::from_millis(300), |s| s.1);
        }
        Hold(())
    }

    #[cfg(target_os = "macos")]
    pub fn hold() -> Hold {
        Hold(())
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            #[cfg(not(target_os = "macos"))]
            {
                if let Ok(mut s) = STATE.lock() {
                    s.0 = s.0.saturating_sub(1);
                }
                poke();
            }
        }
    }
}

/// Keeps the pointer off the screen while Panoram takes a screen picture (Linux; elsewhere the
/// system leaves it out and this does nothing).
#[cfg(unix)]
pub fn hold_for_capture() -> held::Hold {
    held::hold()
}

/// Windows leaves the pointer out of screen pictures itself.
#[cfg(windows)]
pub struct Hold;

#[cfg(windows)]
pub fn hold_for_capture() -> Hold {
    Hold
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
            born: true,
            colors: crate::overlay::orb_colors(),
        };
        let size = (BOX * 1.5) as usize;
        let mut buf = vec![0u8; size * size * 4];
        let dir = std::env::var("PANORAM_BUBBLE_DIR").ok();
        for (n, ms) in [0u64, 60, 120, 200, 330, 380, 450, 600, 1200].iter().enumerate() {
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
        // The window sleeps only when nothing is left to draw: not in a glide's first instant
        // (no opacity yet), not while it shows, and again once it has faded.
        assert!(finished(None, start));
        assert!(!finished(Some(&m), start));
        assert!(!finished(Some(&m), start + Duration::from_millis(200)));
        assert!(finished(Some(&m), start + Duration::from_secs(3)));
    }
}

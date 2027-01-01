//! Windows: the bar in a click-through, always-on-top layered window of its own, driven by its
//! window messages.

use super::{spot_path, Area, Bar};
use crate::meter::VoiceMeter;
use crate::ui_state::Captions;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, SRCCOPY, DeleteObject, GetDC, GetDeviceCaps, ReleaseDC,
    SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, LOGPIXELSX,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, IsWindow, LoadCursorW, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetCursor, SetWindowLongPtrW, SetWindowPos,
    GetForegroundWindow, ShowWindow, SystemParametersInfoW, UpdateLayeredWindow, EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND,
    GWL_EXSTYLE, HTCLIENT, OBJID_WINDOW,
    HTTRANSPARENT, HWND_TOPMOST, IDC_HAND, MA_NOACTIVATE, MSG, PM_REMOVE, QS_ALLINPUT, SM_CXSCREEN,
    SM_CYSCREEN, SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WM_QUIT, WM_SETCURSOR, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Another program came to the front (Windows tells us; nothing is polled).
static FRONT_CHANGED: AtomicBool = AtomicBool::new(false);
/// The event the overlay thread sleeps on while nothing changes (see [`wake`]).
static WAKE: AtomicIsize = AtomicIsize::new(0);

pub fn wake() {
    let h = WAKE.load(Ordering::Relaxed);
    if h != 0 {
        unsafe { SetEvent(h as _) };
    }
}

unsafe extern "system" fn on_front(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    FRONT_CHANGED.store(true, Ordering::Relaxed);
    wake();
}

/// The window in front was retitled (a browser switching tabs): the player looks again whether
/// that's where its sound plays. Other windows' titles and their parts' names are left alone.
unsafe extern "system" fn on_title(_: HWINEVENTHOOK, _: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
    if id_object == OBJID_WINDOW && id_child == 0 && !hwnd.is_null() && hwnd == GetForegroundWindow() {
        crate::media::front_changed();
    }
}

/// When a program comes to the front, the bar goes back on top then, and again shortly
/// after: a game often makes its window full screen and topmost a moment after it's in front.
const RAISE_AFTER: [Duration; 3] = [Duration::ZERO, Duration::from_millis(300), Duration::from_millis(1500)];
/// A game takes exclusive full screen a moment to a few seconds after it comes to the front.
const CHECK_AFTER: [Duration; 4] =
    [Duration::from_millis(500), Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(12)];

/// The pointer is over the bar (and Panoram isn't acting), or the bar is being dragged: the
/// window takes the mouse.
static HOT: AtomicBool = AtomicBool::new(false);
static PRESSED: AtomicBool = AtomicBool::new(false);
static RELEASED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Shared {
    hwnd: AtomicIsize,
    closed: AtomicBool,
}

pub struct Overlay {
    shared: Arc<Shared>,
}

impl Overlay {
    /// Starts the bar, driven by `voice` and `captions`. Returns immediately; the window
    /// lives on its own thread until [`Overlay::hide`] is called.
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
        // Clicks fall through to whatever is underneath, except on the bar (see HOT).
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
        // Clicking the bar doesn't take the focus from the app you're in.
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            PRESSED.store(true, Ordering::Relaxed);
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            RELEASED.store(true, Ordering::Relaxed);
            0
        }
        WM_CAPTURECHANGED => {
            RELEASED.store(true, Ordering::Relaxed);
            0
        }
        WM_WTSSESSION_CHANGE => {
            crate::screen::left_out::session_changed();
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

use crate::win32::wide;

unsafe fn work_area() -> Area {
    let mut r: RECT = std::mem::zeroed();
    if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as _, 0) == 0 || r.right <= r.left {
        r = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
    }
    Area { l: r.left as f32, t: r.top as f32, r: r.right as f32, b: r.bottom as f32 }
}

/// Windows "Animation effects" is off (Settings > Accessibility > Visual effects).
unsafe fn reduce_motion() -> bool {
    let mut on: i32 = 1;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0) != 0 && on == 0
}

unsafe fn run(voice: &VoiceMeter, captions: &Captions, shared: &Shared) {
    let screen_dc = GetDC(std::ptr::null_mut());
    let dpi = (GetDeviceCaps(screen_dc, LOGPIXELSX as _) as f32 / 96.0).max(1.0);
    let mut area = work_area();
    let mut bar = Bar::new(dpi, area);
    if let Ok(s) = std::fs::read_to_string(spot_path()) {
        bar.restore_spot(&s);
    }
    bar.reduce = reduce_motion();
    // The buffer is made once, big enough for the largest bar on this screen.
    let (max_w, max_h) = Bar::max_frame(dpi, area);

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
        0,
        0,
        1,
        1,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinst,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        ReleaseDC(std::ptr::null_mut(), screen_dc);
        return;
    }
    // Visible to the user, invisible to screen capture (Windows 10 2004 and later), except in a
    // Remote Desktop session, where that would hide it from the user too (screen.rs `left_out`).
    crate::screen::left_out::add(hwnd as isize);
    // Hears the session being connected locally or remotely, to change that.
    WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);

    // 32-bit top-down DIB with premultiplied BGRA, as UpdateLayeredWindow expects.
    let mem_dc = CreateCompatibleDC(screen_dc);
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: max_w as i32,
        biHeight: -(max_h as i32),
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
    let dib_buf = std::slice::from_raw_parts_mut(bits as *mut u8, max_w * max_h * 4);
    // Where the screen behind the bar is read for its frosted background. A plain copy of the
    // screen leaves layered windows such as the bar out (no CAPTUREBLT), so it never blurs itself.
    // The picture stays in memory: it's never saved or sent anywhere. In a Remote Desktop session
    // it's also kept for Panoram's own screen pictures to show instead of the bar.
    let (grab_w, grab_h) = Bar::max_backdrop(dpi, area);
    let grab_dc = CreateCompatibleDC(screen_dc);
    let mut gbmi = bmi;
    gbmi.bmiHeader.biWidth = grab_w as i32;
    gbmi.bmiHeader.biHeight = -(grab_h as i32);
    let mut gbits: *mut core::ffi::c_void = std::ptr::null_mut();
    let grab = CreateDIBSection(grab_dc, &gbmi, DIB_RGB_COLORS, &mut gbits, std::ptr::null_mut(), 0);
    let grab_old = if grab.is_null() { std::ptr::null_mut() } else { SelectObject(grab_dc, grab) };
    let grab_buf: &[u8] =
        if gbits.is_null() { &[] } else { std::slice::from_raw_parts(gbits as *const u8, grab_w * grab_h * 4) };
    let mut next_grab = Instant::now();
    let mut grabs_logged = 0;
    let mut behind: Vec<u8> = Vec::new();
    let mut frame: Vec<u8> = Vec::new();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    // The same picture, shared with a full-screen game that has the overlay loaded (ingame.rs).
    let ingame = crate::ingame::Writer::open();
    let screen = (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32);

    let event = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
    WAKE.store(event as isize, Ordering::Relaxed);
    shared.hwnd.store(hwnd as isize, Ordering::SeqCst);
    let hook = SetWinEventHook(
        EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_FOREGROUND,
        std::ptr::null_mut(),
        Some(on_front),
        0,
        0,
        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
    );
    let title_hook = SetWinEventHook(
        EVENT_OBJECT_NAMECHANGE,
        EVENT_OBJECT_NAMECHANGE,
        std::ptr::null_mut(),
        Some(on_title),
        0,
        0,
        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
    );
    let raise = || {
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    };
    let mut raise_at: Vec<Instant> = Vec::new();
    // When to look whether the program in front took the screen to itself (exclusive full
    // screen), where only the in-game overlay can show the bar.
    let mut check_at: Vec<Instant> = Vec::new();
    let mut msg: MSG = std::mem::zeroed();
    let mut last = Instant::now();
    let mut on_screen = false;
    let mut drawn: Option<(i32, i32, i32, i32)> = None;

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

        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let (mx, my) = (p.x as f32, p.y as f32);
        if PRESSED.swap(false, Ordering::Relaxed) && !bar.press(mx, my) {
            ReleaseCapture();
        }
        if bar.dragging() {
            bar.drag_to(mx, my);
        }
        let released = RELEASED.swap(false, Ordering::Relaxed);
        if released && bar.release() {
            if let Some(url) = bar.take_link() {
                crate::connect::open_page(url);
            }
        }
        let hot = super::tick(&mut bar, dt, (mx, my), busy, voice, captions, &mut area, || (work_area(), reduce_motion()));
        if hot != HOT.swap(hot, Ordering::Relaxed) {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let ex = if hot { ex & !(WS_EX_TRANSPARENT as isize) } else { ex | WS_EX_TRANSPARENT as isize };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        }
        if FRONT_CHANGED.swap(false, Ordering::Relaxed) {
            crate::media::front_changed();
            raise_at = RAISE_AFTER.iter().map(|d| now + *d).collect();
            check_at = CHECK_AFTER.iter().map(|d| now + *d).collect();
        }
        if check_at.first().is_some_and(|t| *t <= now) {
            check_at.remove(0);
            crate::ingame::maybe_load(|m| crate::logs::append("overlay", &m));
        }
        if let Some(g) = &ingame {
            g.alive();
        }

        // The frosted background: read what's behind the bar now and then while it's up, and
        // redraw only if it changed.
        if bar.shown() && !grab_buf.is_empty() && now >= next_grab {
            next_grab = now + super::BLUR_EVERY;
            if let Some((gx, gy, gw, gh)) = bar.backdrop_region() {
                let (gw, gh) = ((gw.max(1) as usize).min(grab_w), (gh.max(1) as usize).min(grab_h));
                let read_at = Instant::now();
                let read = BitBlt(grab_dc, 0, 0, gw as i32, gh as i32, screen_dc, gx, gy, SRCCOPY) != 0;
                // For the speed rule: how long reading the screen takes, the first few times.
                if grabs_logged < 3 {
                    grabs_logged += 1;
                    crate::logs::append("overlay", &format!("read {gw}x{gh} behind the bar in {:.2} ms", read_at.elapsed().as_secs_f64() * 1000.0));
                }
                if read && !crate::screen::left_out::by_windows() {
                    behind.clear();
                    for row in grab_buf.chunks(grab_w * 4).take(gh) {
                        behind.extend_from_slice(&row[..gw * 4]);
                    }
                    crate::screen::cover::set_behind(gx, gy, gw, gh, &behind);
                }
                if read
                    && bar.set_backdrop(grab_buf, grab_w * 4, gx, gy, gw, gh)
                {
                    drawn = None;
                }
            }
        }
        let animating = bar.animating();
        match bar.frame_rect() {
            Some(rect) => {
                if !on_screen {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    raise(); // just appeared: make sure nothing covers it
                    on_screen = true;
                }
                if raise_at.first().is_some_and(|t| *t <= now) {
                    raise_at.remove(0);
                    raise();
                }
                // Draw only when something changed.
                if animating || drawn != Some(rect) {
                    let (fx, fy) = (rect.0, rect.1);
                    let (fw, fh) = super::frame_size(rect, max_w, max_h);
                    frame.clear();
                    frame.resize(fw * fh * 4, 0);
                    bar.render(&mut frame, fw, fh, fx as f32, fy as f32);
                    for row in 0..fh {
                        dib_buf[row * max_w * 4..row * max_w * 4 + fw * 4]
                            .copy_from_slice(&frame[row * fw * 4..(row + 1) * fw * 4]);
                    }
                    let pos = POINT { x: fx, y: fy };
                    let sz = SIZE { cx: fw as i32, cy: fh as i32 };
                    let src = POINT { x: 0, y: 0 };
                    UpdateLayeredWindow(hwnd, screen_dc, &pos, &sz, mem_dc, &src, 0, &blend, ULW_ALPHA);
                    crate::screen::cover::set_shown(Some((fx, fy, fw as i32, fh as i32)));
                    if crate::taskbar_thumb::active() {
                        crate::taskbar_thumb::bar_drawn(Some((&frame, fw, fh)));
                    }
                    if let Some(g) = &ingame {
                        g.write(&frame, fw as u32, fh as u32, fx, fy, screen, true);
                    }
                    drawn = Some(rect);
                }
            }
            None => {
                if on_screen {
                    if crate::taskbar_thumb::active() {
                        crate::taskbar_thumb::bar_drawn(None);
                    }
                    ShowWindow(hwnd, SW_HIDE);
                    crate::screen::cover::set_shown(None);
                    if let Some(g) = &ingame {
                        g.write(&[], 0, 0, 0, 0, screen, false);
                    }
                    on_screen = false;
                    drawn = None;
                }
            }
        }

        // Sleep until the next frame, the next check, or a change.
        // Clicks arrive as window messages, so the pointer needn't be watched every frame.
        let wait = super::next_wait(&bar, now, animating, false, on_screen, raise_at.iter().chain(check_at.iter()));
        if !wait.is_zero() {
            MsgWaitForMultipleObjects(1, &event, 0, wait.as_millis().min(u32::MAX as u128) as u32, QS_ALLINPUT);
        }
    }

    WAKE.store(0, Ordering::Relaxed);
    WTSUnRegisterSessionNotification(hwnd);
    crate::screen::cover::set_shown(None);
    if !hook.is_null() {
        UnhookWinEvent(hook);
    }
    if !title_hook.is_null() {
        UnhookWinEvent(title_hook);
    }
    if !event.is_null() {
        windows_sys::Win32::Foundation::CloseHandle(event);
    }
    SelectObject(mem_dc, old);
    DeleteObject(dib);
    DeleteDC(mem_dc);
    if !grab.is_null() {
        SelectObject(grab_dc, grab_old);
        DeleteObject(grab);
    }
    DeleteDC(grab_dc);
    ReleaseDC(std::ptr::null_mut(), screen_dc);
    if IsWindow(hwnd) != 0 {
        DestroyWindow(hwnd);
    }
}

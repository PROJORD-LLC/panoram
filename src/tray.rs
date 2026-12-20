//! Panoram's icon by the clock (plan part M): the one place with a menu, for when voice can't be
//! used. Its menu has Turn on or Turn off (a real off: the microphone closes) and Quit Panoram.
//! Sleep and Wake take Turn on/off's place once the wake word exists (part K).
//!
//! Windows only for now: our own small notification-area icon, on its own thread. The menu's
//! choices are queued here for the window (main.rs) to act on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// A choice from the icon's menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    TurnOn,
    TurnOff,
    Quit,
}

static ACTIONS: Mutex<Vec<Action>> = Mutex::new(Vec::new());
static WAKE: OnceLock<eframe::egui::Context> = OnceLock::new();
/// Whether Panoram is on (listening), for the menu and the tooltip.
static ON: AtomicBool = AtomicBool::new(false);

fn queue(a: Action) {
    if let Ok(mut q) = ACTIONS.lock() {
        q.push(a);
    }
    if let Some(ctx) = WAKE.get() {
        ctx.request_repaint();
    }
}

/// Closes Panoram as if "Quit Panoram" were picked: for a clear "I don't agree" to the terms.
pub fn quit() {
    queue(Action::Quit);
}

/// For the window: what was picked from the menu since it last looked.
pub fn take_actions() -> Vec<Action> {
    ACTIONS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Shows the icon. `ctx` wakes the window when something is picked.
pub fn show(ctx: &eframe::egui::Context) {
    let _ = WAKE.set(ctx.clone());
    imp::show();
}

/// Keeps the tooltip and menu in step with whether Panoram is on. Cheap when nothing changed.
pub fn set_on(on: bool) {
    if ON.swap(on, Ordering::Relaxed) != on {
        imp::refresh();
    }
}

/// Takes the icon away (on quitting), so no ghost icon stays by the clock.
pub fn remove() {
    imp::remove();
}

#[cfg_attr(not(windows), allow(dead_code))]
fn tooltip() -> &'static str {
    if ON.load(Ordering::Relaxed) {
        "Panoram: listening"
    } else {
        "Panoram: off"
    }
}

#[cfg(windows)]
mod imp {
    use super::{queue, tooltip, Action, ON};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
        GetCursorPos, GetMessageW, GetSystemMetrics, LoadImageW, PostMessageW, RegisterClassW,
        RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, HICON, HWND_MESSAGE,
        IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    const CALLBACK: u32 = WM_APP + 41;
    const ID_TOGGLE: usize = 1;
    const ID_QUIT: usize = 2;
    static HWND_: AtomicIsize = AtomicIsize::new(0);
    static ICON: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR_CREATED: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = ICON.load(Ordering::Relaxed) as HICON;
        for (dst, src) in d.szTip.iter_mut().zip(tooltip().encode_utf16().take(127)) {
            *dst = src;
        }
        d
    }

    fn add(hwnd: HWND) {
        let d = data(hwnd);
        if unsafe { Shell_NotifyIconW(NIM_ADD, &d) } == 0 {
            crate::logs::append("tray", "Windows didn't add the tray icon");
        }
    }

    pub fn show() {
        if HWND_.load(Ordering::Relaxed) != 0 {
            return;
        }
        let _ = std::thread::Builder::new().name("tray".into()).spawn(|| unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("PanoramTray");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                crate::logs::append("tray", "couldn't make the tray icon's window");
                return;
            }
            // The program's own icon (embedded by build.rs as resource 1), at the small size.
            let icon = LoadImageW(
                inst,
                1 as _,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            );
            ICON.store(icon as isize, Ordering::Relaxed);
            TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) as isize, Ordering::Relaxed);
            HWND_.store(hwnd as isize, Ordering::Relaxed);
            add(hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }

    pub fn refresh() {
        let hwnd = HWND_.load(Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            let d = data(hwnd);
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
        }
    }

    pub fn remove() {
        let hwnd = HWND_.swap(0, Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            let d = data(hwnd);
            unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
        }
    }

    unsafe fn menu(hwnd: HWND) {
        let m = CreatePopupMenu();
        let on = ON.load(Ordering::Relaxed);
        let toggle = wide(if on { "Turn off" } else { "Turn on" });
        let quit = wide("Quit Panoram");
        AppendMenuW(m, MF_STRING, ID_TOGGLE, toggle.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(m, MF_STRING, ID_QUIT, quit.as_ptr());
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Without this, the menu doesn't close when clicking elsewhere.
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(m);
        match picked as usize {
            ID_TOGGLE => queue(if on { Action::TurnOff } else { Action::TurnOn }),
            ID_QUIT => queue(Action::Quit),
            _ => {}
        }
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == CALLBACK {
            if matches!(l as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                menu(hwnd);
            }
            return 0;
        }
        // Explorer restarted: put the icon back.
        if msg as isize == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
            add(hwnd);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

#[cfg(not(windows))]
mod imp {
    // macOS (menu-bar item) and Linux (StatusNotifierItem) come with part F.
    pub fn show() {}
    pub fn refresh() {}
    pub fn remove() {}
}

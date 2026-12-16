//! When you last pressed a key or a mouse button yourself, as opposed to Panoram's own simulated
//! input, so Panoram can tell your window switches from its own and hold its typing while you type.
//! Only the times are kept: never which keys or where. Windows only (low-level input hooks, which
//! mark simulated input); elsewhere nothing is known and Panoram types as before.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Milliseconds since [`epoch`] at your last key press / mouse button press (0 = none yet).
static LAST_KEY: AtomicU64 = AtomicU64::new(0);
static LAST_CLICK: AtomicU64 = AtomicU64::new(0);

fn epoch() -> Instant {
    static E: OnceLock<Instant> = OnceLock::new();
    *E.get_or_init(Instant::now)
}

fn stamp() -> u64 {
    epoch().elapsed().as_millis() as u64 + 1
}

fn at(ms: u64) -> Option<Instant> {
    (ms != 0).then(|| epoch() + Duration::from_millis(ms - 1))
}

/// When you last pressed a key yourself.
pub fn last_key() -> Option<Instant> {
    at(LAST_KEY.load(Ordering::Relaxed))
}

/// When you last pressed a key or a mouse button yourself.
pub fn last_any() -> Option<Instant> {
    match (last_key(), at(LAST_CLICK.load(Ordering::Relaxed))) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Whether you pressed a key or a mouse button yourself after `t`.
pub fn since(t: Instant) -> bool {
    last_any().is_some_and(|u| u > t)
}

/// Starts watching (once). Without it, nothing is known and the above report no input.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        epoch();
        imp::start();
    });
}

#[cfg(windows)]
mod imp {
    use super::{stamp, LAST_CLICK, LAST_KEY};
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, SetWindowsHookExW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG,
        MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
        WM_SYSKEYDOWN, WM_XBUTTONDOWN,
    };

    unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && (w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN) {
            let k = &*(l as *const KBDLLHOOKSTRUCT);
            if k.flags & LLKHF_INJECTED == 0 {
                LAST_KEY.store(stamp(), Ordering::Relaxed);
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        let down = matches!(w as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN);
        if code >= 0 && down {
            let m = &*(l as *const MSLLHOOKSTRUCT);
            // Touch and pen taps arrive as mouse clicks too, marked as injected.
            if m.flags & LLMHF_INJECTED == 0 {
                LAST_CLICK.store(stamp(), Ordering::Relaxed);
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    pub fn start() {
        let _ = std::thread::Builder::new().name("user-input".into()).spawn(|| unsafe {
            let k = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), std::ptr::null_mut(), 0);
            let m = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), std::ptr::null_mut(), 0);
            if k.is_null() && m.is_null() {
                return;
            }
            // Low-level hooks are called on this thread, so it has to pump messages.
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
        });
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn start() {}
}

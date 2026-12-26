//! Taking over: press a key or click while Panoram is doing something, and the task stops at once
//! so you have the keyboard and mouse. Panoram stays on and keeps listening ("keep going" picks
//! the task up again).
//!
//! Only once Panoram has used the keyboard or mouse in the task: a task that only looks at the
//! screen and answers ("what am I doing in VS Code?") isn't using them, so playing a game or typing
//! meanwhile doesn't stop it (Dec 21, 2026).
//!
//! Only your own presses count. Windows marks input that a program sends (Panoram's hands, remote
//! tools) as injected; those are ignored. So are mouse movement and the scroll wheel (a nudged
//! mouse shouldn't stop anything), modifier keys on their own, volume and media keys, and clicks
//! on Panoram's own windows (the bubble, captions, the main window).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The running task's cancel flag, while there is one.
static TASK: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
/// The last task was stopped because you took over.
static TOOK_OVER: AtomicBool = AtomicBool::new(false);
/// The running task has pressed a key, clicked, typed or moved the mouse.
static HANDS: AtomicBool = AtomicBool::new(false);
/// You pressed a key or clicked during the running task, before it used its hands.
static OWN: AtomicBool = AtomicBool::new(false);
/// The setting ("Stop when I use the keyboard or mouse"); on by default.
static ENABLED: AtomicBool = AtomicBool::new(true);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Keys the hook has seen, sent or not (for the check).
static KEYS_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// A task started: your next key or click stops it.
pub fn task_started(cancel: &Arc<AtomicBool>) {
    TOOK_OVER.store(false, Ordering::Relaxed);
    HANDS.store(false, Ordering::Relaxed);
    OWN.store(false, Ordering::Relaxed);
    if let Ok(mut t) = TASK.lock() {
        *t = Some(cancel.clone());
    }
    start();
}

/// A lane took the keyboard and mouse (lanes.rs `claim`): from now on your key or click stops
/// this lane, whichever lane last registered. The lane that was already registered keeps what it
/// noted (a key you pressed while it was only looking).
pub fn hands_taken(cancel: &Arc<AtomicBool>) {
    let mine = TASK.lock().is_ok_and(|t| t.as_ref().is_some_and(|c| Arc::ptr_eq(c, cancel)));
    if !mine {
        task_started(cancel);
    }
}

/// A task ended. Returns whether it ended because you took over.
/// A task that ends after a newer one started leaves the newer one's flags alone.
pub fn task_ended(cancel: &Arc<AtomicBool>) -> bool {
    if let Ok(mut t) = TASK.lock() {
        if t.as_ref().is_some_and(|c| Arc::ptr_eq(c, cancel)) {
            *t = None;
            return TOOK_OVER.swap(false, Ordering::Relaxed);
        }
    }
    false
}

/// Whether the running task is being stopped because you took over (before `task_ended`).
pub fn taking_over() -> bool {
    TOOK_OVER.load(Ordering::Relaxed)
}

/// Panoram used the keyboard or mouse for the running task: from now on your own key or click
/// stops it.
pub fn hands_used() {
    HANDS.store(true, Ordering::Relaxed);
}

/// Whether the running task may start using the keyboard or mouse. Not when you pressed a key or
/// clicked while it was only looking: you've moved on (Alt+Tab to another window, say), and its
/// first move would take that back from you. The task stops as taken over instead (Dec 23, 2026:
/// a task watching for an ad switched back to the video after the owner had Alt+Tabbed away).
pub fn may_use_hands() -> bool {
    if !ENABLED.load(Ordering::Relaxed) || HANDS.load(Ordering::Relaxed) || !OWN.load(Ordering::Relaxed) {
        return true;
    }
    if let Ok(t) = TASK.lock() {
        if let Some(cancel) = t.as_ref() {
            if !cancel.swap(true, Ordering::Relaxed) {
                TOOK_OVER.store(true, Ordering::Relaxed);
                crate::lanes::wake();
            }
        }
    }
    false
}

/// You pressed a key or clicked: stop the running task, if any, once it has used its hands.
fn touched() {
    OWN.store(true, Ordering::Relaxed);
    if !ENABLED.load(Ordering::Relaxed) || !HANDS.load(Ordering::Relaxed) {
        return;
    }
    // try_lock: the hook must never wait (Windows drops slow hooks).
    let Ok(t) = TASK.try_lock() else { return };
    if let Some(cancel) = t.as_ref() {
        if !cancel.swap(true, Ordering::Relaxed) {
            TOOK_OVER.store(true, Ordering::Relaxed);
            // Notifying never waits, so the hook stays quick.
            crate::lanes::wake();
        }
    }
}

/// Starts watching (once): Windows only for now.
fn start() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    #[cfg(windows)]
    imp::start();
}

/// Keys that don't mean "I'm taking over": modifiers alone, volume and media keys.
fn ignored_key(vk: u32) -> bool {
    matches!(vk,
        0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5 // shift, ctrl, alt, caps lock, Windows keys
        | 0xAD..=0xB7 // volume, media and launch keys
        | 0xFF)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, GetWindowThreadProcessId, SetWindowsHookExW, WindowFromPoint,
        KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
        WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
    };

    unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && (w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN) {
            let k = &*(l as *const KBDLLHOOKSTRUCT);
            super::KEYS_SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if k.flags & LLKHF_INJECTED == 0 && !super::ignored_key(k.vkCode) {
                super::touched();
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        let down = matches!(w as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN);
        if code >= 0 && down {
            let m = &*(l as *const MSLLHOOKSTRUCT);
            if m.flags & LLMHF_INJECTED == 0 && !on_panoram(m.pt) {
                super::touched();
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    /// The click landed on one of Panoram's own windows.
    fn on_panoram(pt: POINT) -> bool {
        let h = unsafe { WindowFromPoint(pt) };
        if h.is_null() {
            return false;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        pid == std::process::id()
    }

    pub fn start() {
        let _ = std::thread::Builder::new().name("takeover".into()).spawn(|| unsafe {
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), std::ptr::null_mut(), 0);
            let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), std::ptr::null_mut(), 0);
            if kb.is_null() && ms.is_null() {
                crate::logs::append("take", "couldn't watch the keyboard and mouse for taking over");
                return;
            }
            // Low-level hooks are called on this thread's message loop.
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        });
    }
}

/// Checks with the real hook that sent input doesn't count: starts a pretend task, sends F24 (a
/// key nothing uses) the way Panoram's hands do, and says whether the task survived. Then waits
/// `secs` for a real key press, to show that one does stop it. `Panoram --takeover-check 10`.
#[cfg(windows)]
pub fn check(secs: u64) -> String {
    if !crate::input_gate::allowed() {
        return "the keyboard isn't used under tests".to_string();
    }
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP};
    let cancel = Arc::new(AtomicBool::new(false));
    task_started(&cancel);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0x87, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: crate::actor::STAMP as usize } },
    };
    let inputs = [key(0), key(KEYEVENTF_KEYUP)];
    unsafe { SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    std::thread::sleep(std::time::Duration::from_millis(500));
    let seen = KEYS_SEEN.load(Ordering::Relaxed);
    let sent = match (cancel.load(Ordering::Relaxed), seen) {
        (true, _) => "FAILED: sent input stopped the task".to_string(),
        (false, 0) => "FAILED: the hook saw no keys at all".to_string(),
        (false, n) => format!("ok: the hook saw {n} key press(es) sent by a program and ignored them"),
    };
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < secs && !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let real = if cancel.load(Ordering::Relaxed) {
        format!("ok: your key press or click stopped it after {:.1}s", start.elapsed().as_secs_f64())
    } else {
        format!("no real key press or click in {secs}s")
    };
    task_ended(&cancel);
    format!("{sent}\n{real}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_keys_take_over() {
        assert!(!ignored_key(0x41)); // A
        assert!(!ignored_key(0x20)); // space
        assert!(!ignored_key(0x1B)); // Escape
        assert!(ignored_key(0xA0)); // left shift
        assert!(ignored_key(0x11)); // ctrl
        assert!(ignored_key(0xAF)); // volume up
    }

    #[test]
    fn only_the_running_task_stops() {
        let a = Arc::new(AtomicBool::new(false));
        if let Ok(mut t) = TASK.lock() {
            *t = Some(a.clone());
        }
        // Only looking so far: your keys and clicks are yours, and the task carries on.
        HANDS.store(false, Ordering::Relaxed);
        touched();
        assert!(!a.load(Ordering::Relaxed));
        // Once it has used the keyboard or mouse, a key press takes over.
        hands_used();
        touched();
        assert!(a.load(Ordering::Relaxed));
        assert!(task_ended(&a));
        // Nothing running: a key press does nothing, and the next task doesn't count as taken over.
        touched();
        let b = Arc::new(AtomicBool::new(false));
        if let Ok(mut t) = TASK.lock() {
            *t = Some(b.clone());
        }
        assert!(!task_ended(&b));
        assert!(!b.load(Ordering::Relaxed));
        // An old task that ends after a newer one started leaves the newer one's take-over alone.
        let (old, new) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        if let Ok(mut t) = TASK.lock() {
            *t = Some(new.clone());
        }
        HANDS.store(true, Ordering::Relaxed);
        touched();
        assert!(!task_ended(&old));
        assert!(task_ended(&new));
        // In the same test, since these share the statics. A task that's only looking keeps going
        // when you press a key (Alt+Tab away), but can't then use the keyboard or mouse: it stops.
        let c = Arc::new(AtomicBool::new(false));
        task_started(&c);
        assert!(may_use_hands());
        touched();
        assert!(!c.load(Ordering::Relaxed));
        assert!(!may_use_hands());
        assert!(c.load(Ordering::Relaxed));
        assert!(task_ended(&c));
        // Without a key press of yours, a looking task may start using its hands.
        let d = Arc::new(AtomicBool::new(false));
        task_started(&d);
        assert!(may_use_hands());
        assert!(!task_ended(&d));
    }
}

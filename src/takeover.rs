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
static STARTED: AtomicBool = AtomicBool::new(false);
/// Keys the hook has seen, sent or not (for the check).
static KEYS_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
    if HANDS.load(Ordering::Relaxed) || !OWN.load(Ordering::Relaxed) {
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

/// One key press, click or mouse move the hook saw. Input Panoram sent (injected, with its stamp,
/// actor.rs `STAMP`) means it's controlling the keyboard and mouse, whichever part of Panoram sent
/// it (owner, Dec 30, 2026: game play sends its own and wasn't counted, so W didn't stop it).
/// Your own press or click (`counts`: not a move, a modifier or a click on Panoram) stops the
/// running task once Panoram is controlling. Other programs' sent input is neither.
fn seen(injected: bool, extra: usize, counts: bool) {
    if injected {
        if extra == crate::actor::STAMP as usize && !HANDS.load(Ordering::Relaxed) {
            hands_used();
        }
    } else if counts {
        touched();
    }
}

/// You pressed a key or clicked: stop the running task, if any, once it has used its hands.
fn touched() {
    OWN.store(true, Ordering::Relaxed);
    if !HANDS.load(Ordering::Relaxed) {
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
            super::seen(k.flags & LLKHF_INJECTED != 0, k.dwExtraInfo, !super::ignored_key(k.vkCode));
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        let down = matches!(w as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN);
        if code >= 0 {
            let m = &*(l as *const MSLLHOOKSTRUCT);
            let injected = m.flags & LLMHF_INJECTED != 0;
            // Moves count only as Panoram's; your clicks count unless they're on Panoram.
            if injected || down {
                super::seen(injected, m.dwExtraInfo, down && !injected && !on_panoram(m.pt));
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

    /// The stop is a safety feature, armed by Panoram's stamp on what it sends ([`seen`]): every
    /// keyboard Panoram opens carries it, and so does input sent another way, or a part of
    /// Panoram could control the computer without your key or click stopping it.
    #[test]
    fn everything_panoram_sends_carries_its_stamp() {
        // (file, why it needs no stamp)
        const SENDS_NOTHING: &[(&str, &str)] = &[
            ("engine.rs", "reads where the pointer is, and sends nothing"),
            ("input_gate.rs", "its test's sample code"),
            ("door.rs", "its test lists the names it looks for"),
            ("takeover.rs", "this test"),
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                if SENDS_NOTHING.iter().any(|(f, _)| *f == rel) {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                for (i, line) in lines.iter().enumerate() {
                    let t = line.trim_start();
                    // Built from parts, so this line isn't taken for one that sends (input_gate.rs).
                    let (opens, sends) = (concat!("Enigo::new", "("), concat!("SendInput", "("));
                    if t.starts_with("//") || !(line.contains(opens) || line.contains(sends)) {
                        continue;
                    }
                    // The stamp in the few lines that build what's sent.
                    let near = lines[i.saturating_sub(4)..=i].join("\n");
                    if !(near.contains("enigo_settings()") || near.contains("STAMP")) {
                        bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "send input with crate::actor::enigo_settings() (or STAMP in dwExtraInfo), so taking over stops it:\n{}", bad.join("\n"));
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
        // Panoram's own stamped input marks it controlling, wherever it came from (`seen`);
        // another program's sent input doesn't, and a press of yours then stops the task.
        let s = Arc::new(AtomicBool::new(false));
        task_started(&s);
        seen(true, 0x1234, true);
        seen(false, 0, true);
        assert!(!s.load(Ordering::Relaxed), "only looking: another program's input and your key leave it");
        seen(true, crate::actor::STAMP as usize, false);
        seen(false, 0, false);
        assert!(!s.load(Ordering::Relaxed), "a move or modifier of yours doesn't stop it");
        seen(false, 0, true);
        assert!(s.load(Ordering::Relaxed), "your key stops it once Panoram is controlling");
        assert!(task_ended(&s));
    }
}

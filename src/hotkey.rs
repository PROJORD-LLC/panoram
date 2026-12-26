//! Escape stops Pano while it's doing something on the computer (a task, or playing a game for
//! you); Panoram stays on. The rest of the time Escape is left to the program in front: it
//! turned Panoram off when it opened Minecraft's menu (owner, Dec 22, 2026). The key is only
//! watched, never taken: Escape still reaches whatever window you pressed it in. Escape presses
//! Panoram sends itself (the AI closing a menu) are ignored.
//!
//! The system tells Panoram when Escape goes down: on Windows the low-level keyboard hook
//! userinput.rs keeps, on macOS a listen-only event tap (once Input Monitoring is allowed), on
//! Linux XInput's raw key events (X11, and XWayland apps under Wayland). Where that notice can't be
//! had, the key's state is read every 15 ms while Pano acts or a ring sounds, and not at all
//! otherwise.

use crate::waits::Signal;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// When Panoram last pressed Escape itself (ms since the epoch).
static SELF_ESCAPE_MS: AtomicU64 = AtomicU64::new(0);
/// How long after Panoram's own Escape a held-down Escape is still considered its own.
const SELF_GRACE_MS: u64 = 600;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Called by the hands just before and after they press Escape.
pub fn note_self_escape() {
    SELF_ESCAPE_MS.store(now_ms(), Ordering::Relaxed);
}

/// Someone waiting for Escape: while `live`, a press calls `on_escape` if `acting` holds then.
struct Watcher {
    live: Box<dyn Fn() -> bool + Send>,
    acting: Box<dyn Fn() -> bool + Send>,
    on_escape: Box<dyn Fn() + Send>,
}

static WATCHERS: Mutex<Vec<Watcher>> = Mutex::new(Vec::new());

/// A task started or a ring began: where the key's state is read instead of the system's notice,
/// the reading starts.
static ACTING: Signal = Signal::new();

/// Calls `on_escape` each time the user presses Escape while `running` is set and Pano is acting
/// (a request is being worked on). An Escape already down when a task starts doesn't count, as one
/// already down when Panoram was turned on doesn't: only a press does.
pub fn watch_escape(running: Arc<AtomicBool>, on_escape: impl Fn() + Send + 'static) {
    add(Watcher {
        live: Box::new(move || running.load(Ordering::Relaxed)),
        acting: Box::new(|| crate::actor::running_task().is_some()),
        on_escape: Box::new(on_escape),
    });
}

/// Calls `on_escape` when the user presses Escape while `active()` holds: a timer's ring stops on
/// Escape whatever is in front (chime.rs). Forgotten once `active()` is false.
pub fn watch_escape_while(active: fn() -> bool, on_escape: impl Fn() + Send + 'static) {
    add(Watcher { live: Box::new(active), acting: Box::new(active), on_escape: Box::new(on_escape) });
}

fn add(w: Watcher) {
    WATCHERS.lock().unwrap_or_else(|e| e.into_inner()).push(w);
    listen();
    ACTING.notify();
}

/// A task started (actor.rs).
pub fn task_started() {
    ACTING.notify();
}

/// Escape went down (a press, not a key held down). Runs on the thread that hands presses on.
fn pressed() {
    if now_ms().saturating_sub(SELF_ESCAPE_MS.load(Ordering::Relaxed)) <= SELF_GRACE_MS {
        return;
    }
    let mut w = WATCHERS.lock().unwrap_or_else(|e| e.into_inner());
    w.retain(|w| (w.live)());
    for w in w.iter().filter(|w| (w.acting)()) {
        (w.on_escape)();
    }
}

/// Whether a press would count now: someone waits for it and Pano acts (or a ring sounds).
fn acting_now() -> bool {
    WATCHERS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|w| (w.live)() && (w.acting)())
}

/// Starts taking the system's notice of Escape (once), and a thread that hands each press on.
fn listen() {
    if cfg!(test) {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<()>();
        let _ = std::thread::Builder::new().name("escape".into()).spawn(move || {
            for () in rx {
                pressed();
            }
        });
        if !imp::listen(tx.clone()) {
            crate::logs::append("escape", "the system's notice of Escape can't be had here: its state is read while Pano acts");
            let _ = std::thread::Builder::new().name("escape-read".into()).spawn(move || read_key(tx));
        }
    });
}

/// Where the system gives no notice: reads Escape every 15 ms while a press would count, and
/// sleeps until a task starts or a ring begins otherwise.
fn read_key(presses: crossbeam_channel::Sender<()>) {
    let Some(mut key) = imp::EscapeKey::open() else { return };
    let mut was_down = true;
    loop {
        let seen = ACTING.seen();
        if !acting_now() {
            was_down = true;
            ACTING.wait(seen);
            continue;
        }
        let down = key.down();
        if down && !was_down && presses.send(()).is_err() {
            return;
        }
        was_down = down;
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

    /// Escape presses, from the low-level keyboard hook (userinput.rs). False if it can't be set.
    pub fn listen(presses: crossbeam_channel::Sender<()>) -> bool {
        crate::userinput::escape_presses(presses)
    }

    pub struct EscapeKey;

    impl EscapeKey {
        pub fn open() -> Option<EscapeKey> {
            Some(EscapeKey)
        }
        pub fn down(&mut self) -> bool {
            (unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } as u16 & 0x8000) != 0
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::OnceLock;

    type CFTypeRef = *const c_void;
    type TapCallback = extern "C" fn(proxy: *mut c_void, kind: u32, event: *mut c_void, user: *mut c_void) -> *mut c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
        fn CGEventTapCreate(tap: u32, place: u32, options: u32, events: u64, callback: TapCallback, user: *mut c_void) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
        fn CGPreflightListenEventAccess() -> bool;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: CFTypeRef);
        fn CFRunLoopRun();
        static kCFRunLoopCommonModes: CFTypeRef;
    }
    /// kCGEventSourceStateCombinedSessionState
    const COMBINED_SESSION: i32 = 0;
    /// kVK_Escape
    const ESCAPE: u16 = 0x35;
    /// kCGEventKeyDown; macOS turning a tap off (kCGEventTapDisabledByTimeout,
    /// kCGEventTapDisabledByUserInput).
    const KEY_DOWN: u32 = 10;
    const TAP_OFF: [u32; 2] = [0xFFFF_FFFE, 0xFFFF_FFFF];
    /// kCGKeyboardEventKeycode, kCGKeyboardEventAutorepeat
    const KEYCODE: u32 = 9;
    const REPEAT: u32 = 8;

    static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static PRESSES: OnceLock<crossbeam_channel::Sender<()>> = OnceLock::new();

    extern "C" fn on_event(_proxy: *mut c_void, kind: u32, event: *mut c_void, _user: *mut c_void) -> *mut c_void {
        if TAP_OFF.contains(&kind) {
            let tap = TAP.load(Ordering::SeqCst);
            if !tap.is_null() {
                unsafe { CGEventTapEnable(tap, true) };
            }
            return event;
        }
        if event.is_null() || unsafe { CGEventGetIntegerValueField(event, KEYCODE) } != ESCAPE as i64 {
            return event;
        }
        // A press, not the key held down repeating.
        if kind == KEY_DOWN && unsafe { CGEventGetIntegerValueField(event, REPEAT) } == 0 {
            if let Some(tx) = PRESSES.get() {
                let _ = tx.send(());
            }
        }
        event
    }

    /// Escape presses from a listen-only event tap on its own thread. Only once Input Monitoring
    /// is allowed, so asking here never brings up the system's permission prompt; false otherwise.
    pub fn listen(presses: crossbeam_channel::Sender<()>) -> bool {
        if !unsafe { CGPreflightListenEventAccess() } || PRESSES.set(presses).is_err() {
            return false;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<bool>(1);
        let spawned = std::thread::Builder::new().name("escape-tap".into()).spawn(move || unsafe {
            let mask = 1u64 << KEY_DOWN;
            // kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionListenOnly
            let tap = CGEventTapCreate(1, 0, 1, mask, on_event, std::ptr::null_mut());
            if tap.is_null() {
                let _ = tx.send(false);
                return;
            }
            TAP.store(tap, Ordering::SeqCst);
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            let _ = tx.send(true);
            // The tap's events arrive through this thread's run loop, for as long as Panoram runs.
            CFRunLoopRun();
        });
        spawned.is_ok() && rx.recv().unwrap_or(false)
    }

    pub struct EscapeKey;

    impl EscapeKey {
        pub fn open() -> Option<EscapeKey> {
            Some(EscapeKey)
        }
        pub fn down(&mut self) -> bool {
            unsafe { CGEventSourceKeyState(COMBINED_SESSION, ESCAPE) }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    /// X11 only (also XWayland apps under Wayland, where focused native Wayland apps can't be seen).
    pub struct EscapeKey(RustConnection);

    /// The Escape keycode on every modern X server (evdev).
    const ESCAPE: usize = 9;

    /// Escape presses from XInput's raw key events on their own connection and thread, which
    /// sleeps until the X server sends one. False without XInput 2.1.
    pub fn listen(presses: crossbeam_channel::Sender<()>) -> bool {
        use x11rb::protocol::xinput::{self, ConnectionExt as _};
        use x11rb::protocol::Event;
        let Ok((conn, screen)) = x11rb::connect(None) else { return false };
        let Some(root) = conn.setup().roots.get(screen).map(|s| s.root) else { return false };
        let Some(v) = conn.xinput_xi_query_version(2, 2).ok().and_then(|c| c.reply().ok()) else { return false };
        if (v.major_version, v.minor_version) < (2, 1) {
            return false;
        }
        let mask = xinput::XIEventMask::RAW_KEY_PRESS | xinput::XIEventMask::RAW_KEY_RELEASE;
        // XIAllMasterDevices: the real keyboards, each key once.
        let selected = conn.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: 1, mask: vec![mask] }]).ok().and_then(|c| c.check().ok());
        if selected.is_none() || conn.flush().is_err() {
            return false;
        }
        std::thread::Builder::new()
            .name("escape-x".into())
            .spawn(move || {
                let mut down = false;
                while let Ok(event) = conn.wait_for_event() {
                    match event {
                        Event::XinputRawKeyPress(e) if e.detail as usize == ESCAPE => {
                            if !down && presses.send(()).is_err() {
                                return;
                            }
                            down = true;
                        }
                        Event::XinputRawKeyRelease(e) if e.detail as usize == ESCAPE => down = false,
                        _ => {}
                    }
                }
            })
            .is_ok()
    }

    impl EscapeKey {
        pub fn open() -> Option<EscapeKey> {
            x11rb::connect(None).ok().map(|(c, _)| EscapeKey(c))
        }
        pub fn down(&mut self) -> bool {
            let Ok(cookie) = self.0.query_keymap() else { return false };
            let Ok(reply) = cookie.reply() else { return false };
            let _ = self.0.flush();
            reply.keys[ESCAPE / 8] & (1 << (ESCAPE % 8)) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A press counts only while Pano acts, once each; a watcher that has stopped is forgotten;
    /// Panoram's own Escape never counts.
    #[test]
    fn presses_count_only_while_acting() {
        static ACTS: AtomicBool = AtomicBool::new(false);
        static FIRED: AtomicUsize = AtomicUsize::new(0);
        let running = Arc::new(AtomicBool::new(true));
        let r = running.clone();
        add(Watcher {
            live: Box::new(move || r.load(Ordering::SeqCst)),
            acting: Box::new(|| ACTS.load(Ordering::SeqCst)),
            on_escape: Box::new(|| {
                FIRED.fetch_add(1, Ordering::SeqCst);
            }),
        });
        SELF_ESCAPE_MS.store(0, Ordering::SeqCst);
        pressed();
        assert_eq!(FIRED.load(Ordering::SeqCst), 0, "Escape with no task is left alone");
        assert!(!acting_now());

        ACTS.store(true, Ordering::SeqCst);
        assert!(acting_now());
        pressed();
        assert_eq!(FIRED.load(Ordering::SeqCst), 1, "a press while acting counts once");

        note_self_escape();
        pressed();
        assert_eq!(FIRED.load(Ordering::SeqCst), 1, "Panoram's own Escape doesn't count");
        SELF_ESCAPE_MS.store(0, Ordering::SeqCst);

        running.store(false, Ordering::SeqCst);
        pressed();
        assert_eq!(FIRED.load(Ordering::SeqCst), 1, "turned off: no more");
        assert!(WATCHERS.lock().unwrap().is_empty(), "and forgotten");
    }
}

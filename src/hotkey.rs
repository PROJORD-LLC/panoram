//! Escape stops Pano while it's doing something on the computer (a task, or playing a game for
//! you); Panoram stays on. The rest of the time Escape is left to the program in front: it
//! turned Panoram off when it opened Minecraft's menu (owner, Dec 22, 2026). The key is only
//! watched, never taken: Escape still reaches whatever window you pressed it in. Escape presses
//! Panoram sends itself (the AI closing a menu) are ignored.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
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

/// Watches Escape while `running` is set and calls `on_escape` each time the user presses it
/// while Pano is acting (a request is being worked on). The key is read every 15 ms only while
/// Pano acts; the rest of the time the watcher sleeps until a task starts ([`task_started`]), so
/// an idle Panoram doesn't wake 66 times a second. An Escape already down when a task starts
/// doesn't count, as one already down when Panoram was turned on doesn't.
pub fn watch_escape(running: Arc<AtomicBool>, on_escape: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("escape".into())
        .spawn(move || {
            let Some(mut key) = imp::EscapeKey::open() else { return };
            watch(&running, on_escape, move || key.down(), || crate::actor::running_task().is_some());
        })
        .expect("spawn escape watcher");
}

/// The watcher's loop, on its own thread: `down` reads the key, `acting` says whether Pano acts.
fn watch(running: &AtomicBool, on_escape: impl Fn(), mut down: impl FnMut() -> bool, acting: impl Fn() -> bool) {
    let me = std::thread::current();
    if let Ok(mut w) = WATCHERS.lock() {
        w.push(me.clone());
    }
    // Escape already held when Panoram was turned on, or when a task starts, doesn't count.
    let mut was_down = true;
    while running.load(Ordering::Relaxed) {
        if !acting() {
            // Asleep until a task starts (or a second passes, to notice `running`).
            was_down = true;
            std::thread::park_timeout(IDLE_CHECK);
            continue;
        }
        let d = down();
        if d && !was_down && now_ms().saturating_sub(SELF_ESCAPE_MS.load(Ordering::Relaxed)) > SELF_GRACE_MS {
            on_escape();
        }
        was_down = d;
        std::thread::sleep(Duration::from_millis(15));
    }
    if let Ok(mut w) = WATCHERS.lock() {
        w.retain(|t| t.id() != me.id());
    }
}

/// How often a sleeping watcher checks whether Panoram was turned off.
const IDLE_CHECK: Duration = Duration::from_secs(1);

/// The watchers waiting for a task.
static WATCHERS: std::sync::Mutex<Vec<std::thread::Thread>> = std::sync::Mutex::new(Vec::new());

/// A task started (actor.rs): the Escape watchers start reading the key.
pub fn task_started() {
    if let Ok(w) = WATCHERS.lock() {
        w.iter().for_each(std::thread::Thread::unpark);
    }
}

/// Watches Escape while `active()` holds, and calls `on_escape` when the user presses it: a
/// timer's ring stops on Escape whatever is in front (chime.rs). Ends once `active()` is false.
pub fn watch_escape_while(active: fn() -> bool, on_escape: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("escape-ring".into()).spawn(move || {
        let Some(mut key) = imp::EscapeKey::open() else { return };
        let mut was_down = key.down();
        while active() {
            let down = key.down();
            if down && !was_down && now_ms().saturating_sub(SELF_ESCAPE_MS.load(Ordering::Relaxed)) > SELF_GRACE_MS {
                on_escape();
            }
            was_down = down;
            std::thread::sleep(Duration::from_millis(15));
        }
    });
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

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
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    }
    /// kCGEventSourceStateCombinedSessionState
    const COMBINED_SESSION: i32 = 0;
    /// kVK_Escape
    const ESCAPE: u16 = 0x35;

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
    use std::time::Instant;

    /// Asleep while Pano doesn't act (the key isn't read and presses don't count), awake within
    /// milliseconds of a task starting, and a press while acting counts once.
    #[test]
    fn reads_the_key_only_while_acting() {
        static DOWN: AtomicBool = AtomicBool::new(false);
        static ACTING: AtomicBool = AtomicBool::new(false);
        static READS: AtomicUsize = AtomicUsize::new(0);
        static FIRED: AtomicUsize = AtomicUsize::new(0);
        let running = Arc::new(AtomicBool::new(true));
        let r = running.clone();
        let t = std::thread::spawn(move || {
            watch(
                &r,
                || {
                    FIRED.fetch_add(1, Ordering::SeqCst);
                },
                || {
                    READS.fetch_add(1, Ordering::SeqCst);
                    DOWN.load(Ordering::SeqCst)
                },
                || ACTING.load(Ordering::SeqCst),
            )
        });
        let press = || {
            DOWN.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
            DOWN.store(false, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
        };
        std::thread::sleep(Duration::from_millis(100));
        press();
        assert_eq!(READS.load(Ordering::SeqCst), 0, "no reads while idle");
        assert_eq!(FIRED.load(Ordering::SeqCst), 0, "Escape with no task is left alone");

        ACTING.store(true, Ordering::SeqCst);
        let woke = Instant::now();
        task_started();
        while READS.load(Ordering::SeqCst) == 0 {
            assert!(woke.elapsed() < Duration::from_millis(100), "wakes when a task starts");
            std::thread::yield_now();
        }
        println!("awake {:?} after the task started", woke.elapsed());
        std::thread::sleep(Duration::from_millis(30));
        press();
        assert_eq!(FIRED.load(Ordering::SeqCst), 1, "a press while acting counts once");

        ACTING.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(50));
        let reads = READS.load(Ordering::SeqCst);
        press();
        assert_eq!(READS.load(Ordering::SeqCst), reads, "asleep again after the task");
        assert_eq!(FIRED.load(Ordering::SeqCst), 1);

        running.store(false, Ordering::SeqCst);
        task_started();
        t.join().unwrap();
    }
}

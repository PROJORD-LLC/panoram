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
/// while Pano is acting (a request is being worked on).
pub fn watch_escape(running: Arc<AtomicBool>, on_escape: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("escape".into())
        .spawn(move || {
            let Some(mut key) = imp::EscapeKey::open() else { return };
            // Escape already held when Panoram was turned on doesn't count.
            let mut was_down = key.down();
            while running.load(Ordering::Relaxed) {
                let down = key.down();
                let acting = crate::actor::running_task().is_some();
                if down && !was_down && acting && now_ms().saturating_sub(SELF_ESCAPE_MS.load(Ordering::Relaxed)) > SELF_GRACE_MS {
                    on_escape();
                }
                was_down = down;
                std::thread::sleep(Duration::from_millis(15));
            }
        })
        .expect("spawn escape watcher");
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

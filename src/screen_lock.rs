//! Whether this computer is locked (owner, Dec 24, 2026: "make it so panoram doesn't listen to
//! speaking when the device is locked"). Read once when first asked, then kept up to date by the
//! system's own lock and unlock notices on a thread of its own, so asking is free and nothing is
//! checked again and again. ears.rs drops what the microphone hears while it's locked.
//!
//! | | Read at start | Told of changes |
//! |---|---|---|
//! | Windows | the input desktop (the sign-in screen's while locked) | WM_WTSSESSION_CHANGE, to a message-only window (never shown) |
//! | macOS | the session's "screen is locked" flag | com.apple.screenIsLocked / screenIsUnlocked, distributed notifications |
//! | Linux | logind's LockedHint for this session | the session's PropertiesChanged signal |
//!
//! Where it can't be read, the computer counts as unlocked: Panoram listens as before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

static LOCKED: AtomicBool = AtomicBool::new(false);
static WATCH: Once = Once::new();
/// Told of every change (main.rs: the updater checks again).
static ON_CHANGE: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// Calls `f` each time the computer is locked or unlocked, and starts watching.
pub fn on_change(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_CHANGE.set(Box::new(f));
    locked();
}

/// Whether the computer is locked now.
pub fn locked() -> bool {
    WATCH.call_once(|| {
        let _ = std::thread::Builder::new().name("screen lock".into()).spawn(watch);
    });
    LOCKED.load(Ordering::Relaxed)
}

/// Notes a new state, logging a change.
fn set(now: bool) {
    if LOCKED.swap(now, Ordering::Relaxed) != now {
        crate::logs::append("event", if now { "computer locked: not listening" } else { "computer unlocked: listening" });
        if let Some(f) = ON_CHANGE.get() {
            f();
        }
    }
}

#[cfg(windows)]
fn watch() {
    use windows_sys::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
    use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop, SwitchDesktop, DESKTOP_SWITCHDESKTOP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, HWND_MESSAGE, MSG, WM_WTSSESSION_CHANGE, WNDCLASSW,
    };
    const WTS_SESSION_LOCK: usize = 0x7;
    const WTS_SESSION_UNLOCK: usize = 0x8;
    unsafe extern "system" fn proc(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, w: usize, l: isize) -> isize {
        if msg == WM_WTSSESSION_CHANGE {
            match w {
                WTS_SESSION_LOCK => set(true),
                WTS_SESSION_UNLOCK => set(false),
                _ => {}
            }
            return 0;
        }
        // SAFETY: the default handling for every other message.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }
    // SAFETY: plain Win32 calls on this thread; the window is message-only, so it's never shown,
    // and the desktop handle is closed before going on.
    unsafe {
        let desk = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        set(desk.is_null() || {
            let ours = SwitchDesktop(desk) != 0;
            CloseDesktop(desk);
            !ours
        });
        let name: Vec<u16> = "PanoramScreenLock\0".encode_utf16().collect();
        let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: name.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(0, name.as_ptr(), name.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
        if hwnd.is_null() || WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0 {
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(target_os = "macos")]
fn watch() {
    use std::ffi::{c_char, c_void};
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFBooleanGetValue(b: *const c_void) -> u8;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFRelease(cf: *const c_void);
        fn CFNotificationCenterGetDistributedCenter() -> *const c_void;
        fn CFNotificationCenterAddObserver(
            center: *const c_void,
            observer: *const c_void,
            callback: extern "C" fn(*const c_void, *mut c_void, *const c_void, *const c_void, *const c_void),
            name: *const c_void,
            object: *const c_void,
            behavior: isize,
        );
        fn CFRunLoopRun();
    }
    const UTF8: u32 = 0x0800_0100;
    const DELIVER_IMMEDIATELY: isize = 4;
    let cfstr = |s: &std::ffi::CStr| unsafe { CFStringCreateWithCString(std::ptr::null(), s.as_ptr(), UTF8) };
    extern "C" fn on_lock(_: *const c_void, _: *mut c_void, _: *const c_void, _: *const c_void, _: *const c_void) {
        set(true);
    }
    extern "C" fn on_unlock(_: *const c_void, _: *mut c_void, _: *const c_void, _: *const c_void, _: *const c_void) {
        set(false);
    }
    // SAFETY: Core Foundation's create/copy rule: what's created or copied here is released (the
    // notice names are kept for the observers, which live as long as Panoram); the value from the
    // dictionary is borrowed and only read while it's alive. The run loop delivers the notices to
    // this thread.
    unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if !dict.is_null() {
            let key = cfstr(c"CGSSessionScreenIsLocked");
            let v = if key.is_null() { std::ptr::null() } else { CFDictionaryGetValue(dict, key) };
            set(!v.is_null() && CFGetTypeID(v) == CFBooleanGetTypeID() && CFBooleanGetValue(v) != 0);
            if !key.is_null() {
                CFRelease(key);
            }
            CFRelease(dict);
        }
        let center = CFNotificationCenterGetDistributedCenter();
        if center.is_null() {
            return;
        }
        let observer = &LOCKED as *const AtomicBool as *const c_void;
        CFNotificationCenterAddObserver(center, observer, on_lock, cfstr(c"com.apple.screenIsLocked"), std::ptr::null(), DELIVER_IMMEDIATELY);
        CFNotificationCenterAddObserver(center, observer, on_unlock, cfstr(c"com.apple.screenIsUnlocked"), std::ptr::null(), DELIVER_IMMEDIATELY);
        CFRunLoopRun();
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn watch() {
    let session = || -> zbus::Result<zbus::blocking::Proxy<'static>> {
        let conn = zbus::blocking::Connection::system()?;
        let manager = zbus::blocking::Proxy::new(&conn, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?;
        let path: zbus::zvariant::OwnedObjectPath = manager.call("GetSessionByPID", &(std::process::id()))?;
        zbus::blocking::Proxy::new_owned(conn, "org.freedesktop.login1".to_owned(), path, "org.freedesktop.login1.Session".to_owned())
    };
    // No logind (or no session for this process): counted as unlocked, as before.
    let Ok(session) = session() else { return };
    if let Ok(now) = session.get_property::<bool>("LockedHint") {
        set(now);
    }
    for change in session.receive_property_changed::<bool>("LockedHint") {
        if let Ok(now) = change.get() {
            set(now);
        }
    }
}

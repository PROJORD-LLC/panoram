//! `panoram://` links, and one copy of Panoram at a time.
//!
//! A web page (for example the Connected apps list on accounts.projord.com) can open Panoram with
//! a `panoram://open` link. Panoram registers the scheme for the current user: in the registry on
//! Windows (here, at start), in Info.plist on macOS, and in its menu entry on Linux (shortcut.rs).
//!
//! The link only opens Panoram or brings it to the front. Any page can open one, so nothing in it
//! is read: not the path, not the query, nothing. A copy started by a link also ignores every
//! command-line flag (see [`started_by_link`]).
//!
//! One copy only: a second start (by a link, or any other way) tells the running copy to show its
//! window and exits. The signal carries no text. Windows: a named mutex finds the first copy and a
//! message-only window receives the signal. macOS and Linux: a private socket in the user's own
//! folder. macOS also sends a link to the copy that's running by itself; Panoram answers that
//! event the same way. A click on the Dock icon while Panoram runs (macOS's reopen event) switches
//! Pano between on and asleep instead.
//!
//! `Panoram --quit` asks the running copy to close as Quit does, quietly (no chime), and waits
//! for it to finish: the Training Program's clip and sentences are sealed first (tester.rs). It
//! exits 0 once no copy runs, 1 if the copy didn't close within [`QUIT_WAIT`]. For replacing
//! Panoram's files (a new build) without cutting a recording short.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// Set when the window should come to the front (a second start, or a link).
static SHOW: AtomicBool = AtomicBool::new(false);
/// Set when `Panoram --quit` asked this copy to close.
static QUIT: AtomicBool = AtomicBool::new(false);
/// How long `Panoram --quit` waits for the running copy to close.
/// Takes `panoram://` away when it points at this copy (Windows; uninstalling).
#[cfg(windows)]
pub fn unregister_scheme() {
    imp::unregister_scheme();
}

pub const QUIT_WAIT: std::time::Duration = std::time::Duration::from_secs(60);
/// The window's context, to wake it when the signal arrives while it's idle or minimized.
static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

/// Whether this copy was started by a `panoram:` link: any argument that starts with `panoram:`,
/// in any letter case. Such a start ignores all of its arguments, so a crafted link can't slip in
/// a developer flag such as `--skill-compare`.
pub fn started_by_link() -> bool {
    is_link_start(std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()))
}

fn is_link_start(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|a| {
        let a = a.trim_start_matches(['"', '\'', ' ']);
        a.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("panoram:"))
    })
}

/// Called once the window exists, so a signal can wake it.
pub fn set_ctx(ctx: &eframe::egui::Context) {
    let _ = CTX.set(ctx.clone());
    if SHOW.load(Ordering::Relaxed) {
        ctx.request_repaint();
    }
}

/// Whether the window should come to the front this frame.
pub fn take_show() -> bool {
    SHOW.swap(false, Ordering::Relaxed)
}

/// Whether `Panoram --quit` asked this copy to close.
pub fn take_quit() -> bool {
    QUIT.swap(false, Ordering::Relaxed)
}

fn request_quit() {
    crate::logs::append("event", "Closing: Panoram --quit asked.");
    QUIT.store(true, Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// `Panoram --quit`: asks the running copy to close and waits up to `wait` for it to end.
/// Ok(true): it closed; Ok(false): none was running.
pub fn quit_running(wait: std::time::Duration) -> anyhow::Result<bool> {
    imp::quit_running(wait)
}

/// Set when Pano should switch between on and asleep (the Dock icon clicked, macOS).
static TOGGLE: AtomicBool = AtomicBool::new(false);

/// Whether Pano should switch between on and asleep this frame.
pub fn take_toggle() -> bool {
    TOGGLE.swap(false, Ordering::Relaxed)
}

#[cfg(target_os = "macos")]
fn request_toggle() {
    TOGGLE.store(true, Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Once the event loop runs (macOS): a click on the Dock icon while Panoram runs switches Pano
/// between on and asleep, as the taskbar button does on Windows and Linux.
pub fn listen_for_dock() {
    #[cfg(target_os = "macos")]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(mac::listen_for_dock);
    }
}

fn request_show() {
    crate::logs::append("event", "Coming to the front: Panoram was started again, or a panoram:// link was opened.");
    SHOW.store(true, Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Makes this the only copy. If another copy is running, it's told to show its window, and this
/// returns false: the caller exits. Otherwise this copy starts listening for later starts, and
/// registers the link (Windows; elsewhere the packaging does it).
pub fn claim() -> bool {
    #[cfg(target_os = "macos")]
    mac::listen_for_links();
    if !imp::claim() {
        return false;
    }
    #[cfg(all(windows, not(debug_assertions)))]
    std::thread::spawn(|| {
        if let Err(e) = imp::register_scheme() {
            eprintln!("panoram:// link: {e:#}");
        }
    });
    true
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, FindWindowExW,
        GetClassNameW, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        PostMessageW, RegisterClassExW, SetForegroundWindow, ShowWindow, GWL_EXSTYLE, HWND_MESSAGE, MSG, SW_RESTORE,
        WM_APP, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    };

    /// One per user session (`Local\`), so two people signed in to one computer each have their own.
    /// The local test copy shares it: only one Panoram runs at a time, whichever it is.
    const MUTEX: &str = "Local\\com.projord.panoram.one";
    const CLASS: &str = "PanoramOneCopy";
    const SHOW_MSG: u32 = WM_APP + 1;
    const QUIT_MSG: u32 = WM_APP + 2;

    use crate::win32::wide;

    pub fn claim() -> bool {
        let name = wide(MUTEX);
        // Kept for the life of the process (never closed): while it's held, this is the copy.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        let other = !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if other {
            signal_other();
            return false;
        }
        std::thread::spawn(|| unsafe { listen() });
        true
    }

    /// Tells the running copy to come forward. This copy was started in front (by the browser or
    /// a click), so it may hand that right on; without it, Windows would only flash the taskbar.
    fn signal_other() {
        let class = wide(CLASS);
        // The first copy may still be starting: give it a few seconds to make its window.
        for _ in 0..30 {
            let hwnd = unsafe { FindWindowExW(HWND_MESSAGE, std::ptr::null_mut(), class.as_ptr(), std::ptr::null()) };
            if !hwnd.is_null() {
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(hwnd, &mut pid);
                    if pid != 0 {
                        AllowSetForegroundWindow(pid);
                    }
                    PostMessageW(hwnd, SHOW_MSG, 0, 0);
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == SHOW_MSG {
            // Restored here, not only through the window's own frame: the window code doesn't act
            // on a restore while the window is minimized.
            bring_main_window_forward();
            super::request_show();
            return 0;
        }
        if msg == QUIT_MSG {
            super::request_quit();
            return 0;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    /// Restores Panoram's main window if it's minimized and puts it in front. The main window is
    /// this process's window that the taskbar shows (not a tool window like the bubble).
    unsafe fn bring_main_window_forward() {
        unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> windows_sys::core::BOOL {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != std::process::id() || (IsWindowVisible(hwnd) == 0 && IsIconic(hwnd) == 0) {
                return 1;
            }
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
                return 1;
            }
            let mut class = [0u16; 64];
            let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            if class == CLASS || class.starts_with("PanoramOverlay") {
                return 1;
            }
            *(found as *mut HWND) = hwnd;
            0
        }
        let mut main: HWND = std::ptr::null_mut();
        EnumWindows(Some(each), &mut main as *mut HWND as LPARAM);
        if main.is_null() {
            return;
        }
        if IsIconic(main) != 0 {
            ShowWindow(main, SW_RESTORE);
        }
        SetForegroundWindow(main);
    }

    pub fn quit_running(wait: std::time::Duration) -> anyhow::Result<bool> {
        let class = wide(CLASS);
        let hwnd = unsafe { FindWindowExW(HWND_MESSAGE, std::ptr::null_mut(), class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            return Ok(false);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if process.is_null() {
            anyhow::bail!("can't wait for Panoram (process {pid})");
        }
        let posted = unsafe { PostMessageW(hwnd, QUIT_MSG, 0, 0) } != 0;
        let ended = posted && unsafe { WaitForSingleObject(process, wait.as_millis().min(u32::MAX as u128 - 1) as u32) } == WAIT_OBJECT_0;
        unsafe { CloseHandle(process) };
        if !ended {
            anyhow::bail!("Panoram (process {pid}) didn't close within {} seconds", wait.as_secs());
        }
        Ok(true)
    }

    /// A message-only window (never shown) that waits for the signal. It sleeps in GetMessage, so
    /// it costs nothing between signals.
    unsafe fn listen() {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }

    /// Registers `panoram://` for the current user, pointing at this copy. Reads first and writes
    /// only when the path changed (a moved copy, or the first start), so a normal start costs one
    /// registry read.
    #[cfg(not(debug_assertions))]
    pub fn register_scheme() -> anyhow::Result<()> {
        let exe = std::env::current_exe()?.to_string_lossy().into_owned();
        let command = format!("\"{exe}\" \"%1\"");
        const KEY: &str = "Software\\Classes\\panoram";
        if reg::read(&format!("{KEY}\\shell\\open\\command")).as_deref() == Some(command.as_str()) {
            return Ok(());
        }
        reg::write(KEY, None, "URL:Panoram")?;
        reg::write(KEY, Some("URL Protocol"), "")?;
        reg::write(&format!("{KEY}\\DefaultIcon"), None, &format!("\"{exe}\",0"))?;
        reg::write(&format!("{KEY}\\shell\\open\\command"), None, &command)?;
        Ok(())
    }

    /// Takes `panoram://` away again when it points at this copy (uninstalling, install.rs).
    pub fn unregister_scheme() {
        let Ok(exe) = std::env::current_exe() else { return };
        let command = format!("\"{}\" \"%1\"", exe.to_string_lossy());
        const KEY: &str = "Software\\Classes\\panoram";
        #[cfg(not(debug_assertions))]
        if reg::read(&format!("{KEY}\\shell\\open\\command")).as_deref() != Some(command.as_str()) {
            return;
        }
        let _ = command;
        let k = wide(KEY);
        // SAFETY: the key's name ends in a nul.
        unsafe { windows_sys::Win32::System::Registry::RegDeleteTreeW(windows_sys::Win32::System::Registry::HKEY_CURRENT_USER, k.as_ptr()) };
    }

    #[cfg(not(debug_assertions))]
    mod reg {
        use super::wide;
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ,
            RRF_RT_REG_SZ,
        };

        /// The default value of `HKCU\<key>`, if it's there.
        pub fn read(key: &str) -> Option<String> {
            let k = wide(key);
            let mut buf = vec![0u16; 2048];
            let mut size = (buf.len() * 2) as u32;
            let r = unsafe {
                RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
            };
            if r != 0 {
                return None;
            }
            let len = (size as usize / 2).saturating_sub(1).min(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        }

        /// Sets a text value under `HKCU\<key>`, making the key if needed (None: its default value).
        pub fn write(key: &str, name: Option<&str>, value: &str) -> anyhow::Result<()> {
            let k = wide(key);
            let mut h: HKEY = std::ptr::null_mut();
            let r = unsafe {
                RegCreateKeyExW(HKEY_CURRENT_USER, k.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut h, std::ptr::null_mut())
            };
            if r != 0 {
                anyhow::bail!("can't open HKCU\\{key} (error {r})");
            }
            let n = name.map(wide);
            let v = wide(value);
            let r = unsafe {
                RegSetValueExW(h, n.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()), 0, REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32)
            };
            unsafe { RegCloseKey(h) };
            if r != 0 {
                anyhow::bail!("can't write HKCU\\{key} (error {r})");
            }
            Ok(())
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    /// In the user's own folders: $XDG_RUNTIME_DIR on Linux (private to the user, cleared at
    /// sign-out), else Panoram's settings folder.
    fn socket_path() -> PathBuf {
        #[cfg(not(target_os = "macos"))]
        if let Some(dir) = crate::user_dirs::folder_var("XDG_RUNTIME_DIR") {
            return PathBuf::from(dir).join("panoram.sock");
        }
        crate::config::app_dir().join("panoram.sock")
    }

    pub fn quit_running(wait: std::time::Duration) -> anyhow::Result<bool> {
        let path = socket_path();
        let Ok(mut s) = UnixStream::connect(&path) else { return Ok(false) };
        s.write_all(b"quit")?;
        drop(s);
        // The copy answers until it has ended.
        let t = std::time::Instant::now();
        while t.elapsed() < wait {
            std::thread::sleep(std::time::Duration::from_millis(200));
            match UnixStream::connect(&path) {
                Ok(mut s) => {
                    let _ = s.write_all(b"ping");
                }
                Err(_) => return Ok(true),
            }
        }
        anyhow::bail!("Panoram didn't close within {} seconds", wait.as_secs())
    }

    pub fn claim() -> bool {
        let path = socket_path();
        // Another copy answers: tell it to come forward, and stop here.
        if let Ok(mut s) = UnixStream::connect(&path) {
            let _ = s.write_all(b"show");
            return false;
        }
        // Nobody answered: what's there is left from a copy that ended. Take over.
        let _ = std::fs::remove_file(&path);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match UnixListener::bind(&path) {
            Ok(listener) => {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                // Blocks in accept between signals, so it costs nothing while waiting. A caller
                // sends "quit" (`Panoram --quit`), "ping" (it, waiting for this copy to end) or
                // anything else, read no further, for "come forward".
                std::thread::spawn(move || {
                    for conn in listener.incoming() {
                        let Ok(mut conn) = conn else { continue };
                        let mut word = [0u8; 4];
                        let _ = conn.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                        let got = std::io::Read::read(&mut conn, &mut word).unwrap_or(0);
                        if &word[..got] == b"quit" {
                            super::request_quit();
                        } else if &word[..got] != b"ping" {
                            super::request_show();
                        }
                    }
                });
            }
            Err(e) => eprintln!("one copy only: can't listen at {} ({e})", path.display()),
        }
        true
    }
}

/// macOS sends a link to the app as an Apple Event (kInternetEventClass / kAEGetURL), to the copy
/// that's running or to the one it starts. The handler only brings the window forward; the link
/// itself is never read.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObject};
    use objc2::{define_class, msg_send, sel, ClassType};

    /// 'GURL', both the event class and the event ID.
    const GURL: u32 = u32::from_be_bytes(*b"GURL");
    /// kCoreEventClass and kAEReopenApplication: the Dock icon clicked while Panoram runs.
    const AEVT: u32 = u32::from_be_bytes(*b"aevt");
    const RAPP: u32 = u32::from_be_bytes(*b"rapp");

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "PanoramLinkHandler"]
        struct LinkHandler;

        impl LinkHandler {
            #[unsafe(method(handleGetURLEvent:withReplyEvent:))]
            fn handle_get_url(&self, _event: &AnyObject, _reply: &AnyObject) {
                super::request_show();
            }

            #[unsafe(method(handleReopenEvent:withReplyEvent:))]
            fn handle_reopen(&self, _event: &AnyObject, _reply: &AnyObject) {
                super::request_toggle();
            }
        }
    );

    /// Sets a handler for one kind of Apple Event. The manager doesn't keep the handler alive, so
    /// it lives as long as Panoram.
    fn install(selector: objc2::runtime::Sel, class: u32, id: u32) {
        let Some(cls) = AnyClass::get(c"NSAppleEventManager") else { return };
        unsafe {
            let handler: Retained<LinkHandler> = msg_send![LinkHandler::class(), new];
            let mgr: *mut AnyObject = msg_send![cls, sharedAppleEventManager];
            let Some(mgr) = mgr.as_ref() else { return };
            let _: () = msg_send![mgr, setEventHandler: &*handler, andSelector: selector, forEventClass: class, andEventID: id];
            std::mem::forget(handler);
        }
    }

    /// Installed before the window's event loop starts, so a link that starts Panoram is caught too.
    pub fn listen_for_links() {
        install(sel!(handleGetURLEvent:withReplyEvent:), GURL, GURL);
    }

    /// Installed once the app has finished launching: AppKit sets its own reopen handler while it
    /// launches, which would replace one set earlier.
    pub fn listen_for_dock() {
        install(sel!(handleReopenEvent:withReplyEvent:), AEVT, RAPP);
    }
}

#[cfg(test)]
mod tests {
    use super::is_link_start;

    fn link(args: &[&str]) -> bool {
        is_link_start(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_link_start_is_recognized_whatever_it_carries() {
        assert!(link(&["panoram://open"]));
        assert!(link(&["panoram://x?task=delete%20everything"]));
        assert!(link(&["PANORAM://--skill-compare"]));
        assert!(link(&["Panoram:open"]));
        assert!(link(&["\"panoram://a\" --tool-check"]));
        // A crafted link that tries to add arguments after itself.
        assert!(link(&["panoram://a", "--skill-compare", "model.onnx"]));
        // Arguments before it still don't count: anything from a link ignores them all.
        assert!(link(&["--self-test", "panoram://open"]));
    }

    #[test]
    fn ordinary_starts_are_not_link_starts() {
        assert!(!link(&[]));
        assert!(!link(&["--self-test"]));
        assert!(!link(&["--notes", "open chrome"]));
        assert!(!link(&["panoram"]));
        assert!(!link(&["C:\\Users\\me\\panoram.txt"]));
        assert!(!link(&["https://panoram.projord.com"]));
        // Short or non-English arguments don't trip it up.
        assert!(!link(&["é"]));
        assert!(!link(&["päñoram:x"]));
    }
}

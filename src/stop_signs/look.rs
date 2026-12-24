//! Reading the screen for stop signs, through each system's accessibility interface (the same
//! ones screen_guard/read.rs uses): the window in front and its page, the system's own warning
//! windows, and pressing a warning page's back button. Nothing here judges; stop_signs.rs does.
//!
//! | | Page and address bar | System windows | Told of changes |
//! |---|---|---|---|
//! | Windows | UI Automation (the page's text through its text pattern) | the windows' programs, and consent.exe running | window events (SetWinEventHook) |
//! | macOS | the accessibility interface | the windows' owners (SecurityAgent, CoreServicesUIAgent) | before each step |
//! | Linux | AT-SPI | the windows' programs (polkit agents) | before each step |

use super::{Scene, SysWindow};

/// How much of a page's text is read: about two screens of text. Warning and scam pages put
/// what matters (the heading, the phone number) at the top, and a limit keeps a long page cheap.
#[cfg_attr(not(windows), allow(dead_code))]
const TEXT_LIMIT: usize = 6000;
/// How many of a page's parts are looked at, at most, for the same reason.
#[cfg_attr(windows, allow(dead_code))]
const NODE_LIMIT: usize = 1500;

/// A short key for the window in front: when it's unchanged, the last look stands.
pub fn front_key() -> String {
    sys::front_key()
}

/// The window in front, with its page read when it's a browser.
pub fn front_scene() -> Option<Scene> {
    sys::front_scene()
}

/// Warning windows the system or an antivirus program is showing, and other candidates.
pub fn system_windows() -> Vec<SysWindow> {
    sys::system_windows()
}

/// Presses the button or link named `name` on the page in front, through accessibility (never the
/// mouse). Whether it did.
pub fn press(_scene: &Scene, name: &str) -> bool {
    sys::press(name)
}

/// Whether the control with the keyboard is a password box.
pub fn focus_is_password() -> bool {
    sys::focus_is_password()
}

/// Starts listening for changes on screen, where the system tells of them (once).
pub fn start() {
    #[cfg(windows)]
    sys::start();
}

/// Closes the browser tab in front with the browser's own keys: Escape leaves full screen (held
/// while the page keeps the screen, as Chrome asks when a page locks the keyboard), then Ctrl+W
/// (Cmd+W on a Mac) closes the tab. No program is ended.
pub fn close_tab() {
    if !crate::input_gate::allowed() {
        return;
    }
    use enigo::{Direction, Keyboard};
    let Ok(mut k) = enigo::Enigo::new(&crate::actor::enigo_settings()) else { return };
    crate::hotkey::note_self_escape();
    let _ = k.key(enigo::Key::Escape, Direction::Click);
    if crate::desktop::fullscreen_in_front() {
        // A page that locks the keyboard leaves full screen only when Escape is held; Chrome
        // asks for 2 seconds. Held until the window leaves full screen, at most 3 seconds.
        let _ = k.key(enigo::Key::Escape, Direction::Press);
        let start = std::time::Instant::now();
        while crate::desktop::fullscreen_in_front() && start.elapsed() < std::time::Duration::from_secs(3) {
            std::thread::sleep(std::time::Duration::from_millis(100));
            crate::hotkey::note_self_escape();
        }
        let _ = k.key(enigo::Key::Escape, Direction::Release);
    }
    crate::hotkey::note_self_escape();
    let modifier = if cfg!(target_os = "macos") { enigo::Key::Meta } else { enigo::Key::Control };
    let _ = k.key(modifier, Direction::Press);
    let _ = k.key(enigo::Key::Unicode('w'), Direction::Click);
    let _ = k.key(modifier, Direction::Release);
}

/// Opens the system's own antivirus: Windows Security's virus page; ClamTk on Linux.
pub fn open_antivirus() {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg("windowsdefender://threat").spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("clamtk").spawn();
}

/// Whether ClamTk (Linux's usual antivirus window) is installed.
pub fn has_clamtk() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    return std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("clamtk").is_file()));
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    false
}

/// Lowercase file stem: "C:\...\SmartScreen.exe" → "smartscreen".
#[cfg_attr(not(windows), allow(dead_code))]
fn stem(path: &str) -> String {
    std::path::Path::new(path.trim()).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(windows)]
mod sys {
    use super::super::{is_browser, Scene, SysWindow};
    use std::collections::HashMap;
    use std::sync::{Mutex, Once};
    use uiautomation::patterns::{UIInvokePattern, UITextPattern, UIValuePattern};
    use uiautomation::types::{ControlType, Handle, PropertyConditionFlags, TreeScope, UIProperty};
    use uiautomation::variants::Variant;
    use uiautomation::{UIAutomation, UIElement};
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_SYSTEM_DESKTOPSWITCH,
        EVENT_SYSTEM_FOREGROUND, GA_ROOT, MSG, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    };

    thread_local! {
        static UIA: Option<UIAutomation> = UIAutomation::new().or_else(|_| UIAutomation::new_direct()).ok();
    }

    fn uia<R>(f: impl FnOnce(&UIAutomation) -> Option<R>) -> Option<R> {
        UIA.with(|u| u.as_ref().and_then(f))
    }

    /// Program names by process, kept while the process lives (a process's id is reused only
    /// after it ends, and then its windows are gone).
    static NAMES: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);

    fn app_of(pid: u32) -> String {
        let mut g = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        let map = g.get_or_insert_with(HashMap::new);
        if map.len() > 512 {
            map.clear();
        }
        map.entry(pid).or_insert_with(|| super::stem(&crate::media::process_name(pid))).clone()
    }

    fn title(h: HWND) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn class(h: HWND) -> String {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn pid_of(h: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        pid
    }

    pub fn front_key() -> String {
        let h = unsafe { GetForegroundWindow() };
        format!("{}|{}", h as isize, title(h))
    }

    fn cond_type(u: &UIAutomation, t: ControlType) -> Option<uiautomation::core::UICondition> {
        u.create_property_condition(UIProperty::ControlType, Variant::from(t as i32), None).ok()
    }

    fn page(u: &UIAutomation, root: &UIElement) -> Option<UIElement> {
        root.find_first(TreeScope::Descendants, &cond_type(u, ControlType::Document)?).ok()
    }

    pub fn front_scene() -> Option<Scene> {
        let h = unsafe { GetForegroundWindow() };
        if h.is_null() {
            return None;
        }
        let pid = pid_of(h);
        if pid == std::process::id() {
            return None;
        }
        let mut s = Scene { app: app_of(pid), title: title(h), ..Default::default() };
        if !is_browser(&s.app) {
            return Some(s);
        }
        s.fullscreen = crate::desktop::fullscreen_in_front();
        uia(|u| {
            let root = u.element_from_handle(Handle::from(h as isize)).ok()?;
            // The address bar: Chromium's "Address and search bar", Firefox's urlbar-input.
            let named = u.create_property_condition(UIProperty::Name, Variant::from("address"), Some(PropertyConditionFlags::All)).ok()?;
            let firefox = u.create_property_condition(UIProperty::AutomationId, Variant::from("urlbar-input"), None).ok()?;
            let bar = u.create_and_condition(cond_type(u, ControlType::Edit)?, u.create_or_condition(named, firefox).ok()?).ok()?;
            s.address = root.find_first(TreeScope::Descendants, &bar).ok().and_then(|e| e.get_pattern::<UIValuePattern>().ok()?.get_value().ok());
            let doc = page(u, &root)?;
            s.text = doc
                .get_pattern::<UITextPattern>()
                .ok()
                .and_then(|p| p.get_document_range().ok()?.get_text(super::TEXT_LIMIT as i32).ok())
                .unwrap_or_else(|| {
                    // No text pattern: the names of the page's text parts.
                    let Some(c) = cond_type(u, ControlType::Text) else { return String::new() };
                    doc.find_all(TreeScope::Descendants, &c).unwrap_or_default().iter().take(300).filter_map(|e| e.get_name().ok()).collect::<Vec<_>>().join("\n")
                });
            let pressable = u.create_or_condition(cond_type(u, ControlType::Button)?, cond_type(u, ControlType::Hyperlink)?).ok()?;
            s.buttons = doc.find_all(TreeScope::Descendants, &pressable).unwrap_or_default().iter().take(300).filter_map(|e| e.get_name().ok()).filter(|n| !n.trim().is_empty()).collect();
            let password = u.create_property_condition(UIProperty::IsPassword, Variant::from(true), None).ok()?;
            s.password = doc.find_first(TreeScope::Descendants, &password).is_ok();
            Some(())
        });
        Some(s)
    }

    pub fn press(name: &str) -> bool {
        if !crate::input_gate::allowed() {
            return false;
        }
        let h = unsafe { GetForegroundWindow() };
        uia(|u| {
            let root = u.element_from_handle(Handle::from(h as isize)).ok()?;
            let doc = page(u, &root)?;
            let named = u.create_property_condition(UIProperty::Name, Variant::from(name), None).ok()?;
            let pressable = u.create_or_condition(cond_type(u, ControlType::Button)?, cond_type(u, ControlType::Hyperlink)?).ok()?;
            let e = doc.find_first(TreeScope::Descendants, &u.create_and_condition(named, pressable).ok()?).ok()?;
            e.get_pattern::<UIInvokePattern>().ok()?.invoke().ok()
        })
        .is_some()
    }

    pub fn focus_is_password() -> bool {
        uia(|u| u.get_focused_element().ok()?.is_password().ok()).unwrap_or(false)
    }

    /// Whether the administrator prompt's program is running (it shows on the secure desktop,
    /// where no window of it can be seen from here).
    fn consent_running() -> bool {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return false;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut found = false;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case("consent.exe") {
                    found = true;
                    break;
                }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
            found
        }
    }

    /// The words in a window (its text parts and buttons), for an alert's words.
    fn words_of(h: HWND) -> String {
        uia(|u| {
            let root = u.element_from_handle(Handle::from(h as isize)).ok()?;
            let all = u.create_true_condition().ok()?;
            let parts = root.find_all(TreeScope::Descendants, &all).ok()?;
            Some(parts.iter().take(200).filter_map(|e| e.get_name().ok()).filter(|n| !n.trim().is_empty()).collect::<Vec<_>>().join("\n"))
        })
        .unwrap_or_default()
    }

    pub fn system_windows() -> Vec<SysWindow> {
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
            if IsWindowVisible(h) != 0 {
                (*(l as *mut Vec<isize>)).push(h as isize);
            }
            1
        }
        let mut all: Vec<isize> = vec![];
        unsafe { EnumWindows(Some(each), &mut all as *mut Vec<isize> as LPARAM) };
        let me = std::process::id();
        let mut out = vec![];
        for h in all {
            let h = h as HWND;
            let pid = pid_of(h);
            if pid == me {
                continue;
            }
            let (t, c) = (title(h), class(h));
            let app = app_of(pid);
            let candidate = matches!(app.as_str(), "consent" | "smartscreen" | "sechealthui" | "securityhealthhost" | "securityhealthsystray")
                || super::super::ANTIVIRUS.contains(&app.as_str())
                || (app == "shellexperiencehost" && t.to_lowercase().contains("notification"))
                || (c == "#32770" && t.to_lowercase().contains("security warning"));
            if !candidate {
                continue;
            }
            let text = if matches!(app.as_str(), "consent" | "smartscreen") || c == "#32770" { String::new() } else { words_of(h) };
            out.push(SysWindow { app, title: t, class: c, text });
        }
        if !out.iter().any(|w| w.app == "consent") && consent_running() {
            out.push(SysWindow { app: "consent".into(), title: "User Account Control".into(), ..Default::default() });
        }
        out
    }

    // Told of changes: a window shown, the window in front changing or retitled (a page
    // loading), and the switch to the secure desktop (an administrator prompt).

    static START: Once = Once::new();
    static WAKE: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

    unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
        if event != EVENT_SYSTEM_DESKTOPSWITCH {
            if id_object != OBJID_WINDOW || id_child != 0 || hwnd.is_null() || GetAncestor(hwnd, GA_ROOT) != hwnd {
                return;
            }
            // A title change matters only on the window in front (a page loading there).
            if event == EVENT_OBJECT_NAMECHANGE && hwnd != GetForegroundWindow() {
                return;
            }
        }
        if !crate::screen_guard::acting() {
            return;
        }
        if let Some(tx) = WAKE.lock().ok().and_then(|w| w.clone()) {
            let _ = tx.send(());
        }
    }

    pub fn start() {
        START.call_once(|| {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            if let Ok(mut w) = WAKE.lock() {
                *w = Some(tx);
            }
            // Looks happen here, away from the hook's thread (which must answer at once).
            let _ = std::thread::Builder::new().name("stop-signs".into()).spawn(move || {
                while rx.recv().is_ok() {
                    while rx.try_recv().is_ok() {}
                    super::super::changed();
                }
            });
            let _ = std::thread::Builder::new().name("stop-sign-events".into()).spawn(|| unsafe {
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                let mut any = false;
                for (a, b) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH), (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW), (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE)] {
                    any |= !SetWinEventHook(a, b, std::ptr::null_mut(), Some(on_event), 0, 0, flags).is_null();
                }
                if !any {
                    crate::logs::append("agent", "stop signs: can't watch windows; looking before each step only");
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&msg);
                }
            });
        });
    }
}

// ───────────────────────────── macOS ─────────────────────────────

#[cfg(target_os = "macos")]
mod sys {
    use super::super::{is_browser, Scene, SysWindow};
    use crate::screen_guard::read::mac::{attr, cfstr, string, system, text, Cf};
    use std::collections::VecDeque;
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
        fn AXUIElementPerformAction(element: CFTypeRef, action: CFTypeRef) -> i32;
        fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFArrayGetCount(array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
        fn CFArrayGetTypeID() -> usize;
        fn CFGetTypeID(v: CFTypeRef) -> usize;
        fn CFRetain(v: CFTypeRef) -> CFTypeRef;
    }

    /// A CFArray's items, each retained.
    fn items(a: &Cf) -> Vec<Cf> {
        unsafe {
            if CFGetTypeID(a.0) != CFArrayGetTypeID() {
                return vec![];
            }
            (0..CFArrayGetCount(a.0)).map(|i| CFArrayGetValueAtIndex(a.0, i)).filter(|v| !v.is_null()).map(|v| Cf(CFRetain(v))).collect()
        }
    }

    fn children(n: &Cf) -> Vec<Cf> {
        attr(n, "AXChildren").map(|k| items(&k)).unwrap_or_default()
    }

    /// The app in front and its focused window.
    fn front() -> Option<(String, Cf)> {
        let app = attr(&system(), "AXFocusedApplication")?;
        let name = text(&app, "AXTitle");
        let win = attr(&app, "AXFocusedWindow")?;
        Some((name, win))
    }

    pub fn front_key() -> String {
        front().map(|(a, w)| format!("{a}|{}", text(&w, "AXTitle"))).unwrap_or_default()
    }

    /// The page (AXWebArea) in a window: breadth first through the browser's own controls.
    fn web_area(win: &Cf) -> Option<Cf> {
        let mut queue = VecDeque::from(children(win));
        let mut seen = 0;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > 400 {
                break;
            }
            if text(&n, "AXRole") == "AXWebArea" {
                return Some(n);
            }
            queue.extend(children(&n));
        }
        None
    }

    fn label(n: &Cf) -> String {
        let t = text(n, "AXTitle");
        if t.trim().is_empty() {
            text(n, "AXDescription")
        } else {
            t
        }
    }

    pub fn front_scene() -> Option<Scene> {
        let (app, win) = front()?;
        let mut s = Scene { app: app.to_lowercase(), title: text(&win, "AXTitle"), ..Default::default() };
        if !is_browser(&s.app) {
            return Some(s);
        }
        s.fullscreen = crate::desktop::fullscreen_in_front();
        // The address bar: a text field outside the page that holds a web address.
        let mut queue = VecDeque::from(children(&win));
        let mut seen = 0;
        let mut area = None;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > 400 {
                break;
            }
            let role = text(&n, "AXRole");
            if role == "AXWebArea" {
                area = Some(n);
                continue;
            }
            if role == "AXTextField" && s.address.is_none() {
                let v = attr(&n, "AXValue").and_then(|v| string(&v)).unwrap_or_default();
                if super::super::domain::host_of(&v).is_some() {
                    s.address = Some(v);
                }
            }
            queue.extend(children(&n));
        }
        let area = area?;
        let mut lines: Vec<String> = vec![];
        let mut size = 0;
        let mut queue = VecDeque::from([area]);
        let mut seen = 0;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > super::NODE_LIMIT {
                break;
            }
            let role = text(&n, "AXRole");
            match role.as_str() {
                "AXStaticText" | "AXHeading" => {
                    let v = if role == "AXStaticText" { attr(&n, "AXValue").and_then(|v| string(&v)).unwrap_or_default() } else { label(&n) };
                    if !v.trim().is_empty() && size < super::TEXT_LIMIT {
                        size += v.len();
                        lines.push(v);
                    }
                }
                "AXButton" | "AXLink" => {
                    let l = label(&n);
                    if !l.trim().is_empty() {
                        s.buttons.push(l);
                    }
                }
                "AXTextField" if text(&n, "AXSubrole") == "AXSecureTextField" => s.password = true,
                _ => {}
            }
            queue.extend(children(&n));
        }
        s.text = lines.join("\n");
        Some(s)
    }

    pub fn press(name: &str) -> bool {
        if !crate::input_gate::allowed() {
            return false;
        }
        let Some((_, win)) = front() else { return false };
        let Some(area) = web_area(&win) else { return false };
        let mut queue = VecDeque::from([area]);
        let mut seen = 0;
        let press = cfstr("AXPress");
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > super::NODE_LIMIT {
                break;
            }
            if matches!(text(&n, "AXRole").as_str(), "AXButton" | "AXLink") && label(&n).trim() == name.trim() {
                return unsafe { AXUIElementPerformAction(n.0, press.0) } == 0;
            }
            queue.extend(children(&n));
        }
        false
    }

    pub fn focus_is_password() -> bool {
        attr(&system(), "AXFocusedUIElement").is_some_and(|e| text(&e, "AXSubrole") == "AXSecureTextField")
    }

    /// The words in an app's windows.
    fn words_of(pid: i32) -> String {
        let app = Cf(unsafe { AXUIElementCreateApplication(pid) });
        if app.0.is_null() {
            return String::new();
        }
        unsafe { AXUIElementSetMessagingTimeout(app.0, 0.5) };
        let mut lines = vec![];
        let mut queue: VecDeque<Cf> = attr(&app, "AXWindows").map(|w| items(&w)).unwrap_or_default().into();
        let mut seen = 0;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > 300 {
                break;
            }
            for a in ["AXValue", "AXTitle", "AXDescription"] {
                if let Some(v) = attr(&n, a).and_then(|v| string(&v)) {
                    if !v.trim().is_empty() {
                        lines.push(v);
                    }
                }
            }
            queue.extend(children(&n));
        }
        lines.join("\n")
    }

    pub fn system_windows() -> Vec<SysWindow> {
        let Ok(all) = xcap::Window::all() else { return vec![] };
        let mut out: Vec<SysWindow> = vec![];
        for w in all {
            let app = w.app_name().unwrap_or_default().to_lowercase();
            if !matches!(app.as_str(), "securityagent" | "coreservicesuiagent") || w.is_minimized().unwrap_or(false) {
                continue;
            }
            if out.iter().any(|o| o.app == app) {
                continue;
            }
            let text = if app == "coreservicesuiagent" { w.pid().map(|p| words_of(p as i32)).unwrap_or_default() } else { String::new() };
            out.push(SysWindow { app, title: w.title().unwrap_or_default(), class: String::new(), text });
        }
        out
    }
}

// ───────────────────────────── Linux ─────────────────────────────

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use super::super::{is_browser, Scene, SysWindow};
    use std::collections::{HashMap, VecDeque};
    use zbus::blocking::Connection;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    type Node = (String, OwnedObjectPath);
    const ROOT: &str = "/org/a11y/atspi/accessible/root";
    const NULL: &str = "/org/a11y/atspi/null";
    // AT-SPI roles and states.
    const PASSWORD_TEXT: u32 = 40;
    const ENTRY: u32 = 79;
    const PUSH_BUTTON: u32 = 43;
    const LINK: u32 = 88;
    const HEADING: u32 = 83;
    const PARAGRAPH: u32 = 73;
    const STATIC: u32 = 116;
    const LABEL: u32 = 29;
    const SECTION: u32 = 85;
    const DOCUMENT_FRAME: u32 = 82;
    const DOCUMENT_WEB: u32 = 95;
    const ACTIVE: u32 = 1;
    const FOCUSED: u64 = 1 << 12;

    fn bus() -> Option<&'static Connection> {
        crate::screen_guard::read::atspi_bus()
    }

    fn call<B, R>(bus: &Connection, n: &Node, iface: &str, method: &str, body: &B) -> Option<R>
    where
        B: serde::Serialize + zbus::zvariant::Type,
        R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        let reply = bus.call_method(Some(n.0.as_str()), n.1.as_str(), Some(iface), method, body).ok()?;
        reply.body().deserialize::<R>().ok()
    }

    fn name(bus: &Connection, n: &Node) -> String {
        call::<_, OwnedValue>(bus, n, "org.freedesktop.DBus.Properties", "Get", &("org.a11y.atspi.Accessible", "Name"))
            .and_then(|v| String::try_from(v).ok())
            .unwrap_or_default()
    }

    fn children(bus: &Connection, n: &Node) -> Vec<Node> {
        let kids: Vec<Node> = call(bus, n, "org.a11y.atspi.Accessible", "GetChildren", &()).unwrap_or_default();
        kids.into_iter().filter(|(b, p)| !b.is_empty() && p.as_str() != NULL).take(300).collect()
    }

    fn role(bus: &Connection, n: &Node) -> u32 {
        call(bus, n, "org.a11y.atspi.Accessible", "GetRole", &()).unwrap_or(0)
    }

    fn states(bus: &Connection, n: &Node) -> u64 {
        let s: Vec<u32> = call(bus, n, "org.a11y.atspi.Accessible", "GetState", &()).unwrap_or_default();
        s.first().copied().unwrap_or(0) as u64 | (s.get(1).copied().unwrap_or(0) as u64) << 32
    }

    fn text_of(bus: &Connection, n: &Node) -> String {
        call::<_, String>(bus, n, "org.a11y.atspi.Text", "GetText", &(0i32, -1i32)).unwrap_or_default()
    }

    /// The active window and its program's name.
    fn active() -> Option<(String, Node)> {
        let bus = bus()?;
        let root: Node = ("org.a11y.atspi.Registry".into(), OwnedObjectPath::try_from(ROOT).ok()?);
        for app in children(bus, &root).into_iter().take(200) {
            if let Some(w) = children(bus, &app).into_iter().take(50).find(|w| states(bus, w) & (1 << ACTIVE) != 0) {
                return Some((name(bus, &app), w));
            }
        }
        None
    }

    pub fn front_key() -> String {
        crate::desktop::front_window()
    }

    pub fn front_scene() -> Option<Scene> {
        let bus = bus()?;
        let (app, win) = active()?;
        let mut s = Scene { app: app.to_lowercase(), title: name(bus, &win), ..Default::default() };
        if !is_browser(&s.app) {
            return Some(s);
        }
        s.fullscreen = crate::desktop::fullscreen_in_front();
        let mut lines: Vec<String> = vec![];
        let mut size = 0;
        // (node, inside the page)
        let mut queue = VecDeque::from([(win, false)]);
        let mut seen = 0;
        while let Some((n, in_page)) = queue.pop_front() {
            seen += 1;
            if seen > super::NODE_LIMIT {
                break;
            }
            let r = role(bus, &n);
            let in_page = in_page || r == DOCUMENT_WEB || r == DOCUMENT_FRAME;
            match r {
                PASSWORD_TEXT if in_page => s.password = true,
                ENTRY if !in_page && s.address.is_none() => {
                    let v = text_of(bus, &n);
                    if super::super::domain::host_of(&v).is_some() {
                        s.address = Some(v);
                    }
                }
                PUSH_BUTTON | LINK if in_page => {
                    let l = name(bus, &n);
                    if !l.trim().is_empty() {
                        s.buttons.push(l);
                    }
                }
                HEADING | PARAGRAPH | STATIC | LABEL | SECTION if in_page && size < super::TEXT_LIMIT => {
                    let mut t = name(bus, &n);
                    if t.trim().is_empty() {
                        t = text_of(bus, &n).replace('\u{fffc}', "");
                    }
                    if !t.trim().is_empty() {
                        size += t.len();
                        lines.push(t);
                    }
                }
                _ => {}
            }
            queue.extend(children(bus, &n).into_iter().map(|c| (c, in_page)));
        }
        s.text = lines.join("\n");
        Some(s)
    }

    pub fn press(label: &str) -> bool {
        if !crate::input_gate::allowed() {
            return false;
        }
        let Some(bus) = bus() else { return false };
        let Some((_, win)) = active() else { return false };
        let mut queue = VecDeque::from([win]);
        let mut seen = 0;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > super::NODE_LIMIT {
                break;
            }
            if matches!(role(bus, &n), PUSH_BUTTON | LINK) && name(bus, &n).trim() == label.trim() {
                return call::<_, bool>(bus, &n, "org.a11y.atspi.Action", "DoAction", &(0i32,)) == Some(true);
            }
            queue.extend(children(bus, &n));
        }
        false
    }

    pub fn focus_is_password() -> bool {
        let Some(bus) = bus() else { return false };
        let Some((_, win)) = active() else { return false };
        // Collection.GetMatches: the first control in the window with the Focused state.
        let rule = (
            vec![(FOCUSED & 0xffff_ffff) as i32, (FOCUSED >> 32) as i32],
            1i32,
            HashMap::<String, String>::new(),
            0i32,
            Vec::<i32>::new(),
            0i32,
            Vec::<String>::new(),
            0i32,
            false,
        );
        let found: Vec<Node> = call(bus, &win, "org.a11y.atspi.Collection", "GetMatches", &(rule, 1u32, 1i32, true)).unwrap_or_default();
        found.first().is_some_and(|f| role(bus, f) == PASSWORD_TEXT)
    }

    pub fn system_windows() -> Vec<SysWindow> {
        let Ok(all) = xcap::Window::all() else { return vec![] };
        let mut out = vec![];
        for w in all {
            if w.is_minimized().unwrap_or(false) {
                continue;
            }
            let app = std::path::Path::new(w.app_name().unwrap_or_default().trim()).file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            let title = w.title().unwrap_or_default();
            let t = title.to_lowercase();
            let candidate = super::super::POLKIT.contains(&app.as_str()) || app == "clamtk" || t.starts_with("authenticat") || t == "authorization required";
            if candidate {
                out.push(SysWindow { app, title, class: String::new(), text: String::new() });
            }
        }
        out
    }
}

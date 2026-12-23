//! Windows: the window in front from GetForegroundWindow, pictures from DXGI desktop duplication
//! (recorder.rs Grabber), keys and mouse from Raw Input (recorder.rs RawInput), and password
//! fields and private windows from UI Automation.

use super::{Rect, Wid};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_MENU};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Windows sign-in, lock and security prompts.
pub const SECURITY: &[&str] = &["consent", "credentialuibroker", "logonui", "lockapp", "securityhealthhost", "userprofilemanager"];
pub const SECURITY_PROMPT: &str = "a Windows sign-in or security prompt is in front";
/// The keys that pause and resume recording, as said in the status.
pub const PAUSE_KEYS: &str = "Ctrl+Alt+P";

fn hwnd(w: Wid) -> HWND {
    w as HWND
}

/// The recording thread works in real pixels on every monitor, whatever its scaling.
pub fn dpi_aware() {
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Recording the screen needs nothing Windows doesn't already allow.
pub fn screen_why_not() -> Option<String> {
    None
}

/// No permissions to ask for on Windows.
pub fn ask_permissions() -> Option<String> {
    None
}

pub fn front() -> Wid {
    unsafe { GetForegroundWindow() as Wid }
}

pub fn pid(w: Wid) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(w), &mut pid) };
    pid
}

pub fn title(w: Wid) -> String {
    crate::recorder::title(hwnd(w))
}

pub fn exe_path(w: Wid) -> Option<PathBuf> {
    crate::recorder::exe_path(hwnd(w))
}

pub fn app_name(exe: Option<&Path>, title: &str) -> String {
    crate::recorder::app_name(exe, title)
}

pub fn client_rect(w: Wid) -> Option<Rect> {
    crate::recorder::client_rect(hwnd(w))
}

pub fn cursor_in(rect: Rect) -> Option<[f64; 2]> {
    crate::recorder::cursor_in(rect)
}

/// The visible windows with a title, front to back.
pub fn visible() -> Vec<Wid> {
    use windows_sys::Win32::Foundation::LPARAM;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
        let out = &mut *(l as *mut Vec<isize>);
        if IsWindowVisible(h) != 0 && !crate::recorder::title(h).is_empty() {
            out.push(h as isize);
        }
        1
    }
    let mut hwnds: Vec<isize> = vec![];
    unsafe { EnumWindows(Some(each), &mut hwnds as *mut _ as LPARAM) };
    hwnds
}

/// The keyboard and mouse, from Raw Input, for as long as it's held.
pub struct Input(#[allow(dead_code)] crate::recorder::RawInput);

impl Input {
    pub fn start() -> anyhow::Result<Input> {
        crate::recorder::RawInput::start().map(Input)
    }
}

fn down(vk: u16) -> bool {
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

/// Ctrl+Alt+P is held, asked of the keyboard itself.
pub fn pause_keys(_inputs: &crate::recorder::Inputs) -> bool {
    down(VK_CONTROL) && down(VK_MENU) && down(b'P' as u16)
}

/// Chromium browsers don't say "incognito" in the title; their toolbar does.
pub(in crate::tester) fn chromium_private(uia: &uiautomation::UIAutomation, hwnd: isize, stem: &str) -> bool {
    let word = match stem {
        "chrome" | "vivaldi" | "chromium" => "Incognito",
        "brave" | "opera" | "opera_gx" => "Private",
        _ => return false,
    };
    let Ok(window) = uia.element_from_handle(uiautomation::types::Handle::from(hwnd)) else { return true };
    uia.create_matcher().from(window).depth(12).timeout(0).contains_name(word).find_first().is_ok()
}

/// The field with the keyboard is a password field, as UI Automation says (browsers, modern apps).
pub(in crate::tester) fn password_focused(uia: &uiautomation::UIAutomation) -> bool {
    uia.get_focused_element().and_then(|e| e.is_password()).unwrap_or(false)
}

// Asking UI Automation waits for the program in front to answer, which a game does about
// once per frame it draws: up to 200 ms a picture while it loads. So the recorder asks again
// only when Windows says the keyboard moved (FOCUS_MOVES counts that). A slower check on its
// own thread (POLLED_PASSWORD) backs it up: it can only add a password field, never remove one.
static FOCUS_MOVES: AtomicU64 = AtomicU64::new(0);
static FOCUS_WATCHED: AtomicBool = AtomicBool::new(false);
static POLLED_PASSWORD: AtomicBool = AtomicBool::new(false);
/// How often the backup check looks at the field with the keyboard.
const POLL_EVERY: Duration = Duration::from_millis(250);

unsafe extern "system" fn on_focus(_: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    FOCUS_MOVES.fetch_add(1, Ordering::SeqCst);
}

/// Starts counting focus moves and the backup check, once.
pub(in crate::tester) fn watch_focus() {
    if FOCUS_WATCHED.swap(true, Ordering::SeqCst) {
        return;
    }
    let hooked = std::thread::Builder::new().name("tester-focus".into()).spawn(|| unsafe {
        use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, EVENT_OBJECT_FOCUS, EVENT_SYSTEM_FOREGROUND, MSG, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        };
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let a = SetWinEventHook(EVENT_OBJECT_FOCUS, EVENT_OBJECT_FOCUS, std::ptr::null_mut(), Some(on_focus), 0, 0, flags);
        let b = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(on_focus), 0, 0, flags);
        if a.is_null() || b.is_null() {
            // Without the hooks the recorder asks UI Automation for every picture, as before.
            FOCUS_WATCHED.store(false, Ordering::SeqCst);
            return;
        }
        // The hooks are delivered while this thread handles its messages.
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    });
    if hooked.is_err() {
        FOCUS_WATCHED.store(false, Ordering::SeqCst);
        return;
    }
    let _ = std::thread::Builder::new().name("tester-password-poll".into()).spawn(|| {
        let Ok(uia) = uiautomation::UIAutomation::new() else { return };
        loop {
            if super::super::SHUTDOWN.load(Ordering::Relaxed) {
                return;
            }
            POLLED_PASSWORD.store(super::super::active() && password_focused(&uia), Ordering::SeqCst);
            std::thread::sleep(POLL_EVERY);
        }
    });
}

/// The same for classic Windows text boxes, which UI Automation doesn't always flag: the
/// focused box hides what's typed in it.
pub(in crate::tester) fn classic_password_focused(hwnd: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetGUIThreadInfo, GetWindowLongW, SendMessageTimeoutW, GUITHREADINFO, GWL_STYLE, SMTO_ABORTIFHUNG,
    };
    const ES_PASSWORD: u32 = 0x20;
    const EM_GETPASSWORDCHAR: u32 = 0xD2;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) };
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    if unsafe { GetGUIThreadInfo(thread, &mut info) } == 0 || info.hwndFocus.is_null() {
        return false;
    }
    let focus = info.hwndFocus;
    let mut class = [0u16; 128];
    let n = unsafe { GetClassNameW(focus, class.as_mut_ptr(), class.len() as i32) };
    if !String::from_utf16_lossy(&class[..n.max(0) as usize]).to_lowercase().contains("edit") {
        return false;
    }
    if unsafe { GetWindowLongW(focus, GWL_STYLE) } as u32 & ES_PASSWORD != 0 {
        return true;
    }
    let mut hidden: usize = 0;
    let ok = unsafe { SendMessageTimeoutW(focus, EM_GETPASSWORDCHAR, 0, 0, SMTO_ABORTIFHUNG, 50, &mut hidden) };
    ok != 0 && hidden != 0
}

/// Password fields and private windows, through UI Automation.
pub struct Guard {
    uia: Option<uiautomation::UIAutomation>,
    /// What UI Automation last said about the field with the keyboard: (focus moves counted
    /// before asking, the window then in front, password field).
    asked: Option<(u64, isize, bool)>,
}

impl Guard {
    pub fn new() -> Guard {
        Guard { uia: uiautomation::UIAutomation::new().ok(), asked: None }
    }

    /// Starts what tells it of changes (once).
    pub fn start(&self) {
        watch_focus();
    }

    /// Whether the field with the keyboard in window `w` is a password field (None: not known
    /// yet, which the recorder treats as one). Asks UI Automation only when the keyboard moved
    /// since it last did (or for every picture without the hooks).
    pub fn password(&mut self, w: Wid, _pid: u32) -> Option<bool> {
        if classic_password_focused(hwnd(w)) {
            return Some(true);
        }
        let Some(uia) = self.uia.as_ref() else { return Some(false) };
        if !FOCUS_WATCHED.load(Ordering::SeqCst) {
            return Some(password_focused(uia));
        }
        // Counted before asking, so a move while it asks is asked about next time.
        let moves = FOCUS_MOVES.load(Ordering::SeqCst);
        let pw = match self.asked {
            Some((m, k, pw)) if m == moves && k == w => pw,
            _ => {
                let pw = password_focused(uia);
                self.asked = Some((moves, w, pw));
                pw
            }
        };
        Some(pw || POLLED_PASSWORD.load(Ordering::SeqCst))
    }

    /// A private browsing window that its title doesn't name (looked up once per window).
    pub fn private(&mut self, w: Wid, _pid: u32, stem: &str) -> bool {
        self.uia.as_ref().is_some_and(|u| chromium_private(u, w, stem))
    }
}

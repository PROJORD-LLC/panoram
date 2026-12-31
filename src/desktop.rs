//! What's open on the desktop: a compact list of top-level windows for the action model, and a way
//! to bring one of them forward. Lets "open Chrome" reuse the Chrome that's already open.

use anyhow::{bail, Result};

/// At most this many windows are listed, most recently used first, so the list stays short.
const MAX_WINDOWS: usize = 25;
const MAX_TITLE: usize = 90;

/// One line per window: `id | app | title [focused|minimized]`, ready to put in the prompt.
pub fn open_windows() -> String {
    let me = std::process::id();
    let Ok(mut all) = xcap::Window::all() else {
        return "(unavailable)".into();
    };
    // xcap lists windows front to back on every platform; keep that order (z, highest first).
    all.sort_by_key(|w| std::cmp::Reverse(w.z().unwrap_or(0)));
    let mut lines = Vec::new();
    for w in all {
        let title = w.title().unwrap_or_default();
        let title = title.trim();
        if title.is_empty() || w.pid().is_ok_and(|p| p == me) {
            continue;
        }
        let minimized = w.is_minimized().unwrap_or(false);
        // Tooltips, splash screens and other slivers aren't windows anyone means.
        if !minimized && (w.width().unwrap_or(0) < 120 || w.height().unwrap_or(0) < 80) {
            continue;
        }
        let app = w.app_name().unwrap_or_default();
        let state = if w.is_focused().unwrap_or(false) {
            " [focused]"
        } else if minimized {
            " [minimized]"
        } else {
            ""
        };
        let title: String = title.chars().take(MAX_TITLE).collect();
        lines.push(format!("{} | {} | {}{}", w.id().unwrap_or(0), app.trim(), title, state));
        if lines.len() >= MAX_WINDOWS {
            break;
        }
    }
    if lines.is_empty() {
        "(none)".into()
    } else {
        lines.join("\n")
    }
}

/// The window in front as `app — title`, for the log. Empty if it can't be told.
pub fn front_window() -> String {
    let (app, title) = front_app_title();
    if app.is_empty() && title.is_empty() {
        return String::new();
    }
    format!("{app} — {title}")
}

/// The window in front: its program's name (the file's name without its folder) and its title.
/// Both empty if it can't be told.
pub fn front_app_title() -> (String, String) {
    let Ok(all) = xcap::Window::all() else { return (String::new(), String::new()) };
    // Panoram's own windows (the bubble, the pointer) aren't what the user is working in.
    let me = std::process::id();
    let Some(w) = all
        .into_iter()
        .find(|w| w.is_focused().unwrap_or(false) && !w.pid().is_ok_and(|p| p == me))
    else {
        return (String::new(), String::new());
    };
    let title: String = w.title().unwrap_or_default().trim().chars().take(MAX_TITLE).collect();
    // On Windows the app name is the program's full path: keep just its name.
    let app = w.app_name().unwrap_or_default();
    let app = std::path::Path::new(app.trim()).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    (app, title)
}

/// Whether the window in front fills its whole screen without being maximized (a full-screen game
/// or video), not counting Panoram's own windows or the desktop itself. Every platform xcap can see windows on; false where
/// it can't tell (Wayland).
pub fn fullscreen_in_front() -> bool {
    let Ok(all) = xcap::Window::all() else { return false };
    let me = std::process::id();
    let Some(w) = all.into_iter().find(|w| w.is_focused().unwrap_or(false) && !w.pid().is_ok_and(|p| p == me)) else {
        return false;
    };
    // The desktop is a full-screen window too (Windows' "Program Manager", the Finder).
    let app = w.app_name().unwrap_or_default().to_lowercase();
    let title = w.title().unwrap_or_default();
    if app.contains("explorer") || app.contains("finder") || title == "Program Manager" {
        return false;
    }
    let Ok(m) = w.current_monitor() else { return false };
    let (x, y, wd, ht) = (w.x().unwrap_or(0), w.y().unwrap_or(0), w.width().unwrap_or(0) as i32, w.height().unwrap_or(0) as i32);
    let (mx, my, mw, mh) = (m.x().unwrap_or(0), m.y().unwrap_or(0), m.width().unwrap_or(1) as i32, m.height().unwrap_or(1) as i32);
    if std::env::var_os("PANORAM_FULLSCREEN_DEBUG").is_some() {
        eprintln!("window {x},{y} {wd}x{ht}; screen {mx},{my} {mw}x{mh}; maximized {:?}", w.is_maximized());
    }
    // A maximized window can fill the screen too (with the taskbar hidden); games and full-screen
    // video use a borderless window the size of the screen instead, which isn't "maximized".
    !w.is_maximized().unwrap_or(false) && x <= mx + 2 && y <= my + 2 && x + wd >= mx + mw - 2 && y + ht >= my + mh - 2
}

/// Brings window `id` (from [`open_windows`]) to the front, restoring it if minimized.
pub fn focus(id: u32) -> Result<()> {
    let w = xcap::Window::all()?
        .into_iter()
        .find(|w| w.id().is_ok_and(|i| i == id));
    let Some(w) = w else {
        bail!("no open window has id {id}; it may have closed");
    };
    focus_window(id, &w)
}

#[cfg(windows)]
fn focus_window(id: u32, _w: &xcap::Window) -> Result<()> {
    raise(id)
}

/// The window in front and its process id. Windows only (None elsewhere).
#[cfg(windows)]
pub fn foreground() -> Option<(u32, u32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let h = GetForegroundWindow();
        if h.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        Some((h as usize as u32, pid))
    }
}

#[cfg(not(windows))]
pub fn foreground() -> Option<(u32, u32)> {
    None
}

/// The window class of the control that has the keyboard focus (the text box keys go to), such as
/// `RichEditD2DPT` for Windows 11 Notepad's editor. Windows only.
#[cfg(windows)]
pub fn focused_class() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetGUIThreadInfo, GUITHREADINFO};
    unsafe {
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        // Thread 0: whichever thread owns the window in front.
        if GetGUIThreadInfo(0, &mut info) == 0 || info.hwndFocus.is_null() {
            return None;
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(info.hwndFocus, buf.as_mut_ptr(), buf.len() as i32);
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

#[cfg(not(windows))]
pub fn focused_class() -> Option<String> {
    None
}

/// Whether window `id` still exists.
#[cfg(windows)]
pub fn exists(id: u32) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(id as usize as windows_sys::Win32::Foundation::HWND) != 0 }
}

#[cfg(not(windows))]
pub fn exists(_id: u32) -> bool {
    false
}

/// Raising a window by handle before typing is Windows only; elsewhere keys go where they go.
#[cfg(not(windows))]
pub fn raise(_id: u32) -> Result<()> {
    bail!("not supported here")
}

/// Brings window `id` (a window handle) to the front, restoring it if minimized.
#[cfg(windows)]
pub fn raise(id: u32) -> Result<()> {
    if !crate::input_gate::allowed() {
        bail!("windows aren't brought forward under tests");
    }
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };
    let hwnd = id as usize as windows_sys::Win32::Foundation::HWND;
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        // Windows only lets the app the user is using hand focus to another window. Joining the
        // input queue of the window that has focus now counts as that.
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(me, fg_thread, 0);
        }
        if GetForegroundWindow() != hwnd {
            bail!("Windows didn't let Panoram focus that window; click its taskbar button instead");
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn focus_window(_id: u32, w: &xcap::Window) -> Result<()> {
    if !crate::input_gate::allowed() {
        bail!("windows aren't brought forward under tests");
    }
    // Raise the app, then the exact window (by title), un-minimizing it if needed. Needs the
    // Accessibility permission Panoram already asks for.
    let pid = w.pid()?;
    let title = w.title().unwrap_or_default().replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        r#"tell application "System Events"
  set p to first process whose unix id is {pid}
  set frontmost of p to true
  try
    set w to first window of p whose name is "{title}"
    try
      set value of attribute "AXMinimized" of w to false
    end try
    perform action "AXRaise" of w
  end try
end tell"#
    );
    let out = std::process::Command::new("osascript").arg("-e").arg(script).output()?;
    if !out.status.success() {
        bail!("couldn't focus the window: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn focus_window(id: u32, _w: &xcap::Window) -> Result<()> {
    if !crate::input_gate::allowed() {
        bail!("windows aren't brought forward under tests");
    }
    // X11: whichever of wmctrl / xdotool is installed.
    let hex = format!("0x{id:08x}");
    let dec = id.to_string();
    let tries: [(&str, &[&str]); 2] = [("wmctrl", &["-i", "-a", &hex]), ("xdotool", &["windowactivate", &dec])];
    for (cmd, args) in tries {
        if let Ok(s) = std::process::Command::new(cmd).args(args).status() {
            if s.success() {
                return Ok(());
            }
        }
    }
    bail!("couldn't focus the window (install wmctrl or xdotool); click it in the panel or dock instead")
}

/// The top window under a point (input coordinates), not counting Panoram's own: its left, top,
/// right and bottom. For the screen guard's title-bar check (screen_guard/read.rs).
pub fn window_at(p: (i32, i32)) -> Option<[i32; 4]> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetWindowRect, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT};
        let h = WindowFromPoint(POINT { x: p.0, y: p.1 });
        if h.is_null() {
            return None;
        }
        let root = GetAncestor(h, GA_ROOT);
        let root = if root.is_null() { h } else { root };
        let mut pid = 0u32;
        GetWindowThreadProcessId(root, &mut pid);
        if pid == std::process::id() {
            return None;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(root, &mut r) == 0 {
            return None;
        }
        Some([r.left, r.top, r.right, r.bottom])
    }
    #[cfg(not(windows))]
    {
        // xcap's coordinates are the input's: points on a Mac, pixels on Linux.
        let me = std::process::id();
        let mut all = xcap::Window::all().ok()?;
        all.sort_by_key(|w| std::cmp::Reverse(w.z().unwrap_or(0)));
        all.into_iter().filter(|w| !w.pid().is_ok_and(|x| x == me) && !w.is_minimized().unwrap_or(false)).find_map(|w| {
            let (x, y, wd, ht) = (w.x().ok()?, w.y().ok()?, w.width().ok()? as i32, w.height().ok()? as i32);
            (wd >= 120 && ht >= 80 && p.0 >= x && p.0 < x + wd && p.1 >= y && p.1 < y + ht).then_some([x, y, x + wd, y + ht])
        })
    }
}

/// One open window, as [`snapshot`] saw it.
#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub id: u32,
    /// The program's name ("chrome", "Code"), and on Windows its full path, to start it again.
    pub app: String,
    pub path: String,
    pub title: String,
    pub minimized: bool,
    /// Left, top, right, bottom in screen pixels (xcap's units).
    pub rect: [i32; 4],
    pub focused: bool,
}

/// The open windows other than Panoram's, front to back. Empty when they can't be listed.
pub fn snapshot() -> Vec<Win> {
    let me = std::process::id();
    let Ok(mut all) = xcap::Window::all() else { return vec![] };
    all.sort_by_key(|w| std::cmp::Reverse(w.z().unwrap_or(0)));
    all.into_iter()
        .filter(|w| !w.pid().is_ok_and(|p| p == me))
        .filter_map(|w| {
            let title = w.title().unwrap_or_default().trim().to_string();
            let minimized = w.is_minimized().unwrap_or(false);
            let (wd, ht) = (w.width().unwrap_or(0) as i32, w.height().unwrap_or(0) as i32);
            if title.is_empty() || (!minimized && (wd < 120 || ht < 80)) {
                return None;
            }
            let path = w.app_name().unwrap_or_default().trim().to_string();
            let (x, y) = (w.x().unwrap_or(0), w.y().unwrap_or(0));
            Some(Win { id: w.id().ok()?, app: app_label(&path), path, title, minimized, rect: [x, y, x + wd, y + ht], focused: w.is_focused().unwrap_or(false) })
        })
        .collect()
}

/// "C:\...\chrome.exe" → "chrome"; "Google Chrome" stays.
pub fn app_label(path: &str) -> String {
    if path.contains(['\\', '/']) {
        std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        path.trim_end_matches(".exe").to_string()
    }
}

/// The window in front (not Panoram's), in screen pixels.
pub fn front_rect() -> Option<[i32; 4]> {
    snapshot().into_iter().find(|w| w.focused && !w.minimized).map(|w| w.rect)
}

/// How people call a program: "chrome" → "Google Chrome", "Code" → "Visual Studio Code".
pub fn friendly_app(app: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("chrome", "Google Chrome"), ("google chrome", "Google Chrome"), ("msedge", "Microsoft Edge"), ("firefox", "Firefox"),
        ("code", "Visual Studio Code"), ("explorer", "File Explorer"), ("docker desktop", "Docker Desktop"),
        ("winword", "Word"), ("excel", "Excel"), ("powerpnt", "PowerPoint"), ("outlook", "Outlook"), ("olk", "Outlook"),
        ("ms-teams", "Teams"), ("spotify", "Spotify"), ("discord", "Discord"), ("slack", "Slack"), ("notepad", "Notepad"),
        ("mspaint", "Paint"), ("windowsterminal", "Terminal"), ("brave", "Brave"),
    ];
    let a = app.trim();
    NAMES.iter().find(|(k, _)| a.eq_ignore_ascii_case(k)).map(|(_, v)| v.to_string()).unwrap_or_else(|| a.to_string())
}

/// Starts a program again after it closed, with what it had open where the program allows it
/// (Chrome, Edge and Brave reopen their last tabs; Visual Studio Code reopens its folders by
/// itself). `path` is from [`Win::path`].
pub fn reopen(app: &str, path: &str) -> Result<()> {
    if !crate::input_gate::allowed() {
        bail!("programs aren't started under tests");
    }
    let chromium = ["chrome", "msedge", "brave", "google chrome", "microsoft edge", "chromium", "brave browser", "google-chrome"]
        .iter()
        .any(|c| app.eq_ignore_ascii_case(c));
    let args: &[&str] = if chromium { &["--restore-last-session"] } else { &[] };
    #[cfg(target_os = "macos")]
    {
        let _ = path;
        let mut c = std::process::Command::new("open");
        c.arg("-a").arg(app);
        if !args.is_empty() {
            c.arg("--args").args(args);
        }
        c.spawn()?;
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let program = if std::path::Path::new(path).is_file() { path.to_string() } else { app.to_lowercase() };
        std::process::Command::new(program).args(args).spawn()?;
        Ok(())
    }
}

/// Apps named in what was asked, each as the words that find its windows (lowercase): "open my
/// Chrome" names Chrome. Only names that can't mean anything else.
pub fn apps_named(text: &str) -> Vec<&'static [&'static str]> {
    const APPS: &[&[&str]] = &[
        &["chrome"], &["firefox"], &["microsoft edge", "msedge"], &["brave"], &["vs code", "vscode", "visual studio code"],
        &["file explorer", "explorer"], &["docker"], &["spotify"], &["discord"], &["slack"], &["outlook"], &["excel"],
        &["powerpoint"], &["notepad"], &["terminal"], &["teams"], &["steam"], &["finder"], &["safari"],
    ];
    let t = format!(" {} ", text.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>());
    APPS.iter().copied().filter(|names| names.iter().any(|n| t.contains(&format!(" {n} ")))).collect()
}

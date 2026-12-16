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

//! Signs, straight from the system, that a step Pano just took went wrong: the program showed an
//! error message box, stopped responding, crashed or closed. No picture is read and nothing is
//! judged here: each sign is noted on the running request (actor.rs) with its time, and the
//! trainer lowers the reward of the step just before it (projord-ai
//! training/projord_ai/sources/training_program.py).
//!
//! After each of Pano's keyboard or mouse steps, the program in front is watched for `WATCH`:
//!
//! - a new message box from it (a system dialog with an icon and no text fields), with the icon
//!   it shows: `error_box`, `warning_box`, or `message_box` for any other;
//! - `not_responding`: Windows marks its window hung (after about five seconds without answering);
//! - `crashed`: it ended and Windows' crash reporter (WerFault) showed up; `closed`: it ended
//!   otherwise.
//!
//! Windows only, like Training Program recording (tester.rs); elsewhere nothing is noted.

use std::time::Duration;

/// How long after a step the program is watched. Long enough for Windows to call a window hung.
pub const WATCH: Duration = Duration::from_secs(6);

/// The kinds of signs, as they're written in recordings.
pub const KINDS: [&str; 6] = ["error_box", "warning_box", "message_box", "not_responding", "crashed", "closed"];

/// Pano just pressed or clicked something: watch the program in front.
pub fn after_step() {
    #[cfg(windows)]
    imp::after_step();
}

#[cfg(windows)]
mod imp {
    use super::WATCH;
    use std::collections::HashSet;
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId, IsHungAppWindow,
        IsWindowVisible, LoadIconW, SendMessageTimeoutW, GWL_STYLE, IDI_ERROR, IDI_WARNING, SMTO_ABORTIFHUNG,
    };

    const POLL: Duration = Duration::from_millis(200);
    const STILL_ACTIVE: u32 = 259;
    const SS_TYPEMASK: u32 = 0x1F;
    const SS_ICON: u32 = 0x03;
    const STM_GETICON: u32 = 0x0171;

    /// Where the step's program is (foreground window, its process), when the step was taken.
    struct Step {
        hwnd: isize,
        pid: u32,
        task: Option<u64>,
        before: HashSet<isize>,
    }

    fn sender() -> &'static Mutex<Sender<Step>> {
        static TX: OnceLock<Mutex<Sender<Step>>> = OnceLock::new();
        TX.get_or_init(|| {
            let (tx, rx) = channel();
            let _ = std::thread::Builder::new().name("failsigns".into()).spawn(move || watch(rx));
            Mutex::new(tx)
        })
    }

    pub fn after_step() {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 || pid == std::process::id() {
            return;
        }
        let step = Step { hwnd: hwnd as isize, pid, task: crate::actor::running_task(), before: windows_of(pid) };
        if let Ok(tx) = sender().lock() {
            let _ = tx.send(step);
        }
    }

    /// Watches one step at a time; a newer step replaces the one being watched.
    fn watch(rx: Receiver<Step>) {
        let mut current: Option<(Step, Instant, HashSet<&'static str>, Instant)> = None;
        loop {
            match rx.recv_timeout(POLL) {
                Ok(s) => current = Some((s, Instant::now(), HashSet::new(), Instant::now())),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let Some((step, since, seen, _)) = current.as_mut() else { continue };
            if since.elapsed() > WATCH {
                current = None;
                continue;
            }
            for kind in look(step) {
                if seen.insert(kind) {
                    note(step.task, kind);
                }
            }
            if seen.contains("crashed") || seen.contains("closed") {
                current = None;
            }
        }
    }

    fn note(task: Option<u64>, kind: &'static str) {
        crate::logs::append("agent", &format!("after Pano's step: {kind}"));
        if let Some(id) = task {
            crate::actor::note_sign(id, kind);
        }
    }

    /// The signs showing now.
    fn look(step: &mut Step) -> Vec<&'static str> {
        let mut out = vec![];
        if !alive(step.pid) {
            // The reporter can take a moment to start.
            std::thread::sleep(Duration::from_millis(500));
            out.push(if crash_reporter_showing() { "crashed" } else { "closed" });
            return out;
        }
        let now = windows_of(step.pid);
        if is_hung(step.hwnd) {
            out.push("not_responding");
        }
        for w in now.difference(&step.before) {
            if let Some(kind) = message_box(*w as HWND) {
                out.push(kind);
            }
        }
        step.before.extend(now);
        out
    }

    fn is_hung(hwnd: isize) -> bool {
        unsafe { IsHungAppWindow(hwnd as HWND) != 0 }
    }

    fn alive(pid: u32) -> bool {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            !ok || code == STILL_ACTIVE
        }
    }

    fn class_of(hwnd: HWND) -> String {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// The visible top-level windows of a process.
    pub(super) fn windows_of(pid: u32) -> HashSet<isize> {
        struct Find {
            pid: u32,
            found: HashSet<isize>,
        }
        unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> i32 {
            let f = &mut *(l as *mut Find);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == f.pid && IsWindowVisible(hwnd) != 0 {
                f.found.insert(hwnd as isize);
            }
            1
        }
        let mut f = Find { pid, found: HashSet::new() };
        unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
        f.found
    }

    /// Whether Windows' crash reporter has a window showing.
    fn crash_reporter_showing() -> bool {
        unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> i32 {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let exe = crate::recorder::exe_path(hwnd);
            if exe.as_ref().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case("werfault.exe")) {
                *(l as *mut bool) = true;
                return 0;
            }
            1
        }
        let mut found = false;
        unsafe { EnumWindows(Some(each), &mut found as *mut bool as LPARAM) };
        found
    }

    /// A system dialog with an icon and no place to type is a message box; which icon it shows.
    pub(super) fn message_box(hwnd: HWND) -> Option<&'static str> {
        if class_of(hwnd) != "#32770" {
            return None;
        }
        #[derive(Default)]
        struct Parts {
            icon: Option<isize>,
            typing: bool,
        }
        unsafe extern "system" fn each(child: HWND, l: LPARAM) -> i32 {
            let p = &mut *(l as *mut Parts);
            let class = class_of(child).to_lowercase();
            if class.contains("edit") || class.contains("combobox") || class.contains("listview") || class.contains("tree") {
                p.typing = true;
            } else if class == "static" && (GetWindowLongW(child, GWL_STYLE) as u32 & SS_TYPEMASK) == SS_ICON {
                let mut icon = 0usize;
                if SendMessageTimeoutW(child, STM_GETICON, 0, 0, SMTO_ABORTIFHUNG, 100, &mut icon) != 0 && icon != 0 {
                    p.icon = Some(icon as isize);
                }
            }
            1
        }
        let mut p = Parts::default();
        unsafe { EnumChildWindows(hwnd, Some(each), &mut p as *mut Parts as LPARAM) };
        if p.typing {
            return None;
        }
        let system = |id| unsafe { LoadIconW(std::ptr::null_mut(), id) } as isize;
        Some(match p.icon {
            Some(i) if i == system(IDI_ERROR) => "error_box",
            Some(i) if i == system(IDI_WARNING) => "warning_box",
            _ => "message_box",
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Shows real message boxes in another program and reads them back:
        /// cargo test --profile quick failsigns -- --ignored
        #[test]
        #[ignore]
        fn reads_message_box_icons() {
            for (icon, want) in [("Error", "error_box"), ("Warning", "warning_box"), ("Information", "message_box")] {
                let mut child = std::process::Command::new("powershell")
                    .args(["-NoProfile", "-Command", &format!("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.MessageBox]::Show('x','failsigns test','OK','{icon}')")])
                    .spawn()
                    .unwrap();
                let pid = child.id();
                let mut got = None;
                for _ in 0..50 {
                    std::thread::sleep(Duration::from_millis(200));
                    got = windows_of(pid).into_iter().find_map(|w| message_box(w as HWND));
                    if got.is_some() {
                        break;
                    }
                }
                let _ = child.kill();
                assert_eq!(got, Some(want), "{icon}");
            }
        }
    }
}

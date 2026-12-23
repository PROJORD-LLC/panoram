//! Failure signs (once failsigns.rs; one list with the stop signs since Dec 23, 2026, in
//! stop_signs.rs): signs, straight from the system, that a step Pano just took went wrong: the program showed an
//! error message box, stopped responding, crashed or closed. No picture is read and nothing is
//! judged here: each sign is noted on the request the step was part of (actor.rs) with its time,
//! and the trainer lowers the reward of Pano's step when nothing else happened between the step
//! and the sign (projord-ai training/projord_ai/sources/training_program.py).
//!
//! After each of Pano's keyboard or mouse steps, the program in front is watched until Pano's
//! next step. Nothing is timed or polled: each sign comes from the system as it happens.
//!
//! - Windows announces every window it shows (EVENT_OBJECT_SHOW). One from the program that's a
//!   message box (a system dialog with an icon and no place to type) is `error_box`,
//!   `warning_box` or `message_box`, by the icon it shows.
//! - When Windows decides the program's window has hung, it shows a "Not responding" stand-in
//!   window in its place (class "Ghost"): `not_responding`.
//! - The program's process ending wakes the watch: `crashed` if Windows' crash reporter
//!   (WerFault) is showing then, else `closed`.
//!
//! Windows only, like Training Program recording (tester.rs); elsewhere nothing is noted.

/// The kinds of failure signs, as they're written in recordings (all kinds: [`super::KINDS`]).
#[cfg_attr(not(test), allow(dead_code))]
pub const KINDS: [&str; 6] = ["error_box", "warning_box", "message_box", "not_responding", "crashed", "closed"];

/// Pano just pressed or clicked something: watch the program in front until its next step.
pub fn after_step() {
    #[cfg(windows)]
    imp::after_step();
}

#[cfg(windows)]
mod imp {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, Once};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{GetCurrentThreadId, OpenProcess, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EnumChildWindows, EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongW,
        GetWindowThreadProcessId, IsHungAppWindow, IsWindowVisible, LoadIconW, MsgWaitForMultipleObjects, PeekMessageW,
        PostThreadMessageW, SendMessageTimeoutW, TranslateMessage, EVENT_OBJECT_SHOW, GA_ROOT, GWL_STYLE, IDI_ERROR, IDI_WARNING,
        MSG, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, SMTO_ABORTIFHUNG, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_APP,
    };

    const SS_TYPEMASK: u32 = 0x1F;
    const SS_ICON: u32 = 0x03;
    const STM_GETICON: u32 = 0x0171;
    /// Wakes the watching thread: a new step to watch.
    const WM_NEW_STEP: u32 = WM_APP + 1;

    /// The step being watched: the program's window and process, and the request it was part of.
    struct Watch {
        hwnd: isize,
        pid: u32,
        /// Signals when the process ends; 0 once it has (or when it couldn't be opened).
        process: isize,
        task: Option<u64>,
        seen: HashSet<&'static str>,
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            if self.process != 0 {
                unsafe { CloseHandle(self.process as HANDLE) };
            }
        }
    }

    static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
    static THREAD: AtomicU32 = AtomicU32::new(0);
    static START: Once = Once::new();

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
        watch(hwnd as isize, pid, crate::actor::running_task());
    }

    /// Watches this window's program from now until the next step.
    fn watch(hwnd: isize, pid: u32, task: Option<u64>) {
        START.call_once(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            if std::thread::Builder::new().name("failure-signs".into()).spawn(move || run(tx)).is_ok() {
                let _ = rx.recv();
            }
        });
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) } as isize;
        if let Ok(mut w) = WATCH.lock() {
            *w = Some(Watch { hwnd, pid, process, task, seen: HashSet::new() });
        }
        let t = THREAD.load(Ordering::SeqCst);
        if t != 0 {
            unsafe { PostThreadMessageW(t, WM_NEW_STEP, 0, 0) };
        }
    }

    /// The watching thread: window events arrive as messages, and the process ending wakes it.
    fn run(ready: std::sync::mpsc::Sender<()>) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Makes this thread's message queue, so posted messages reach it.
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let hook = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, std::ptr::null_mut(), Some(on_show), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            let _ = ready.send(());
            if hook.is_null() {
                crate::logs::append("agent", "failure signs: can't watch windows being shown");
            }
            loop {
                let process = WATCH.lock().ok().and_then(|w| w.as_ref().map(|w| w.process)).unwrap_or(0);
                let handles = [process as HANDLE];
                let n = if process != 0 { 1 } else { 0 };
                let r = MsgWaitForMultipleObjects(n, handles.as_ptr(), 0, INFINITE, QS_ALLINPUT);
                if n == 1 && r == WAIT_OBJECT_0 {
                    ended(process);
                }
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    /// The watched program's process ended: crashed if the crash reporter is showing, else closed.
    fn ended(process: isize) {
        let Ok(mut guard) = WATCH.lock() else { return };
        let Some(w) = guard.as_mut().filter(|w| w.process == process) else { return };
        unsafe { CloseHandle(w.process as HANDLE) };
        w.process = 0;
        note(w, if crash_reporter_showing() { "crashed" } else { "closed" });
    }

    fn note(w: &mut Watch, kind: &'static str) {
        if !w.seen.insert(kind) {
            return;
        }
        crate::logs::append("agent", &format!("after Pano's step: {kind}"));
        if let Some(id) = w.task {
            crate::actor::note_sign(id, kind);
        }
    }

    unsafe extern "system" fn on_show(_: HWINEVENTHOOK, _: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
        if id_object != OBJID_WINDOW || id_child != 0 || hwnd.is_null() || GetAncestor(hwnd, GA_ROOT) != hwnd {
            return;
        }
        let Ok(mut guard) = WATCH.lock() else { return };
        let Some(w) = guard.as_mut() else { return };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == w.pid {
            if let Some(kind) = message_box(hwnd) {
                note(w, kind);
            }
        } else if w.hwnd != 0 && class_of(hwnd) == "Ghost" && IsHungAppWindow(w.hwnd as HWND) != 0 {
            // Windows' stand-in for a window that stopped answering.
            note(w, "not_responding");
        }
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

    fn class_of(hwnd: HWND) -> String {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// A system dialog with an icon and no place to type is a message box; which icon it shows.
    fn message_box(hwnd: HWND) -> Option<&'static str> {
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
                // SMTO_ABORTIFHUNG: a dialog that doesn't answer is skipped, never waited on.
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

        /// Shows real message boxes in another program, watched as if Pano had just stepped
        /// there, then ends it: cargo test --profile quick stop_signs::failure -- --ignored
        #[test]
        #[ignore]
        fn notes_message_boxes_and_closing() {
            let signs = |task| {
                crate::actor::tasks_between(0, i64::MAX)
                    .into_iter()
                    .find(|t| t.id == task)
                    .map(|t| t.signs.iter().map(|s| s.kind).collect::<Vec<_>>())
                    .unwrap_or_default()
            };
            let wait_for = |task, n: usize| {
                for _ in 0..200 {
                    if signs(task).len() >= n {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                signs(task)
            };
            for (icon, want) in [("Error", "error_box"), ("Warning", "warning_box"), ("Information", "message_box")] {
                let mut child = std::process::Command::new("powershell")
                    .args(["-NoProfile", "-Command", &format!("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.MessageBox]::Show('x','failure signs test','OK','{icon}')")])
                    .spawn()
                    .unwrap();
                let task = crate::actor::task_begin("failure signs test", Some("pano:rule"));
                watch(0, child.id(), Some(task));
                assert_eq!(wait_for(task, 1), vec![want], "{icon}");
                let _ = child.kill();
                let _ = child.wait();
                assert_eq!(wait_for(task, 2), vec![want, "closed"], "{icon}");
                crate::actor::task_end(task, "done");
            }
        }
    }
}

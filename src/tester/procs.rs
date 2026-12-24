//! The programs running for this person, for launch events (events.rs): each one's id, its
//! parent's, its program file and the words it was started with, plus which programs own a window
//! on the screen.
//!
//! | | Programs | Words it was started with | Windows |
//! |---|---|---|---|
//! | Windows | a ToolHelp snapshot | NtQueryInformationProcess (its command line) | top-level windows, and the app windows inside a modern app's frame |
//! | macOS | libproc, this user's only | sysctl KERN_PROCARGS2 | the window list |
//! | Linux | /proc, this user's only | /proc/<id>/cmdline | the window manager's list (none on Wayland) |
//!
//! On a Mac a file opened from Finder isn't in the words a program starts with (macOS hands it
//! over in a message of its own), so `document` reads the file the program's window shows, through
//! the accessibility interface. Elsewhere it's None.

use std::path::PathBuf;

/// A running program.
#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// Its program file (on Windows the file name alone, from the snapshot).
    pub exe: PathBuf,
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(windows)]
pub fn processes() -> Vec<Proc> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = vec![];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push(Proc { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe: PathBuf::from(String::from_utf16_lossy(&e.szExeFile[..len])) });
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(windows)]
#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(process: windows_sys::Win32::Foundation::HANDLE, class: u32, info: *mut core::ffi::c_void, len: u32, returned: *mut u32) -> i32;
}

/// The words a program was started with, its own file first. Empty when it can't be read (it
/// ended, or belongs to another user or to Windows).
#[cfg(windows)]
pub fn command_line(pid: u32) -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
    /// ProcessCommandLineInformation: a UNICODE_STRING followed by its text.
    const COMMAND_LINE: u32 = 60;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return vec![];
        }
        let mut need = 0u32;
        NtQueryInformationProcess(h, COMMAND_LINE, std::ptr::null_mut(), 0, &mut need);
        let mut text = vec![];
        if need >= 16 && need < 1 << 20 {
            // u64s, so the UNICODE_STRING at its start is aligned.
            let mut buf = vec![0u64; need as usize / 8 + 1];
            if NtQueryInformationProcess(h, COMMAND_LINE, buf.as_mut_ptr() as *mut _, need, &mut need) >= 0 {
                let bytes = *(buf.as_ptr() as *const u16) as usize;
                let at = *((buf.as_ptr() as *const u8).add(8) as *const *const u16);
                if !at.is_null() {
                    text = std::slice::from_raw_parts(at, bytes / 2).to_vec();
                }
            }
        }
        CloseHandle(h);
        if text.is_empty() {
            return vec![];
        }
        text.push(0);
        let mut n = 0i32;
        let argv = CommandLineToArgvW(text.as_ptr(), &mut n);
        if argv.is_null() {
            return vec![];
        }
        let out = (0..n as usize)
            .map(|i| {
                let p = *argv.add(i);
                let len = (0..).take_while(|&j| *p.add(j) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
            })
            .collect();
        LocalFree(argv as _);
        out
    }
}

/// The programs that own a visible window. A modern app (Photos, Calculator) draws in a window
/// inside a frame that another program owns, so the windows inside each are counted too.
#[cfg(windows)]
pub fn with_windows() -> Vec<u32> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumChildWindows;
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
        let out = &mut *(l as *mut Vec<u32>);
        let mut pid = 0u32;
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, &mut pid);
        out.push(pid);
        1
    }
    let mut out = vec![];
    for w in super::os::visible() {
        out.push(super::os::pid(w));
        unsafe { EnumChildWindows(w as HWND, Some(each), &mut out as *mut _ as LPARAM) };
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(not(target_os = "macos"))]
pub fn document(_pid: u32) -> Option<String> {
    None
}

// ───────────────────────────── macOS ─────────────────────────────

#[cfg(target_os = "macos")]
pub fn processes() -> Vec<Proc> {
    use std::ffi::c_void;
    let me = unsafe { libc::getuid() };
    let mut pids = vec![0i32; 4096];
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, (pids.len() * 4) as i32) };
    if n <= 0 {
        return vec![];
    }
    pids.truncate(n as usize);
    let mut out = vec![];
    for pid in pids.into_iter().filter(|p| *p > 0) {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
        if got != size || info.pbi_uid != me {
            continue;
        }
        let mut buf = vec![0u8; 4096];
        let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
        if len <= 0 {
            continue;
        }
        out.push(Proc { pid: pid as u32, parent: info.pbi_ppid, exe: PathBuf::from(String::from_utf8_lossy(&buf[..len as usize]).into_owned()) });
    }
    out
}

/// The words a program was started with, its own file first (KERN_PROCARGS2: the count, the
/// program's path, padding, then the words, each ending in a zero byte).
#[cfg(target_os = "macos")]
pub fn command_line(pid: u32) -> Vec<String> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as i32];
    let mut buf = vec![0u8; 256 * 1024];
    let mut len = buf.len();
    let ok = unsafe { libc::sysctl(name.as_mut_ptr(), 3, buf.as_mut_ptr() as *mut _, &mut len, std::ptr::null_mut(), 0) };
    if ok != 0 || len < 4 {
        return vec![];
    }
    parse_procargs(&buf[..len])
}

#[cfg(any(target_os = "macos", test))]
fn parse_procargs(b: &[u8]) -> Vec<String> {
    if b.len() < 4 {
        return vec![];
    }
    let argc = i32::from_ne_bytes([b[0], b[1], b[2], b[3]]).max(0) as usize;
    let mut i = 4;
    // The program's path, then zero bytes up to the first word.
    while i < b.len() && b[i] != 0 {
        i += 1;
    }
    while i < b.len() && b[i] == 0 {
        i += 1;
    }
    let mut out = vec![];
    while out.len() < argc && i < b.len() {
        let end = b[i..].iter().position(|&c| c == 0).map(|p| i + p).unwrap_or(b.len());
        out.push(String::from_utf8_lossy(&b[i..end]).into_owned());
        i = end + 1;
    }
    out
}

#[cfg(target_os = "macos")]
pub fn with_windows() -> Vec<u32> {
    let mut out: Vec<u32> = super::os::visible().into_iter().map(super::os::pid).collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(target_os = "macos")]
pub fn document(pid: u32) -> Option<String> {
    super::os::document(pid)
}

// ───────────────────────────── Linux ─────────────────────────────

#[cfg(all(unix, not(target_os = "macos")))]
pub fn processes() -> Vec<Proc> {
    use std::os::unix::fs::MetadataExt;
    let me = unsafe { libc::getuid() };
    let Ok(dir) = std::fs::read_dir("/proc") else { return vec![] };
    let mut out = vec![];
    for e in dir.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        if e.metadata().map(|m| m.uid() != me).unwrap_or(true) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let Some(parent) = parent_in_stat(&stat) else { continue };
        let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) else { continue };
        out.push(Proc { pid, parent, exe });
    }
    out
}

/// The parent's id in /proc/<id>/stat: the second field after the program's name, which is in
/// brackets and may itself hold spaces or brackets.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn parent_in_stat(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn command_line(pid: u32) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| b.split(|&c| c == 0).filter(|w| !w.is_empty()).map(|w| String::from_utf8_lossy(w).into_owned()).collect())
        .unwrap_or_default()
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn with_windows() -> Vec<u32> {
    let mut out: Vec<u32> = super::os::visible().into_iter().map(super::os::pid).collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_words_are_read() {
        let mut b = 2i32.to_ne_bytes().to_vec();
        b.extend_from_slice(b"/Applications/Preview.app/Contents/MacOS/Preview\0\0\0\0Preview\0-NSDocumentRevisionsDebugMode\0PATH=/usr/bin\0");
        assert_eq!(parse_procargs(&b), ["Preview", "-NSDocumentRevisionsDebugMode"]);
        assert!(parse_procargs(&[1, 0]).is_empty());
    }

    #[test]
    fn linux_parent_is_read() {
        assert_eq!(parent_in_stat("1234 (Web Content) S 987 1234 1234 0 -1"), Some(987));
        assert_eq!(parent_in_stat("55 (a) b) S 7 55"), Some(7));
        assert_eq!(parent_in_stat("garbage"), None);
    }

    /// This test's own program is listed, with its parent, and its own words read back.
    #[test]
    fn this_program_is_listed() {
        let me = std::process::id();
        let all = processes();
        let mine = all.iter().find(|p| p.pid == me).expect("this test's program is listed");
        assert!(mine.parent != 0);
        let words = command_line(me);
        assert!(!words.is_empty(), "its words are read");
    }
}

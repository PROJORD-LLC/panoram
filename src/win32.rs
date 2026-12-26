//! Small Windows helpers used across Panoram: text for Win32 calls, a process's program file,
//! and a window's title, program and inside.

use std::path::PathBuf;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowTextW, GetWindowThreadProcessId};

/// `s` as UTF-16 ending in a 0, for Win32's text arguments.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The program file of an open process handle (one opened with at least limited query rights).
pub fn image_path(process: HANDLE) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// The program file of the process `pid`. None when it can't be opened (gone, or protected).
pub fn process_path(pid: u32) -> Option<PathBuf> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let path = image_path(h);
    unsafe { CloseHandle(h) };
    path
}

/// A window's title.
pub fn title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The program file behind a window.
pub fn exe_path(h: HWND) -> Option<PathBuf> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    process_path(pid)
}

/// The window's inside (no title bar or border), in screen pixels; None when it's smaller than
/// 64 pixels either way.
pub fn client_rect(h: HWND) -> Option<(i32, i32, u32, u32)> {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetClientRect(h, &mut r) } == 0 {
        return None;
    }
    let mut p = POINT { x: 0, y: 0 };
    unsafe { ClientToScreen(h, &mut p) };
    let (w, hgt) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
    (w >= 64 && hgt >= 64).then_some((p.x, p.y, w, hgt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_ends_in_zero() {
        assert_eq!(wide("ab"), vec![97, 98, 0]);
        assert_eq!(wide(""), vec![0]);
    }

    #[test]
    fn finds_its_own_program() {
        let name = |p: PathBuf| p.file_name().unwrap().to_string_lossy().to_lowercase();
        assert_eq!(name(process_path(std::process::id()).unwrap()), name(std::env::current_exe().unwrap()));
    }
}

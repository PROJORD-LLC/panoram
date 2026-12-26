//! The computer's language setting, read from the system: the registry on Windows, the usual
//! environment settings on Linux, and those or the system's own setting on macOS.

/// The computer's language setting ("en-US", "es-MX"), if it can be read.
pub fn locale() -> Option<String> {
    sys::locale()
}

#[cfg(windows)]
mod sys {
    use crate::win32::wide;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    pub fn locale() -> Option<String> {
        let (k, n) = (wide(r"Control Panel\International"), wide("LocaleName"));
        let mut buf = vec![0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its length in bytes are passed together.
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
        if r != 0 {
            return None;
        }
        buf.truncate((len as usize / 2).min(buf.len()));
        let s = String::from_utf16_lossy(&buf).trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

/// From the usual settings, "en_US.UTF-8" as "en-US".
#[cfg(unix)]
fn env_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|v| v.split(['.', '@']).next().unwrap_or("").replace('_', "-"))
        .find(|v| !v.is_empty() && v != "C" && v != "POSIX")
}

#[cfg(target_os = "macos")]
mod sys {
    pub fn locale() -> Option<String> {
        super::env_locale().or_else(|| {
            // Apps opened from the Dock have no LANG: the system's own setting, "en_US".
            let out = std::process::Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLocale"]).output().ok()?;
            let s = String::from_utf8_lossy(&out.stdout).trim().split('@').next().unwrap_or("").replace('_', "-");
            (!s.is_empty()).then_some(s)
        })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    pub fn locale() -> Option<String> {
        super::env_locale()
    }
}

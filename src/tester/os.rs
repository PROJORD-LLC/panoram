//! The Training Program's platform layer: what's in front, where it is, the keyboard and mouse,
//! and the checks that keep private things out of recordings. The recorder (tester.rs), the
//! censoring (censor.rs) and the recording format are the same on every platform; only these
//! calls differ.
//!
//! | | Window in front | Picture | Keys and mouse | Password fields, page text |
//! |---|---|---|---|---|
//! | Windows | GetForegroundWindow | DXGI desktop duplication | Raw Input | UI Automation |
//! | macOS | the window list (CGWindowList) | ScreenCaptureKit | an event tap | the accessibility interface |
//! | Linux, X11 | the window manager's active window | X11 copies | XInput 2 raw events | AT-SPI |
//! | Linux, Wayland | AT-SPI's active window | none (see linux.rs) | none | AT-SPI |
//!
//! Every platform records key codes as Windows' virtual-key codes and the wheel as 120 per
//! notch, so the trainer reads one format (recorder.rs `key_name`).

use std::path::Path;

/// A window: Windows' window handle, macOS' window number, an X11 window id, or on Wayland a
/// number made from the window's accessibility path. 0 is none.
pub type Wid = isize;
/// Left, top, width and height of a window's inside, in the coordinates screen pictures use
/// (pixels on Windows and Linux, points on a Mac, which xcap turns into pixels).
pub type Rect = (i32, i32, u32, u32);

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;
#[cfg(all(unix, not(target_os = "macos")))]
pub use linux::*;

/// A program's file name as the recorder's lists know it: lower case, without ".exe", and the
/// Mac and Linux names of browsers and mail programs as their Windows file names ("Google
/// Chrome" and "google-chrome" are "chrome"), so every list in tester.rs and censor.rs works on
/// all three.
pub fn stem(exe: Option<&Path>) -> String {
    let s = exe.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    normal_stem(&s)
}

fn normal_stem(s: &str) -> String {
    const SAME: &[(&str, &str)] = &[
        ("google chrome", "chrome"),
        ("google-chrome", "chrome"),
        ("google-chrome-stable", "chrome"),
        ("google chrome canary", "chrome"),
        ("chromium-browser", "chromium"),
        ("microsoft edge", "msedge"),
        ("microsoft-edge", "msedge"),
        ("microsoft-edge-stable", "msedge"),
        ("brave browser", "brave"),
        ("brave-browser", "brave"),
        ("firefox-bin", "firefox"),
        ("firefox-esr", "firefox"),
        ("vivaldi-bin", "vivaldi"),
        ("opera gx", "opera_gx"),
        ("thunderbird-bin", "thunderbird"),
        ("microsoft outlook", "outlook"),
        ("microsoft teams", "teams"),
        ("keepassxc", "keepassxc"),
    ];
    SAME.iter().find(|(from, _)| *from == s).map(|(_, to)| to.to_string()).unwrap_or_else(|| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_names_match_the_lists() {
        assert_eq!(stem(Some(Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"))), "chrome");
        assert_eq!(stem(Some(Path::new("/opt/google/chrome/chrome"))), "chrome");
        assert_eq!(stem(Some(Path::new("/usr/lib/firefox/firefox-bin"))), "firefox");
        assert_eq!(stem(Some(Path::new("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"))), "msedge");
        assert!(super::super::censor::is_browser(&stem(Some(Path::new("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser")))));
        assert_eq!(stem(None), "");
    }
}

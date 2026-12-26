//! Programs Panoram starts. On Windows each one starts with no console window of its own
//! (CREATE_NO_WINDOW), so a helper like PowerShell or ffmpeg never flashes a window over what the
//! person is doing. Programs started hidden keep that hidden console, so their own children open
//! none either. macOS and Linux open no window for a program started from code.
//!
//! Start programs with [`command`]. `tests::every_program_starts_hidden` fails when code calls
//! `Command::new` anywhere else, unless `ALLOWED` gives the reason that call needs none.

use std::ffi::OsStr;
use std::process::Command;

/// A command for `program` that opens no console window on Windows; on macOS and Linux, a plain
/// one.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// (file, the call as written or "*" for the whole file, why it needs no hidden console)
    const ALLOWED: &[(&str, &str, &str)] = &[
        ("input_gate.rs", "*", "its own test lists the calls it looks for"),
        ("other_apps.rs", "*", "its own test lists the calls it looks for"),
        ("clip/os_linux.rs", "*", "Linux only"),
        ("clip/os_macos.rs", "*", "macOS only"),
        ("bar_window/mod.rs", "Command::new(\"gsettings\")", "Linux only"),
        ("connect.rs", "Command::new(opener)", "macOS and Linux only; Windows opens pages through ShellExecute"),
        ("corrections.rs", "Command::new(\"explorer\")", "opens the folder the person asked to see: File Explorer's window is the point"),
        ("corrections.rs", "Command::new(\"open\")", "macOS only"),
        ("corrections.rs", "Command::new(\"xdg-open\")", "Linux only"),
        ("desktop.rs", "Command::new(\"osascript\")", "macOS only"),
        ("desktop.rs", "Command::new(cmd)", "Linux only (wmctrl or xdotool)"),
        ("desktop.rs", "Command::new(\"open\")", "macOS only"),
        ("desktop.rs", "Command::new(program)", "reopens the program the person asked for: its window is the point"),
        ("device.rs", "Command::new(\"/usr/bin/defaults\")", "macOS only"),
        ("exact/battery.rs", "Command::new(\"/usr/bin/pmset\")", "macOS only"),
        ("media.rs", "Command::new(\"playerctl\")", "Linux only"),
        ("media.rs", "Command::new(\"osascript\")", "macOS only"),
        ("safe_listening/apps.rs", "Command::new(\"pactl\")", "Linux only"),
        ("safe_listening/apps.rs", "Command::new(\"osascript\")", "macOS only"),
        ("screen_guard/read.rs", "Command::new(\"tesseract\")", "Linux only"),
        ("shortcut.rs", "Command::new(\"update-desktop-database\")", "Linux only"),
        ("shortcut.rs", "Command::new(\"xdg-mime\")", "Linux only"),
        ("skip_ads.rs", "Command::new(\"playerctl\")", "Linux only"),
        ("stop_signs/look.rs", "Command::new(\"explorer.exe\")", "opens Windows Security when the person asks for their antivirus: its window is the point"),
        ("stop_signs/look.rs", "Command::new(\"clamtk\")", "Linux only"),
        ("tester/events.rs", "Command::new(\"notepad.exe\")", "real_launch, a test run only by hand (--ignored), opens Notepad on purpose to see the launch"),
        ("tester/events.rs", "Command::new(\"open\")", "macOS only, in the same by-hand test"),
        ("training_voice.rs", "Command::new(\"reg\")", "hidden by its own creation_flags_hidden (CREATE_NO_WINDOW) on the next lines"),
        ("training_voice.rs", "Command::new(\"defaults\")", "macOS only"),
        ("updater.rs", "Command::new(\"/usr/bin/open\")", "macOS only"),
        ("updater.rs", "Command::new(at)", "starts the new Panoram, a windowed program with no console (main.rs windows_subsystem)"),
        ("updater.rs", "Command::new(cmd)", "macOS and Linux only (#[cfg(unix)])"),
        ("voiceprint.rs", "Command::new(\"defaults\")", "macOS only"),
    ];

    /// The `Command::new(...)` calls in this file's text that aren't allowed, as "file:line: line".
    fn unhidden(rel: &str, text: &str) -> Vec<String> {
        let mut bad = vec![];
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") || t.starts_with("use ") {
                continue;
            }
            let mut rest = line;
            while let Some(at) = rest.find("Command::new(") {
                let call = &rest[at..];
                let head = &call[..call.find(')').map_or(call.len(), |e| e + 1)];
                if !ALLOWED.iter().any(|(f, w, _)| *f == rel && (*w == "*" || *w == head)) {
                    bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                }
                rest = &call["Command::new(".len()..];
            }
        }
        bad
    }

    fn sources() -> Vec<(String, String)> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                    out.push((rel, std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// Every program Panoram starts goes through `child::command`, or has its reason in `ALLOWED`.
    #[test]
    fn every_program_starts_hidden() {
        let files = sources();
        let bad: Vec<String> =
            files.iter().filter(|(rel, _)| rel != "child.rs").flat_map(|(rel, text)| unhidden(rel, text)).collect();
        assert!(
            bad.is_empty(),
            "start programs with crate::child::command, so none opens a console window on Windows \
             (or add the call to ALLOWED in child.rs with its reason):\n{}",
            bad.join("\n")
        );
        // Each allowed call still exists, so the list holds nothing stale.
        for (f, w, _) in ALLOWED {
            let text = &files.iter().find(|(rel, _)| rel == f).unwrap_or_else(|| panic!("ALLOWED names {f}, which is gone")).1;
            assert!(*w == "*" || text.contains(w), "ALLOWED: {f} no longer has {w}: remove it");
        }
    }

    #[test]
    fn the_scan_catches_a_plain_command() {
        let text = "fn f() {\n    // Command::new(\"x\") in a comment\n    let _ = std::process::Command::new(\"ffmpeg\").output();\n}\n";
        assert_eq!(unhidden("x.rs", text), vec!["x.rs:3: let _ = std::process::Command::new(\"ffmpeg\").output();"]);
        assert!(unhidden("updater.rs", "    let s = std::process::Command::new(at).spawn();\n").is_empty());
    }
}

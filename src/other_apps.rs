//! Other programs' sound and playback: what's playing, pausing or skipping it, and each app's own
//! volume (media.rs, safe_listening/apps.rs, skip_ads.rs).
//!
//! Every call that reads or changes them (Windows' media sessions and volume mixer, playerctl and
//! pactl on Linux, AppleScript to Music and Spotify on macOS) is in a function that asks
//! [`reachable`] first; `tests::every_app_call_asks` fails otherwise. Under `cargo test` it's
//! false, so no test pauses, skips or turns down the person's music: the code acts as on a
//! computer where nothing plays.

/// Whether Panoram may read or change other programs' sound and playback. Never under tests.
pub fn reachable() -> bool {
    !cfg!(test)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn nothing_reachable_under_tests() {
        assert!(!super::reachable());
        assert!(crate::media::playing_app().is_none());
    }

    /// Each line that reaches another program's sound or playback sits in a function that asks
    /// `other_apps::reachable()`. Each exception says why.
    #[test]
    fn every_app_call_asks() {
        const MARKERS: &[&str] = &[
            "Command::new(\"playerctl\")",
            "Command::new(\"pactl\")",
            "Command::new(\"amixer\")",
            "Command::new(\"wpctl\")",
            "Command::new(\"osascript\")",
            "MMDeviceEnumerator, None",
            "Manager::RequestAsync",
            "SetMasterVolume",
            "SetMute(",
        ];
        // (file, marker, why)
        const ALLOWED: &[(&str, &str, &str)] = &[
            ("desktop.rs", "Command::new(\"osascript\")", "brings a window to the front; no sound or playback"),
            ("audio_devices.rs", "MMDeviceEnumerator, None", "takes Windows' notice that the default device changed; no other program's sound, and not built under tests"),
        ];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                if rel == "other_apps.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                // Each function's lines: from its `fn` line to the next one.
                let starts: Vec<usize> = (0..lines.len()).filter(|&i| is_fn(lines[i])).collect();
                for (i, line) in lines.iter().enumerate() {
                    let t = line.trim_start();
                    if t.starts_with("use ") || t.starts_with("//") {
                        continue;
                    }
                    for m in MARKERS {
                        if !line.contains(m) || ALLOWED.iter().any(|(f, w, _)| *f == rel && w == m) {
                            continue;
                        }
                        let from = starts.iter().rev().find(|&&s| s <= i).copied();
                        let to = starts.iter().find(|&&s| s > i).copied().unwrap_or(lines.len());
                        let asks = from.is_some_and(|f| lines[f..to].iter().any(|l| l.contains("other_apps::reachable()")));
                        if !asks {
                            bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "ask crate::other_apps::reachable() first in the function, so tests leave other programs alone:\n{}", bad.join("\n"));
    }

    fn is_fn(line: &str) -> bool {
        let t = line.trim_start();
        let t = t.strip_prefix("pub(crate) ").or_else(|| t.strip_prefix("pub(super) ")).or_else(|| t.strip_prefix("pub ")).unwrap_or(t);
        let t = t.strip_prefix("unsafe ").unwrap_or(t);
        t.starts_with("fn ")
    }
}

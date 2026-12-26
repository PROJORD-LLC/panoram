//! Real input on the computer: keys, clicks, scrolling, touch and pen, moving the pointer,
//! pressing buttons in other programs through accessibility, bringing windows forward, and
//! opening pages, folders and programs.
//!
//! Every function that does one of these asks [`allowed`] first; `tests::every_input_asks` fails
//! otherwise. Under `cargo test` it's false, so no test types, clicks or focuses anything on the
//! person's computer: the code acts as if the keyboard and mouse couldn't be reached. Tests of
//! what would be sent check the actions as values.

/// Whether Panoram may send real input or bring things forward on this computer. Never under
/// tests.
pub fn allowed() -> bool {
    !cfg!(test)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Calls that send input, focus windows or open things on the computer.
    const MARKERS: &[&str] = &[
        "Enigo::new(",
        "SendInput(",
        "SetCursorPos(",
        "InjectSyntheticPointerInput(",
        "CreateSyntheticPointerDevice(",
        "CGEventPost(",
        "XTestFake",
        "SetForegroundWindow(",
        "BringWindowToTop(",
        "\"DoAction\"",
        "cfstr(\"AXPress\")",
        "\"AXRaise\"",
        "UIInvokePattern>()",
        "\"xdotool\"",
        "\"ydotool\"",
        "\"wmctrl\"",
        "\"wtype\"",
        "ShellExecuteW(",
        "Command::new(\"explorer\")",
        "Command::new(\"open\")",
        "Command::new(\"xdg-open\")",
        "Command::new(opener)",
    ];

    /// (file, marker or "*" for any, why it needs no gate)
    const ALLOWED: &[(&str, &str, &str)] = &[
        ("link.rs", "SetForegroundWindow(", "brings Panoram's own window forward when it's opened again"),
        ("tray.rs", "SetForegroundWindow(", "Panoram's own tray menu, which Windows needs in front to close it"),
        ("widgets/checkout.rs", "SetForegroundWindow(", "Panoram's own checkout window, shown when the person asks to pay"),
        ("door.rs", "*", "the door's own test lists the names it looks for"),
        ("child.rs", "*", "its own test lists the calls that start programs, these among them"),
        ("tester/events.rs", "Command::new(\"open\")", "real_launch, a test run only by hand (--ignored), opens TextEdit to check that a real launch becomes an event"),
    ];

    /// The lines with a marker that sit in a function that doesn't ask, in this file's text.
    fn ungated(rel: &str, text: &str) -> Vec<String> {
        let lines: Vec<&str> = text.lines().collect();
        let starts: Vec<usize> = (0..lines.len()).filter(|&i| is_fn(lines[i])).collect();
        let mut bad = vec![];
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            if t.starts_with("use ") || t.starts_with("//") {
                continue;
            }
            for m in MARKERS {
                if !line.contains(m) || ALLOWED.iter().any(|(f, w, _)| *f == rel && (w == m || *w == "*")) {
                    continue;
                }
                let from = starts.iter().rev().find(|&&s| s <= i).copied();
                let to = starts.iter().find(|&&s| s > i).copied().unwrap_or(lines.len());
                if !from.is_some_and(|f| lines[f..to].iter().any(|l| l.contains("input_gate::allowed()"))) {
                    bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                }
            }
        }
        bad
    }

    fn is_fn(line: &str) -> bool {
        let t = line.trim_start();
        let t = t.strip_prefix("pub(crate) ").or_else(|| t.strip_prefix("pub(super) ")).or_else(|| t.strip_prefix("pub ")).unwrap_or(t);
        let t = t.strip_prefix("unsafe ").unwrap_or(t);
        let t = t.strip_prefix("extern \"system\" ").or_else(|| t.strip_prefix("extern \"C\" ")).unwrap_or(t);
        t.starts_with("fn ")
    }

    #[test]
    fn nothing_allowed_under_tests() {
        assert!(!super::allowed());
        assert!(crate::hands::Hands::new().is_err(), "no keyboard or mouse under tests");
    }

    /// Each line that sends input, focuses a window or opens something sits in a function that
    /// asks `input_gate::allowed()`.
    #[test]
    fn every_input_asks() {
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
                if rel == "input_gate.rs" {
                    continue;
                }
                bad.extend(ungated(&rel, &std::fs::read_to_string(&p).unwrap()));
            }
        }
        assert!(bad.is_empty(), "ask crate::input_gate::allowed() first in the function, so tests send no input:\n{}", bad.join("\n"));
    }

    /// The scan catches a function that sends input without asking, and passes one that asks.
    #[test]
    fn the_scan_catches_a_gap() {
        let open = "fn press() {\n    let e = Enigo::new(&settings);\n}\n";
        assert_eq!(ungated("x.rs", open).len(), 1);
        let shut = "fn press() {\n    if !crate::input_gate::allowed() {\n        return;\n    }\n    let e = Enigo::new(&settings);\n}\nfn other() {\n    SendInput(1);\n}\n";
        assert_eq!(ungated("x.rs", shut), vec!["x.rs:8: SendInput(1);".to_string()], "the gate counts only in its own function");
    }
}

//! Finding a sentence's code in Panoram and its fingerprint. build.rs uses this same file to
//! fingerprint the code as it is when Panoram is built, so Panoram knows at run time which of the
//! open model's sentences were written for the code it runs.

use sha2::{Digest, Sha256};

/// The code from the first line containing `start` to the end of the block it opens, without
/// comment lines. training/describe/code.py `code_of` is the same: change both together.
pub fn code_of(text: &str, start: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let first = lines.iter().position(|l| l.contains(start))?;
    let (mut depth, mut opened, mut in_str) = (0i64, false, false);
    let mut out = Vec::new();
    for line in &lines[first..] {
        let c: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            if in_str {
                if ch == '\\' {
                    i += 1;
                } else if ch == '"' {
                    in_str = false;
                }
            } else if ch == '/' && c.get(i + 1) == Some(&'/') {
                break;
            } else if ch == '"' {
                in_str = true;
            } else if ch == '\'' {
                if c.get(i + 1) == Some(&'\\') {
                    i += 2;
                    while i < c.len() && c[i] != '\'' {
                        i += 1;
                    }
                } else if c.get(i + 2) == Some(&'\'') {
                    i += 2;
                }
            } else if ch == '{' {
                depth += 1;
                opened = true;
            } else if ch == '}' {
                depth -= 1;
            }
            i += 1;
        }
        if !line.trim_start().starts_with("//") {
            out.push(*line);
        }
        if (opened && depth <= 0) || (!opened && line.trim_end().ends_with(';')) {
            break;
        }
    }
    Some(out.join("\n"))
}

/// The fingerprint of a sentence's code: its sources, in order, joined by a blank line.
pub fn code_sha256(sources: &[(String, String)], read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let parts: Option<Vec<String>> = sources.iter().map(|(file, start)| code_of(&read(file)?, start)).collect();
    Some(Sha256::digest(parts?.join("\n\n").as_bytes()).iter().map(|b| format!("{b:02x}")).collect())
}

/// The key a list of sources is looked up by in the fingerprints build.rs made (`CODE_NOW`).
pub fn sources_key(sources: &[(String, String)]) -> String {
    sources.iter().map(|(file, start)| format!("{file}\u{1f}{start}")).collect::<Vec<_>>().join("\u{1e}")
}

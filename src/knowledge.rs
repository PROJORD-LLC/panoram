//! Topic notes for the action model, added to a command only when it mentions the topic.
//!
//! Each file in `knowledge/` starts with a small header:
//!
//! ```text
//! ---
//! triggers: draw*, sketch*, ms paint, picture of
//! attach: open_windows
//! ---
//! The note itself.
//! ```
//!
//! `triggers` are words or phrases matched against what the user asked (whole words; a trailing
//! `*` matches any ending, so `draw*` covers drawing and drawn). `attach` names live context to
//! add alongside the note (`open_windows`, `chrome_profiles`). Notes cost nothing when no trigger
//! matches, which keeps the always-sent instructions short. To add a topic, add a file here and
//! to [`FILES`].

const FILES: &[(&str, &str)] = &[
    ("apps", include_str!("../knowledge/apps.md")),
    ("windows", include_str!("../knowledge/windows.md")),
    ("browsers", include_str!("../knowledge/browsers.md")),
    ("drawing", include_str!("../knowledge/drawing.md")),
    ("illustrator", include_str!("../knowledge/illustrator.md")),
    ("games", include_str!("../knowledge/games.md")),
];

struct Note {
    name: &'static str,
    triggers: Vec<&'static str>,
    attach: Vec<&'static str>,
    /// Apps whose window in front also brings this note, whatever was said.
    apps: Vec<&'static str>,
    body: &'static str,
}

fn parse(name: &'static str, text: &'static str) -> Note {
    let mut note = Note { name, triggers: vec![], attach: vec![], apps: vec![], body: text.trim() };
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                let list = |v: &'static str| v.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
                if let Some(v) = line.trim().strip_prefix("triggers:") {
                    note.triggers = list(v);
                } else if let Some(v) = line.trim().strip_prefix("attach:") {
                    note.attach = list(v);
                } else if let Some(v) = line.trim().strip_prefix("apps:") {
                    note.apps = list(v);
                }
            }
            note.body = rest[end + 4..].trim();
        }
    }
    note
}

/// Lowercase words separated by single spaces, padded with spaces for whole-word matching.
fn normalize(text: &str) -> String {
    let words: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '+' { c } else { ' ' })
        .collect();
    format!(" {} ", words.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn matches(norm: &str, trigger: &str) -> bool {
    match trigger.strip_suffix('*') {
        Some(stem) => norm.contains(&format!(" {}", normalize(stem).trim())),
        None => norm.contains(&normalize(trigger)),
    }
}

/// Whether `note` applies: one of its triggers is in what was said, or its app is in front.
fn applies(note: &Note, norm: &str, front: &str) -> bool {
    note.triggers.iter().any(|t| matches(norm, t)) || note.apps.iter().any(|a| matches(front, a))
}

/// The notes as `--dump-request` gives them (projord-ai/training/projord_ai/prompt.py picks them per request
/// the way [`notes_with`] does), with `checks`: what [`topics_for`] gives for a few requests, so
/// the trainer can tell its matching is still the same.
pub(crate) fn dump() -> serde_json::Value {
    let notes: Vec<serde_json::Value> = FILES
        .iter()
        .map(|(n, t)| {
            let note = parse(n, t);
            serde_json::json!({ "name": note.name, "triggers": note.triggers, "apps": note.apps, "attach": note.attach, "body": note.body })
        })
        .collect();
    let probes = [
        ("draw a cat in paint", ""),
        ("open chrome and go to youtube", ""),
        ("switch to the other window", ""),
        ("make it bigger", "Adobe Illustrator"),
        ("play the next level", ""),
        ("open notes open notes", "gedit"),
        ("drawn sketches c++", "Firefox"),
    ];
    let checks: Vec<serde_json::Value> =
        probes.iter().map(|(t, f)| serde_json::json!({ "asked": t, "front": f, "topics": topics_for(t, f) })).collect();
    serde_json::json!({ "notes": notes, "checks": checks })
}

/// The names of the notes whose triggers appear in `text`, or whose app (`apps:`) is `front_app`.
pub fn topics_for(text: &str, front_app: &str) -> Vec<&'static str> {
    let norm = normalize(text);
    let front = normalize(front_app);
    FILES
        .iter()
        .map(|(n, t)| parse(n, t))
        .filter(|n| applies(n, &norm, &front))
        .map(|n| n.name)
        .collect()
}

/// The notes (and their live context) relevant to `text`, as prompt text; empty if none apply.
pub fn notes_for(text: &str, front_app: &str) -> String {
    notes_with(text, front_app, &|a| match a {
        "open_windows" => Some(crate::desktop::open_windows()),
        "chrome_profiles" => chrome_profiles(),
        _ => None,
    })
}

/// [`notes_for`], with the live context (`open_windows`, `chrome_profiles`) from `live` instead
/// of this computer: the task set (taskset.rs) gives its own made-up windows.
pub fn notes_with(text: &str, front_app: &str, live: &dyn Fn(&str) -> Option<String>) -> String {
    let norm = normalize(text);
    let front = normalize(front_app);
    let mut out = String::new();
    let mut attached: Vec<&str> = vec![];
    for (name, t) in FILES {
        let note = parse(name, t);
        if !applies(&note, &norm, &front) {
            continue;
        }
        out.push_str(&format!("<notes topic=\"{}\">\n{}\n</notes>\n", note.name, note.body));
        for a in note.attach {
            if attached.contains(&a) {
                continue;
            }
            attached.push(a);
            let Some(live) = live(a) else { continue };
            out.push_str(&format!("<{a}>\n{live}\n</{a}>\n"));
        }
    }
    out
}

/// Chrome's profiles from its `Local State` file: one name per line. Emails are added only where
/// two profiles share a name, so they can be told apart.
fn chrome_profiles() -> Option<String> {
    let base = if cfg!(windows) {
        dirs::data_local_dir()?.join("Google/Chrome/User Data")
    } else if cfg!(target_os = "macos") {
        dirs::home_dir()?.join("Library/Application Support/Google/Chrome")
    } else {
        dirs::config_dir()?.join("google-chrome")
    };
    let text = std::fs::read_to_string(base.join("Local State")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let cache = v["profile"]["info_cache"].as_object()?;
    let names: Vec<(String, String)> = cache
        .values()
        .map(|p| {
            (
                p["name"].as_str().unwrap_or("").trim().to_string(),
                p["user_name"].as_str().unwrap_or("").trim().to_string(),
            )
        })
        .filter(|(n, _)| !n.is_empty())
        .collect();
    if names.is_empty() {
        return None;
    }
    let lines: Vec<String> = names
        .iter()
        .map(|(n, email)| {
            let dup = names.iter().filter(|(m, _)| m == n).count() > 1;
            if dup && !email.is_empty() {
                format!("- {n} ({email})")
            } else {
                format!("- {n}")
            }
        })
        .collect();
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::topics_for;

    #[test]
    fn picks_topics_by_keyword() {
        assert_eq!(topics_for("Open MS Paint", ""), ["apps", "windows", "drawing"]);
        assert_eq!(topics_for("Open Chrome", ""), ["windows", "browsers"]);
        assert_eq!(topics_for("switch to my work profile in chrome", ""), ["windows", "browsers"]);
        assert_eq!(topics_for("draw a duck with shading", ""), ["drawing"]);
        assert_eq!(topics_for("Sketching a cat", ""), ["drawing"]);
        assert!(topics_for("scroll down a little", "").is_empty());
        assert!(topics_for("what does this error say", "").is_empty());
        // Whole words only: "start" is not inside "restart", "art" is not inside "start".
        assert!(!topics_for("restarting", "").contains(&"windows"));
        assert!(!topics_for("start", "").contains(&"drawing"));
        // An app note also comes with any command while that app is in front.
        assert!(topics_for("center the big star", "Adobe Illustrator 2027").contains(&"illustrator"));
        assert!(!topics_for("center the big star", "Notepad").contains(&"illustrator"));
        assert!(topics_for("draw the zodiac signs", "").contains(&"drawing"));
    }
}

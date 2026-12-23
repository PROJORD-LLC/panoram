//! Tool descriptions written by the open model from each tool's own code (projord-ai,
//! `training/describe`), kept in `descriptions/<tool>.json`. Nothing in them is written by Claude:
//! the open model gets the owner's instruction and the code, nothing else, and the owner may edit
//! one when approving it.
//!
//! One replaces the tool's built-in description when the task set showed it does better
//! (`"use": true`) or the owner approved it in the Gate panel, and not once the owner rejected it.
//! Pano's fact sentence replaces the built-in one in about.rs the same way: when Pano answered
//! every question the task set asks about the tool rightly with it (`"fact_use": true`), or the
//! owner approved it, and only for the code it was written from (owner's decisions, Dec 22,
//! 2026). The test below fails when the code behind a description or fact sentence in use changes,
//! so it's written again from the new code.
//!
//! Fact sentences about things that aren't one tool (such as which models Projord's AI uses) are
//! kept the same way in `descriptions/subjects/<subject>.json` (projord-ai `describe.subjects`)
//! and used by the same rule ([`subject_fact`]).
//!
//! Lines the acting AI reads that aren't a tool's description (a refusal a tool call gets back, a
//! line of its instructions) are kept in `descriptions/messages/<message>.json` (projord-ai
//! `python -m steer write message`) and used once the owner approved them ([`message`]).

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// FILES: each descriptions/<tool>.json, by tool name; SUBJECT_FILES: each
// descriptions/subjects/<subject>.json, by subject; MESSAGE_FILES: each
// descriptions/messages/<message>.json, by message (build.rs).
include!(concat!(env!("OUT_DIR"), "/descriptions.rs"));

struct Entry {
    tool: String,
    description: String,
    used: bool,
    sources: Vec<(String, String)>,
    code_sha256: String,
    /// Pano's fact sentence, when it's in use for this code (passed its questions, or approved).
    fact: Option<String>,
}

fn entries() -> &'static [Entry] {
    static ALL: OnceLock<Vec<Entry>> = OnceLock::new();
    ALL.get_or_init(|| {
        FILES
            .iter()
            .filter_map(|(tool, text)| {
                let v: Value = serde_json::from_str(text).ok()?;
                Some(Entry {
                    tool: tool.to_string(),
                    description: v["description"].as_str()?.trim().to_string(),
                    // Chosen by the task set, or approved by the owner in the Gate panel.
                    used: (v["use"] == true || v["approved"] == true) && v["rejected"] != true,
                    sources: sources_of(&v)?,
                    code_sha256: v["code_sha256"].as_str().unwrap_or_default().to_string(),
                    fact: used_fact(&v),
                })
            })
            .collect()
    })
}

/// A subject's fact sentence (`descriptions/subjects/<subject>.json`).
struct SubjectEntry {
    subject: String,
    sources: Vec<(String, String)>,
    code_sha256: String,
    /// In use for this code (passed its questions, or approved), as for a tool's.
    fact: Option<String>,
}

fn subject_entries() -> &'static [SubjectEntry] {
    static ALL: OnceLock<Vec<SubjectEntry>> = OnceLock::new();
    ALL.get_or_init(|| {
        SUBJECT_FILES
            .iter()
            .filter_map(|(subject, text)| {
                let v: Value = serde_json::from_str(text).ok()?;
                Some(SubjectEntry {
                    subject: subject.to_string(),
                    sources: sources_of(&v)?,
                    code_sha256: v["code_sha256"].as_str().unwrap_or_default().to_string(),
                    fact: used_fact(&v),
                })
            })
            .collect()
    })
}

fn sources_of(v: &Value) -> Option<Vec<(String, String)>> {
    Some(
        v["sources"]
            .as_array()?
            .iter()
            .filter_map(|s| Some((s["file"].as_str()?.to_string(), s["start"].as_str()?.to_string())))
            .collect(),
    )
}

/// Descriptions and fact sentences on trial, for `--task-check` only (the describe script scoring
/// a candidate).
static TRIAL: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
static FACT_TRIAL: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Reads candidates on trial from the JSON files `PANORAM_DESCRIPTIONS` and `PANORAM_FACTS` name
/// ({tool: text}).
pub fn trial_from_env() {
    for (var, slot) in [("PANORAM_DESCRIPTIONS", &TRIAL), ("PANORAM_FACTS", &FACT_TRIAL)] {
        let Some(path) = std::env::var_os(var) else { continue };
        let map: HashMap<String, String> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if let Ok(mut t) = slot.lock() {
            *t = Some(map);
        }
    }
}

/// The description to send for `tool`: a candidate on trial, else the open model's once the
/// task set chose it, else None (the built-in one stays).
pub fn get(tool: &str) -> Option<String> {
    if let Some(d) = TRIAL.lock().ok().and_then(|t| t.as_ref().and_then(|m| m.get(tool).cloned())) {
        return Some(d);
    }
    entries().iter().find(|e| e.tool == tool && e.used && !e.description.is_empty()).map(|e| e.description.clone())
}

/// A file's fact sentence, if it passed every question the task set asks Pano about the tool
/// (`fact_use`) or the owner approved it, the owner hasn't rejected it, and it was written from
/// the code the file describes (so new code puts the built-in sentence back until a new one passes).
fn used_fact(v: &Value) -> Option<String> {
    let fact = v["fact"].as_str()?.trim();
    let same_code = v["fact_code_sha256"].as_str().is_some_and(|f| Some(f) == v["code_sha256"].as_str());
    let chosen = v["fact_use"] == true || v["fact_approved"] == true;
    (chosen && v["fact_rejected"] != true && same_code && !fact.is_empty()).then(|| fact.to_string())
}

/// Pano's fact sentence about `tool` in place of the built-in one (about.rs): one on trial, else
/// the open model's once it's in use.
pub fn fact(tool: &str) -> Option<String> {
    if let Some(f) = FACT_TRIAL.lock().ok().and_then(|t| t.as_ref().and_then(|m| m.get(tool).cloned())) {
        return Some(f);
    }
    entries().iter().find(|e| e.tool == tool).and_then(|e| e.fact.clone())
}

/// Pano's fact sentence about `subject` (such as "projord_ai") in place of the built-in one
/// (about.rs): one on trial (`PANORAM_FACTS`, by subject), else the open model's once it's in use,
/// by the same rule as a tool's ([`used_fact`]).
pub fn subject_fact(subject: &str) -> Option<String> {
    if let Some(f) = FACT_TRIAL.lock().ok().and_then(|t| t.as_ref().and_then(|m| m.get(subject).cloned())) {
        return Some(f);
    }
    subject_entries().iter().find(|e| e.subject == subject).and_then(|e| e.fact.clone())
}

/// A line the AI reads in place of the built-in one (`descriptions/messages/<message>.json`): the
/// open model's, once the owner approved it. A test fails when an approved one's code changes, so
/// it's written again from the new code.
pub fn message(name: &str) -> Option<String> {
    MESSAGE_FILES
        .iter()
        .filter(|(n, _)| *n == name)
        .find_map(|(_, text)| used_message(&serde_json::from_str(text).ok()?))
}

/// A message file's text when the owner approved it and hasn't rejected it.
fn used_message(v: &Value) -> Option<String> {
    let text = v["text"].as_str()?.trim();
    (v["approved"] == true && v["rejected"] != true && !text.is_empty()).then(|| text.to_string())
}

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

/// The fingerprint of a description's code: its sources, in order, joined by a blank line.
pub fn code_sha256(sources: &[(String, String)], read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let parts: Option<Vec<String>> = sources.iter().map(|(file, start)| code_of(&read(file)?, start)).collect();
    Some(Sha256::digest(parts?.join("\n\n").as_bytes()).iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_block_without_comments() {
        let src = "fn a() {}\n// about b\nfn b(x: &str) {\n    // inside\n    let s = \"}{\";\n    let c = '{';\n    if x.is_empty() { return; }\n}\nfn c() {}\n";
        assert_eq!(code_of(src, "fn b(").unwrap(), "fn b(x: &str) {\n    let s = \"}{\";\n    let c = '{';\n    if x.is_empty() { return; }\n}");
        assert_eq!(code_of("const X: u8 = 1;\nconst Y: u8 = 2;\n", "const X").unwrap(), "const X: u8 = 1;");
        assert_eq!(code_of(src, "fn missing("), None);
    }

    #[test]
    fn a_fact_counts_once_it_passed_or_was_approved_for_this_code() {
        let v = |approved: bool, fact_code: &str| {
            serde_json::json!({ "fact": "Opens a page.", "fact_approved": approved, "fact_code_sha256": fact_code, "code_sha256": "abc" })
        };
        assert_eq!(used_fact(&v(true, "abc")).as_deref(), Some("Opens a page."));
        assert_eq!(used_fact(&v(false, "abc")), None);
        assert_eq!(used_fact(&v(true, "old")), None);
        // Passed every question about the tool: used without the owner, until they reject it.
        let mut passed = v(false, "abc");
        passed["fact_use"] = true.into();
        assert_eq!(used_fact(&passed).as_deref(), Some("Opens a page."));
        passed["fact_rejected"] = true.into();
        assert_eq!(used_fact(&passed), None);
        let mut rejected = v(true, "abc");
        rejected["fact_rejected"] = true.into();
        assert_eq!(used_fact(&rejected), None);
    }

    /// A subject's fact sentence in use, whose code changed: it may be wrong now. One not in use
    /// is left alone (the built-in sentence is used), and is written again by `--changed`.
    #[test]
    fn subject_facts_match_their_code() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let stale: Vec<&str> = subject_entries()
            .iter()
            .filter(|e| e.fact.is_some())
            .filter(|e| code_sha256(&e.sources, |f| std::fs::read_to_string(root.join(f)).ok()).as_deref() != Some(e.code_sha256.as_str()))
            .map(|e| e.subject.as_str())
            .collect();
        assert!(
            stale.is_empty(),
            "\nThe code behind Pano's sentences about {stale:?} changed.\n\
             Write them again from the new code (projord-ai): cd training && .venv\\Scripts\\python.exe -m describe.subjects --changed\n"
        );
    }

    /// An approved message whose code changed: it may be wrong now.
    #[test]
    fn messages_match_their_code() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let stale: Vec<&str> = MESSAGE_FILES
            .iter()
            .filter(|(_, text)| {
                let v: Value = serde_json::from_str(text).unwrap();
                used_message(&v).is_some()
                    && code_sha256(&sources_of(&v).unwrap(), |f| std::fs::read_to_string(root.join(f)).ok()).as_deref() != v["code_sha256"].as_str()
            })
            .map(|(n, _)| *n)
            .collect();
        assert!(
            stale.is_empty(),
            "\nThe code behind these lines the AI reads changed: {stale:?}.\n\
             Write them again from the new code (projord-ai): cd training && .venv\\Scripts\\python.exe -m steer write message --changed\n"
        );
    }

    #[test]
    fn a_message_counts_once_the_owner_approved_it() {
        let v = |approved: bool, rejected: bool| serde_json::json!({ "message": "m", "text": " A line. ", "approved": approved, "rejected": rejected });
        assert_eq!(used_message(&v(true, false)).as_deref(), Some("A line."));
        assert_eq!(used_message(&v(false, false)), None);
        assert_eq!(used_message(&v(true, true)), None);
        assert_eq!(message("no_such_message"), None);
    }

    #[test]
    fn a_subject_file_reads_like_a_tool_file() {
        let v = serde_json::json!({ "subject": "projord_ai", "sources": [{ "file": "src/projord.rs", "start": "fn a(" }],
            "code_sha256": "abc", "fact": "A sentence.", "fact_code_sha256": "abc", "fact_use": true });
        assert_eq!(sources_of(&v), Some(vec![("src/projord.rs".to_string(), "fn a(".to_string())]));
        assert_eq!(used_fact(&v).as_deref(), Some("A sentence."));
        assert_eq!(subject_fact("no_such_subject"), None);
    }

    /// A described tool's code changed: its description or fact sentence in use may be wrong now.
    /// One not in use is left alone (the built-in text is used), and is written again by
    /// `--changed`, as for a subject.
    #[test]
    fn descriptions_match_their_code() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let stale: Vec<&str> = entries()
            .iter()
            .filter(|e| e.used || e.fact.is_some())
            .filter(|e| code_sha256(&e.sources, |f| std::fs::read_to_string(root.join(f)).ok()).as_deref() != Some(e.code_sha256.as_str()))
            .map(|e| e.tool.as_str())
            .collect();
        assert!(
            stale.is_empty(),
            "\nThe code behind these tools' descriptions changed: {stale:?}.\n\
             Write them again from the new code (projord-ai): cd training && .venv\\Scripts\\python.exe -m describe --changed\n"
        );
    }
}

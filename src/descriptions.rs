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
//! 2026).
//!
//! Every one of these is used only while it was written for the code Panoram runs: its
//! `code_sha256` is the fingerprint build.rs takes of its sources in this build ([`fresh`]).
//! Otherwise Panoram uses its built-in text, or leaves the sentence out, until the open model
//! writes a new one and Gate publishes it. Releases never wait on that writing (owner, Dec 28,
//! 2026); the tests check that a sentence written for other code is never used.
//!
//! Fact sentences about things that aren't one tool (such as which models Projord's AI uses) are
//! kept the same way in `descriptions/subjects/<subject>.json` (projord-ai `describe.subjects`)
//! and used by the same rule ([`subject_fact`]).
//!
//! Lines the acting AI reads that aren't a tool's description (a refusal a tool call gets back, a
//! line of its instructions) are kept in `descriptions/messages/<message>.json` (projord-ai
//! `python -m steer write message`) and used once the owner approved them ([`message`]), by the
//! same rule.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

mod code;
pub use code::{code_of, code_sha256};

// FILES: each descriptions/<tool>.json, by tool name; SUBJECT_FILES: each
// descriptions/subjects/<subject>.json, by subject; MESSAGE_FILES: each
// descriptions/messages/<message>.json, by message; CODE_NOW: the fingerprint of each sentence's
// code in this build, by its sources (build.rs).
include!(concat!(env!("OUT_DIR"), "/descriptions.rs"));

/// The fingerprint of `sources`' code as it is in this build, when its code was found.
pub fn code_now(sources: &[(String, String)]) -> Option<&'static str> {
    let key = code::sources_key(sources);
    CODE_NOW.iter().find(|(k, _)| *k == key).map(|(_, sha)| *sha)
}

/// Whether a sentence written for the code with fingerprint `written_for` was written for the
/// code in this build. Every sentence of the open model Panoram uses passes this first.
pub fn fresh(sources: &[(String, String)], written_for: Option<&str>) -> bool {
    !sources.is_empty() && written_for.is_some_and(|w| code_now(sources) == Some(w))
}

/// The sources a sentence file names ({"sources": [{"file", "start"}]}).
pub fn sources_in(v: &Value) -> Vec<(String, String)> {
    sources_of(v).unwrap_or_default()
}

struct Entry {
    tool: String,
    description: String,
    used: bool,
    /// Written for the code in this build ([`fresh`]).
    fresh: bool,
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
                let sources = sources_of(&v)?;
                Some(Entry {
                    tool: tool.to_string(),
                    fresh: fresh(&sources, v["code_sha256"].as_str()),
                    description: v["description"].as_str()?.trim().to_string(),
                    // Chosen by the task set, or approved by the owner in the Gate panel.
                    used: (v["use"] == true || v["approved"] == true) && v["rejected"] != true,
                    fact: used_fact(&v),
                })
            })
            .collect()
    })
}

/// A subject's fact sentence (`descriptions/subjects/<subject>.json`).
struct SubjectEntry {
    subject: String,
    /// Written for the code in this build ([`fresh`]).
    fresh: bool,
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
                let sources = sources_of(&v)?;
                Some(SubjectEntry {
                    subject: subject.to_string(),
                    fresh: fresh(&sources, v["code_sha256"].as_str()),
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
/// task set chose it and while it was written for this build's code, else None (the built-in one
/// stays).
pub fn get(tool: &str) -> Option<String> {
    if let Some(d) = TRIAL.lock().ok().and_then(|t| t.as_ref().and_then(|m| m.get(tool).cloned())) {
        return Some(d);
    }
    entries().iter().find(|e| e.tool == tool && e.used && e.fresh && !e.description.is_empty()).map(|e| e.description.clone())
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
/// the open model's once it's in use, while it was written for this build's code.
pub fn fact(tool: &str) -> Option<String> {
    if let Some(f) = FACT_TRIAL.lock().ok().and_then(|t| t.as_ref().and_then(|m| m.get(tool).cloned())) {
        return Some(f);
    }
    entries().iter().find(|e| e.tool == tool && e.fresh).and_then(|e| e.fact.clone())
}

/// Pano's fact sentence about `subject` (such as "projord_ai") in place of the built-in one
/// (about.rs): one on trial (`PANORAM_FACTS`, by subject), else the open model's once it's in use,
/// by the same rule as a tool's ([`used_fact`], [`fresh`]).
pub fn subject_fact(subject: &str) -> Option<String> {
    if let Some(f) = FACT_TRIAL.lock().ok().and_then(|t| t.as_ref().and_then(|m| m.get(subject).cloned())) {
        return Some(f);
    }
    subject_entries().iter().find(|e| e.subject == subject && e.fresh).and_then(|e| e.fact.clone())
}

/// A line the AI reads in place of the built-in one (`descriptions/messages/<message>.json`): the
/// open model's, once the owner approved it, while it was written for this build's code.
pub fn message(name: &str) -> Option<String> {
    MESSAGE_FILES.iter().filter(|(n, _)| *n == name).find_map(|(_, text)| {
        let v: Value = serde_json::from_str(text).ok()?;
        fresh(&sources_in(&v), v["code_sha256"].as_str()).then(|| used_message(&v)).flatten()
    })
}

/// A message file's text when the owner approved it and hasn't rejected it.
fn used_message(v: &Value) -> Option<String> {
    let text = v["text"].as_str()?.trim();
    (v["approved"] == true && v["rejected"] != true && !text.is_empty()).then(|| text.to_string())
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

    /// Whether a sentence file was written for its code as it is in this checkout, read from the
    /// files themselves rather than build.rs's fingerprints.
    fn written_for_code_here(v: &Value) -> bool {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let src = sources_in(v);
        !src.is_empty() && code_sha256(&src, |f| std::fs::read_to_string(root.join(f)).ok()).as_deref() == v["code_sha256"].as_str()
    }

    fn all_files() -> impl Iterator<Item = (&'static str, &'static str, Value)> {
        FILES
            .iter()
            .map(|(n, t)| ("tool", *n, t))
            .chain(SUBJECT_FILES.iter().map(|(n, t)| ("subject", *n, t)))
            .chain(MESSAGE_FILES.iter().map(|(n, t)| ("message", *n, t)))
            .map(|(kind, n, t)| (kind, n, serde_json::from_str(t).unwrap()))
    }

    /// Nothing written for other code reaches users: every description, fact sentence and line
    /// the AI reads that Panoram would use was written for its code as it is now. One written for
    /// other code is left out (the built-in text is used, or none) until a new one is published,
    /// so releases never wait on the writing (owner, Dec 28, 2026).
    #[test]
    fn only_sentences_written_for_this_code_are_used() {
        let mut used_stale = Vec::new();
        for (kind, name, v) in all_files() {
            if written_for_code_here(&v) {
                continue;
            }
            let used = match kind {
                "tool" => get(name).is_some() || fact(name).is_some(),
                "subject" => subject_fact(name).is_some(),
                _ => message(name).is_some(),
            };
            if used {
                used_stale.push(format!("{kind} {name}"));
            }
        }
        assert!(used_stale.is_empty(), "sentences written for other code would be used: {used_stale:?}");
    }

    /// build.rs's fingerprints are those of the code in this checkout, so the check above holds in
    /// the program too.
    #[test]
    fn build_fingerprints_match_the_code() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for (kind, name, v) in all_files() {
            let src = sources_in(&v);
            if src.is_empty() {
                continue;
            }
            let here = code_sha256(&src, |f| std::fs::read_to_string(root.join(f)).ok());
            assert_eq!(code_now(&src), here.as_deref(), "{kind} {name}: build.rs fingerprinted other code");
        }
    }

    #[test]
    fn a_sentence_is_fresh_only_for_the_code_it_was_written_for() {
        let (tool, text) = FILES.first().expect("at least one description");
        let v: Value = serde_json::from_str(text).unwrap();
        let src = sources_in(&v);
        let now = code_now(&src).map(str::to_string);
        if let Some(now) = &now {
            assert!(fresh(&src, Some(now)), "{tool}");
        }
        assert!(!fresh(&src, Some("written for other code")), "{tool}");
        assert!(!fresh(&src, None), "{tool}");
        assert!(!fresh(&[], now.as_deref()));
        assert!(!fresh(&[("src/no_such_file.rs".into(), "fn a(".into())], now.as_deref()));
    }
}

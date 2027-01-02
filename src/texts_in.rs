//! Texts that came in, read when the user asks (calls-messages-plan.md section 4, "Hear incoming
//! texts"): the [`TOOL`] for the main model. Only from notifications, never another app's
//! stored messages.
//!
//! - **Mac:** the texts and iMessages Messages showed in Notification Center, from the
//!   notification database (macOS asks the user once to give Panoram Full Disk Access; without
//!   it the AI is told what to ask for). Read at the moment the user asks, nothing kept.
//! - **Windows and Linux:** texts reach a computer only through the phone, so they're read there
//!   once Panoram runs on phones.

use serde_json::{json, Value};

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "text_read";
pub const UNWRITTEN: &str = "(description not written yet)";

/// At most this many texts reach the AI at once.
const MOST: usize = 10;

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": { "from": { "type": "string", "description": "Only texts from this person, as the user named them" } }
    })
}

/// One text as its notification showed it.
#[derive(Debug, PartialEq)]
pub struct Text {
    pub from: String,
    pub body: String,
}

/// The text_read tool.
pub fn run(input: &Value) -> Result<String, String> {
    if !crate::people::allowed() {
        return Err(crate::people::OFF.into());
    }
    let from = input.get("from").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let texts = recent()?;
    Ok(for_model(&only_from(texts, from), from))
}

fn only_from(texts: Vec<Text>, from: Option<&str>) -> Vec<Text> {
    let Some(from) = from.map(str::to_lowercase) else { return texts.into_iter().take(MOST).collect() };
    texts.into_iter().filter(|t| from.split_whitespace().all(|w| t.from.to_lowercase().contains(w))).take(MOST).collect()
}

fn for_model(texts: &[Text], from: Option<&str>) -> String {
    if texts.is_empty() {
        return match from {
            Some(f) => format!("No texts from {f} are showing in Notification Center."),
            None => "No texts are showing in Notification Center.".into(),
        };
    }
    let mut out = String::from("Texts showing in Notification Center, newest first:\n");
    for t in texts {
        out.push_str(&format!("- {}: {}\n", t.from, t.body));
    }
    out
}

/// What `plutil -p` prints for one notification: its sender (`titl`) and words (`body`).
pub fn parse_printed(printed: &str) -> Option<Text> {
    let field = |key: &str| {
        printed.lines().find_map(|l| {
            let rest = l.trim().strip_prefix(&format!("\"{key}\" => \""))?;
            Some(rest.strip_suffix('"').unwrap_or(rest).replace("\\\"", "\"").replace("\\n", " "))
        })
    };
    Some(Text { from: field("titl")?, body: field("body").unwrap_or_default() })
}

#[cfg(target_os = "macos")]
fn database() -> Option<std::path::PathBuf> {
    let home = crate::user_dirs::home_dir()?;
    // macOS 15 and later keep it here; earlier ones under the user's temporary folder.
    let new = home.join("Library/Group Containers/group.com.apple.usernoted/db2/db");
    if new.exists() {
        return Some(new);
    }
    let out = crate::child::command("getconf").arg("DARWIN_USER_DIR").output().ok()?;
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let old = std::path::PathBuf::from(dir).join("com.apple.notificationcenter/db2/db");
    old.exists().then_some(old)
}

/// The Messages notifications in Notification Center, newest first.
#[cfg(target_os = "macos")]
fn recent() -> Result<Vec<Text>, String> {
    use std::io::Write;
    const NEED_ACCESS: &str = "Panoram can't read the notifications: it needs Full Disk Access (System Settings, Privacy & Security, Full Disk Access). Ask the user to turn it on for Panoram.";
    let db = database().ok_or(NEED_ACCESS)?;
    let query = "select hex(r.data) from record r join app a on r.app_id = a.app_id where a.identifier = 'com.apple.MobileSMS' order by r.delivered_date desc limit 50;";
    let out = crate::child::command("sqlite3").arg("-readonly").arg(&db).arg(query).output().map_err(|e| format!("The notifications couldn't be read: {e}"))?;
    if !out.status.success() {
        return Err(NEED_ACCESS.into());
    }
    let mut texts = vec![];
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some(bytes) = unhex(line.trim()) else { continue };
        let Ok(mut plutil) = crate::child::command("plutil").args(["-p", "-"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn() else { continue };
        if let Some(mut stdin) = plutil.stdin.take() {
            let _ = stdin.write_all(&bytes);
        }
        let Ok(printed) = plutil.wait_with_output() else { continue };
        if let Some(t) = parse_printed(&String::from_utf8_lossy(&printed.stdout)) {
            texts.push(t);
        }
    }
    Ok(texts)
}

#[cfg(not(target_os = "macos"))]
fn recent() -> Result<Vec<Text>, String> {
    Err("Texts reach this computer only through the user's phone, so they'll be read there once Panoram runs on phones.".into())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_printed_notification() {
        let printed = "{\n  \"app\" => \"com.apple.MobileSMS\"\n  \"req\" => {\n    \"body\" => \"Running \\\"late\\\", there in 10\"\n    \"titl\" => \"Sara Lee\"\n  }\n}\n";
        assert_eq!(parse_printed(printed), Some(Text { from: "Sara Lee".into(), body: "Running \"late\", there in 10".into() }));
        assert_eq!(parse_printed("{\n}\n"), None);
    }

    #[test]
    fn only_the_named_persons_texts() {
        let t = |f: &str| Text { from: f.into(), body: "hi".into() };
        let got = only_from(vec![t("Sara Lee"), t("Sam"), t("sara")], Some("Sara"));
        assert_eq!(got.len(), 2);
        assert!(for_model(&[], Some("Priya")).contains("No texts from Priya"));
        assert_eq!(unhex("6869"), Some(b"hi".to_vec()));
    }
}

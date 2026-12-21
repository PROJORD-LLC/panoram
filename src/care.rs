//! The rest of what the window did, by voice (plan part M): sending this session's log when
//! something went wrong, deleting your data (after a spoken yes), opening the lessons folder,
//! and what this session has cost. The window carries out sending and deleting (main.rs), since
//! it holds the settings.

use std::sync::Mutex;

/// Something only the window can carry out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    SendLog,
    DeleteData,
}

static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());

pub fn queue(r: Request) {
    if let Ok(mut q) = REQUESTS.lock() {
        q.push(r);
    }
}

pub fn take_requests() -> Vec<Request> {
    REQUESTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "would", "you", "now", "ok", "okay", "just",
        "so", "um", "uh", "the", "a", "me",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What was asked for, if it's one of these.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    SendLog,
    DeleteData,
    Lessons,
    Spending,
}

pub fn ask(text: &str) -> Option<Ask> {
    let p = phrase(text);
    let p = p.as_str();
    if matches!(
        p,
        "send log" | "send my log" | "send logs" | "send your log" | "send log to projord" | "report problem"
            | "report bug" | "report this" | "report that" | "something went wrong send log"
            | "send what happened" | "report issue" | "send bug report"
    ) {
        return Some(Ask::SendLog);
    }
    if matches!(
        p,
        "delete my data" | "delete data" | "delete all my data" | "erase my data" | "forget my data"
            | "delete my usage data" | "delete everything you sent" | "forget everything you sent"
    ) {
        return Some(Ask::DeleteData);
    }
    if matches!(
        p,
        "show my lessons" | "show lessons" | "open lessons" | "open my lessons" | "lessons" | "my lessons"
            | "what have you learned" | "what did you learn" | "show what you learned" | "open lessons folder"
    ) {
        return Some(Ask::Lessons);
    }
    if matches!(
        p,
        "how much have i spent" | "how much did i spend" | "how much has this cost" | "how much did this cost"
            | "what have i spent" | "spending" | "how much am i spending" | "what's this costing"
            | "what is this costing" | "cost" | "costs" | "usage" | "how much have i used"
    ) {
        return Some(Ask::Spending);
    }
    None
}

/// The question before deleting.
pub const DELETE_QUESTION: &str = "This deletes what this computer sent to Projord: what I heard, whether your commands worked, logs you sent and lessons I learned, and turns off sharing usage data. Your agreement to the terms is kept, and Training Program recordings are separate. Should I delete it?";
pub const DELETE_CANCELLED: &str = "Okay, nothing was deleted.";
pub const SENDING_LOG: &str = "Sending this session's log to Projord: what I heard, what I did and the names of the windows I worked in. Never screenshots, audio or your key.";

/// A clear yes to deleting.
pub fn confirms_delete(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "yes delete it" | "yes delete" | "delete it" | "yes delete my data" | "yes delete everything"
            | "yes go ahead" | "yes please delete it" | "yes do it" | "delete" | "yes" | "yeah" | "yep" | "yes please"
            | "sure" | "go ahead" | "please do" | "do it" | "yes i'm sure" | "i'm sure" | "yeah delete it" | "yeah go ahead"
            | "go ahead delete it" | "sure delete it"
    )
}

/// What this session has cost so far.
pub fn spending_line() -> String {
    let t = crate::usage::totals();
    if t.requests == 0 {
        return "Nothing yet this session.".to_string();
    }
    let asks = if t.requests == 1 { "1 request".to_string() } else { format!("{} requests", t.requests) };
    match t.usd {
        Some(usd) if usd == 0.0 => format!("This session: {asks}, free (a model on this computer)."),
        Some(usd) => format!(
            "This session: {asks}, about {}. An estimate: your bill from the service is the real figure.",
            crate::usage::dollars(usd)
        ),
        None => format!("This session: {asks}. I don't know the prices for this model, so I can't add up the cost."),
    }
}

/// Opens the lessons folder: one plain file per app.
pub fn open_lessons() -> String {
    let dir = crate::lessons::dir();
    let _ = std::fs::create_dir_all(&dir);
    crate::connect::open_page(&dir.to_string_lossy());
    "I've opened the lessons folder: one file per app, with what I learned from your corrections. Delete a file to make me forget that app's lessons.".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_the_asks() {
        assert_eq!(ask("Pano, send my log."), Some(Ask::SendLog));
        assert_eq!(ask("Delete my data."), Some(Ask::DeleteData));
        assert_eq!(ask("Show me my lessons"), Some(Ask::Lessons));
        assert_eq!(ask("How much have I spent?"), Some(Ask::Spending));
        assert_eq!(ask("Delete this file"), None);
        assert_eq!(ask("Send an email to Sam"), None);
        assert!(confirms_delete("Yes, delete it."));
        assert!(confirms_delete("Yeah, go ahead."));
        assert!(confirms_delete("Sure."));
        assert!(!confirms_delete("Actually, no, keep it."));
        assert!(!confirms_delete("No."));
        assert!(!confirms_delete("Wait, what does that delete?"));
    }
}

//! The chat by voice (plan part M): "show the chat" puts the last few things said, yours and
//! Pano's, in the bar; "earlier" goes further back. Only what's kept in memory this session.

use crate::ui_state::{Entry, Kind};

/// How many messages one page shows.
const PAGE: usize = 4;
/// Longer messages are cut to this many characters.
const LONGEST: usize = 160;

fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "you", "now", "ok", "okay", "just", "me",
        "the", "our", "my",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// "Show the chat", "what did I say?", "chat history".
pub fn wants_chat(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "show chat" | "chat" | "chat history" | "show chat history" | "open chat" | "conversation"
            | "show conversation" | "what did i say" | "what did we say" | "what have we said"
            | "what was i saying" | "show messages" | "messages" | "show what we said" | "history"
    )
}

/// "Earlier", "show more", "before that": the page before, right after the chat was shown.
pub fn wants_earlier(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "earlier" | "show earlier" | "more" | "show more" | "before that" | "go back" | "further back"
            | "back" | "older" | "older messages" | "earlier messages" | "scroll up"
    )
}

fn cut(text: &str) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= LONGEST {
        return t;
    }
    let mut out: String = t.chars().take(LONGEST).collect();
    if let Some(i) = out.rfind(' ') {
        out.truncate(i);
    }
    out.push('\u{2026}');
    out
}

/// Page `page` (0 = the newest) of what was said, oldest first, or `None` past the start.
pub fn page(log: &[Entry], page: usize) -> Option<String> {
    let said: Vec<&Entry> = log.iter().filter(|e| matches!(e.kind, Kind::User | Kind::Assistant)).collect();
    if said.is_empty() {
        return (page == 0).then(|| "Nothing's been said yet.".to_string());
    }
    let end = said.len().checked_sub(page * PAGE).filter(|e| *e > 0)?;
    let start = end.saturating_sub(PAGE);
    let mut lines: Vec<String> = said[start..end]
        .iter()
        .map(|e| {
            let who = if e.kind == Kind::User { "You" } else { "Pano" };
            format!("\u{2022} {who}, {}: {}", e.at.format("%-I:%M %p"), cut(&e.text))
        })
        .collect();
    if start > 0 {
        lines.push("I can go further back if you'd like.".to_string());
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: Kind, text: &str) -> Entry {
        Entry { kind, text: text.into(), at: chrono::Local::now() }
    }

    #[test]
    fn pages_back_through_what_was_said() {
        assert!(wants_chat("Show me the chat."));
        assert!(wants_chat("Pano, what did I say?"));
        assert!(!wants_chat("Open the chat in Discord"));
        assert!(wants_earlier("Earlier."));
        let mut log = vec![entry(Kind::Event, "Started")];
        for i in 0..6 {
            log.push(entry(Kind::User, &format!("question {i}")));
            log.push(entry(Kind::Assistant, &format!("answer {i}")));
        }
        let first = page(&log, 0).unwrap();
        assert!(first.contains("question 4") && first.contains("answer 5") && !first.contains("question 3"), "{first}");
        assert!(first.contains("further back"));
        let third = page(&log, 2).unwrap();
        assert!(third.contains("question 0") && !third.contains("further back"), "{third}");
        assert!(page(&log, 3).is_none());
        assert_eq!(page(&[], 0).as_deref(), Some("Nothing's been said yet."));
        assert!(cut(&"word ".repeat(80)).ends_with('\u{2026}'));
    }
}

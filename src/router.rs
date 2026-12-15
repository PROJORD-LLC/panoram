//! Tier 2 "Ears" intent router: blind (text-only) classification of each transcribed utterance.
//! It never sees the screen. It decides whether what was just said is meant for the assistant.

use crate::config::RunSettings;
use crate::llm;
use anyhow::Result;

#[derive(Debug, Clone)]
pub enum Intent {
    /// The user asked the assistant to do or answer something. Holds a cleaned-up request.
    Command(String),
    /// The user wants the current action halted.
    Stop,
    /// Background speech, talking to someone else, filler, TV, etc.
    Ignore,
}

const SYSTEM: &str = r#"You are the intent router for a hands-free voice assistant that operates the user's Windows PC.
A microphone is always on, so you hear everything near the computer: the user talking to the assistant, but also phone calls, conversations with other people, videos, music and thinking out loud. You cannot see the screen.

For the NEW utterance, decide:
- "command": the user is asking the assistant to do something on the computer, or asking a question about what is on the screen ("open Spotify", "scroll down", "what does this error say", "reply yes to that"). Also use it for a correction or follow-up to the current or most recent task ("no, the other tab", "yes, send it", "do that again").
- "stop": the user wants the assistant to stop or cancel what it is doing right now.
- "ignore": anything not directed at the assistant, or too fragmentary to act on.

Speech is cut into utterances at pauses, so one request can arrive in pieces. <unfinished_earlier> lists recent pieces you ignored because they were incomplete on their own (oldest first). If the new utterance continues or completes them ("open Spotify and" then "play my liked songs"), join them and judge the whole thing as one request. If the new utterance is unrelated, ignore those pieces.

When unsure, lean towards "ignore" unless the utterance (joined with any pieces it continues) is clearly an instruction to a computer.
The transcript comes from speech recognition and may contain mistakes. Infer the intended words.

Reply with only a JSON object, no other text:
{"intent": "command" | "stop" | "ignore", "request": "<for command: the request rewritten as one clear, self-contained instruction that folds in any needed context from the recent transcript; otherwise empty>"}"#;

pub fn classify(
    s: &RunSettings,
    recent: &[String],
    unfinished: &[String],
    utterance: &str,
    running_task: Option<&str>,
    last_task: Option<&(String, String)>,
) -> Result<Intent> {
    let mut user = String::new();
    user.push_str("<recent_transcript>\n");
    if recent.is_empty() {
        user.push_str("(none)\n");
    }
    for r in recent {
        user.push_str("- ");
        user.push_str(r);
        user.push('\n');
    }
    user.push_str("</recent_transcript>\n");
    if !unfinished.is_empty() {
        user.push_str("<unfinished_earlier>\n");
        for u in unfinished {
            user.push_str("- ");
            user.push_str(u);
            user.push('\n');
        }
        user.push_str("</unfinished_earlier>\n");
    }
    match running_task {
        Some(t) => user.push_str(&format!("<assistant_state>busy with: {t}</assistant_state>\n")),
        None => user.push_str("<assistant_state>idle</assistant_state>\n"),
    }
    if let Some((req, result)) = last_task {
        user.push_str(&format!(
            "<most_recent_task>\nrequest: {req}\nassistant replied: {result}\n</most_recent_task>\n"
        ));
    }
    user.push_str(&format!("<new_utterance>{utterance}</new_utterance>"));

    let reply = llm::complete_text(s, &s.router_model, SYSTEM, &user)?;
    let Some(v) = llm::extract_json_object(&reply) else {
        return Ok(Intent::Ignore);
    };
    let request = v["request"].as_str().unwrap_or("").trim().to_string();
    Ok(match v["intent"].as_str().unwrap_or("ignore") {
        "command" if !request.is_empty() => Intent::Command(request),
        "command" => Intent::Command(utterance.to_string()),
        "stop" => Intent::Stop,
        _ => Intent::Ignore,
    })
}

/// Local, zero-latency check for "stop"-style interruptions, so halting never waits on the network.
pub fn is_stop_phrase(text: &str) -> bool {
    let norm: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' { c } else { ' ' })
        .collect();
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    // Any burst made only of emergency words: "stop stop stop", "no no wait", "cancel cancel".
    const URGENT: &[&str] = &["stop", "wait", "cancel", "abort", "halt", "freeze", "no", "please", "now"];
    if words.iter().all(|w| URGENT.contains(w)) && words.iter().any(|w| *w != "no" && *w != "please" && *w != "now") {
        return true;
    }
    if words.len() > 4 {
        return false;
    }
    let joined = words.join(" ");
    const PHRASES: &[&str] = &[
        "stop", "stop it", "stop that", "stop stop", "stop now", "please stop", "cancel",
        "cancel that", "cancel it", "abort", "never mind", "nevermind", "hold on", "wait stop",
        "no stop", "halt", "pause", "freeze", "no no", "no no no", "wait wait", "hold it",
        "stop right there", "that's enough", "thats enough", "quit it",
    ];
    PHRASES.contains(&joined.as_str()) || (words[0] == "stop" && words.len() <= 2)
}

#[cfg(test)]
mod tests {
    use super::is_stop_phrase;

    #[test]
    fn emergency_words() {
        for t in ["Stop!", "stop stop stop", "Wait.", "No, no, no!", "Cancel that.", "Freeze", "Never mind.", "Stop, please."] {
            assert!(is_stop_phrase(t), "{t}");
        }
        for t in ["No.", "Stop the music in Spotify and open my email", "Wait for the page to load", "Please open Chrome"] {
            assert!(!is_stop_phrase(t), "{t}");
        }
    }
}

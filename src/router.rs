//! Tier 2 "Ears" intent router: blind (text-only) classification of each transcribed utterance.
//! It never sees the screen. It decides whether what was just said is meant for the assistant.

use crate::config::RunSettings;
use crate::llm;
use anyhow::Result;

#[derive(Debug, Clone)]
pub enum Intent {
    /// The user asked the assistant to do or answer something. Holds a cleaned-up request, and
    /// whether it's quick (a step or two on what's on screen), so Auto can use the fast model.
    Command(String, bool),
    /// The user wants the current action halted.
    Stop,
    /// The user is talking to the assistant itself, not asking for a task ("hi Pano", "I'm Sam",
    /// "testing"). Holds a short reply.
    Chat(String),
    /// Background speech, talking to someone else, filler, TV, etc.
    Ignore,
}

const SYSTEM: &str = r#"You are the intent router for a hands-free voice assistant that operates the user's computer.
A microphone is always on, so you hear everything near the computer: the user talking to the assistant, but also phone calls, conversations with other people, videos, music and thinking out loud. You cannot see the screen.
The assistant is called Pano (speech recognition may write it as "Piano", "Pono", "Panno" or "Panorama").

For the NEW utterance, decide:
- "command": the user is asking the assistant to do something on the computer, or asking a question about what is on the screen ("open Spotify", "scroll down", "what does this error say", "reply yes to that"). Also use it for a correction or follow-up to the current or most recent task ("no, the other tab", "yes, send it", "do that again", "a little more", "more", "keep going"). A short follow-up right after a task is almost always for the assistant: rewrite it as the full instruction, e.g. "scroll down a little more".
- "stop": the user wants the assistant to stop or cancel what it is doing right now.
- "chat": the user is talking to the assistant itself, not asking for anything on the computer: greeting it or saying its name ("hi Pano"), introducing themselves ("I'm Sam"), checking it can hear them ("testing", "can you hear me?"), thanking it, or asking about it ("what can you do?"). Only when it's clearly meant for the assistant: a greeting or thanks said to someone else is "ignore". Never use "chat" for anything that asks for something on the computer, even said casually.
- "ignore": anything not directed at the assistant, or too fragmentary to act on.

When you rewrite a command, add only the context needed to understand it on its own: which app, window or document, and what "it", "that" or "again" refer to. Keep the user's own words for what to make or change. Don't add details, designs, methods or interpretations they didn't say, even ones suggested by the assistant's last reply: "clean it up a little" after a drawing becomes "clean up the drawing in Illustrator a little", not a list of specific changes.

The assistant can also fill a spreadsheet from a data file, undo its last fill, save a fill as a named job and run a saved job. "Undo that", "save that as the weekly orders job" and "run the weekly job" are requests to the assistant itself: keep the user's words ("Undo the last thing you did", "Save that as the weekly orders job") and don't turn them into steps in an app, such as Ctrl+Z or Save As.

Speech is cut into utterances at pauses, so one request can arrive in pieces. <unfinished_earlier> lists recent pieces you ignored because they were incomplete on their own (oldest first). If the new utterance continues or completes them ("open Spotify and" then "play my liked songs"), join them and judge the whole thing as one request. If the new utterance is unrelated, ignore those pieces.

When the assistant is busy, a new "command" replaces what it is doing. So while busy, use "ignore" for an utterance that only names a step the busy task already includes (busy with "scroll YouTube Shorts" and the utterance is "open Chrome"), and for anything that sounds like it comes from the computer's own speakers (a video, an ad, a game) rather than from the user. Use "command" when the user clearly asks for something different, or corrects the task.

When unsure, lean towards "ignore" unless the utterance (joined with any pieces it continues) is clearly an instruction to a computer.
The transcript comes from speech recognition and may contain mistakes. Infer the intended words.

For a command, also judge its effort. "quick": one or two direct steps on what is likely already on screen, or opening something by name ("open Spotify", "scroll down", "click Reply", "pause the video", "close this tab", "type hello"). "complex": several steps, writing or making something, finding information, filling forms, anything in an unfamiliar or specialised app, anything that needs judgement, playing a game, or a correction of a task that went wrong. When unsure, use "complex".

Reply with only a JSON object, no other text:
{"intent": "command" | "stop" | "chat" | "ignore", "effort": "quick" | "complex" (for command; otherwise empty), "request": "<for command: the request rewritten as one clear, self-contained instruction that folds in any needed context from the recent transcript; otherwise empty>", "reply": "<for chat: what Pano says back, as Pano, in one or two short, warm sentences; otherwise empty. Pano works the computer by voice: it opens apps, clicks, types, scrolls, fills spreadsheets and plays games. For \"testing\", say you can hear them. Use their name if they gave it.>"}"#;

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
    let quick = v["effort"].as_str() == Some("quick");
    Ok(match v["intent"].as_str().unwrap_or("ignore") {
        "command" if !request.is_empty() => Intent::Command(request, quick),
        "command" => Intent::Command(utterance.to_string(), quick),
        "stop" => Intent::Stop,
        "chat" => match v["reply"].as_str().map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => Intent::Chat(r.to_string()),
            None => Intent::Ignore,
        },
        _ => Intent::Ignore,
    })
}

/// Local, zero-latency check for a plain spoken command ("open Chrome", "scroll down", "please
/// click the first result"). Those skip the router's network call entirely; anything less
/// obvious still goes to the router. Returns the command without any polite lead-in.
pub fn obvious_command(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches(['.', '!']).trim();
    if t.ends_with('?') || t.ends_with(',') || t.ends_with("...") || t.ends_with('…') || crate::ears::sounds_unfinished(t) {
        return None;
    }
    let lower = t.to_lowercase();
    let mut rest = lower.as_str();
    for lead in ["hey panoram", "hey pano", "panoram", "pano", "okay", "ok", "please", "can you", "could you", "now"] {
        if let Some(r) = rest.strip_prefix(lead) {
            if r.is_empty() || r.starts_with([' ', ',']) {
                rest = r.trim_start_matches([' ', ',']);
            }
        }
    }
    let words: Vec<&str> = rest
        .split(|c: char| c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() < 2 || words.len() > 25 {
        return None;
    }
    let verb = words[0].trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
    const VERBS: &[&str] = &[
        "open", "close", "click", "double-click", "right-click", "scroll", "type", "search",
        "go", "switch", "play", "pause", "press", "select", "copy", "paste", "minimize",
        "maximize", "launch", "start", "find", "navigate", "refresh", "reload", "mute",
        "unmute", "save", "undo", "redo", "zoom", "send", "reply", "skip", "highlight", "drag",
        "exit", "quit", "visit", "google",
    ];
    if !VERBS.contains(&verb) {
        return None;
    }
    // Keep the user's own wording (and capitalization) after any lead-in.
    let skip = t.len() - rest.len();
    let cmd = t.get(skip..).unwrap_or(t).trim();
    let mut c = cmd.chars();
    let first = c.next()?;
    Some(first.to_uppercase().chain(c).collect())
}

/// "More", "a little more", "again", "keep going", "a bit further": a short follow-up that only
/// makes sense as "repeat (or extend) what you just did". Checked locally right after a command.
pub fn is_follow_up(text: &str) -> bool {
    let norm: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.is_empty() || words.len() > 8 {
        return false;
    }
    const KEY: &[&str] = &["more", "again", "further", "farther", "going", "continue", "keep"];
    const FILLER: &[&str] = &[
        "a", "little", "bit", "lot", "more", "again", "further", "farther", "keep", "going",
        "continue", "do", "it", "that", "once", "one", "time", "some", "just", "please", "bit",
        "tiny", "few", "the", "same", "thing", "go", "yeah", "yes", "ok", "okay", "now",
        "even", "and", "much",
    ];
    words.iter().all(|w| FILLER.contains(w)) && words.iter().any(|w| KEY.contains(w))
}

/// "Turn on voice replies" / "be quiet": switches spoken replies on (`Some(true)`) or off
/// (`Some(false)`). Only short, whole phrases count, so a command such as "turn off voice chat in
/// Discord" still goes to the AI.
pub fn voice_toggle(text: &str) -> Option<bool> {
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &["hey", "panoram", "please", "can", "could", "you", "your", "the", "now", "ok", "okay"];
    let words: Vec<&str> = norm
        .split_whitespace()
        .filter(|w| !FILLER.contains(w))
        .collect();
    let phrase = words.join(" ");
    const ON: &[&str] = &[
        "turn on voice", "turn voice on", "turn on voice replies", "turn voice replies on",
        "voice on", "voice replies on", "enable voice", "enable voice replies", "talk to me",
        "talk back", "speak replies", "speak to me", "read replies out loud", "read replies aloud",
        "unmute yourself", "unmute voice", "start talking", "turn on speech", "turn on narrator",
    ];
    const OFF: &[&str] = &[
        "turn off voice", "turn voice off", "turn off voice replies", "turn voice replies off",
        "voice off", "voice replies off", "disable voice", "disable voice replies", "be quiet",
        "quiet", "quiet mode", "stop talking", "don't talk", "dont talk", "mute yourself",
        "mute voice", "shut up", "stop speaking", "no more talking", "turn off speech",
        "turn off narrator",
    ];
    if ON.contains(&phrase.as_str()) {
        Some(true)
    } else if OFF.contains(&phrase.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// "Disable the program", "turn yourself off", "stop listening": the user wants Panoram itself
/// off, as if they pressed Disable. Matched exactly (after filler words) so "turn off dark mode"
/// is still a command.
pub fn is_turn_off(text: &str) -> bool {
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &[
        "hey", "panoram", "panorama", "pano", "please", "can", "could", "would", "you", "the", "now", "ok", "okay", "so", "and", "just", "alright", "all", "right", "thanks", "thank",
    ];
    let words: Vec<&str> = norm.split_whitespace().filter(|w| !FILLER.contains(w)).collect();
    let phrase = words.join(" ");
    const OFF: &[&str] = &[
        "disable", "disable program", "disable yourself", "disable app", "disable assistant",
        "turn off", "turn yourself off", "turn off program", "turn program off", "turn off app",
        "turn off assistant", "turn it off", "shut down", "shut yourself down", "shut yourself off",
        "shut off", "switch off", "switch yourself off", "power off", "stop listening",
        "go to sleep", "sleep", "deactivate", "deactivate yourself", "turn off listening",
        "stop program", "close program", "exit program", "quit program",
    ];
    OFF.contains(&phrase.as_str())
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
    // Any burst made only of emergency words: "stop stop stop", "no no wait", "cancel cancel",
    // "oops", "wait, actually", "oh wait". (Followed by more, as in "actually, open Firefox", it's a
    // correction: a new command, which the router handles.)
    const URGENT: &[&str] = &[
        "stop", "wait", "cancel", "abort", "halt", "freeze", "oops", "whoops", "actually", "no", "oh", "please", "now",
    ];
    const SOFT: &[&str] = &["no", "oh", "please", "now"];
    if words.iter().all(|w| URGENT.contains(w)) && words.iter().any(|w| !SOFT.contains(w)) {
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
        "stop right there", "that's enough", "thats enough", "quit it", "hang on", "oh no", "one second",
        "not that", "that's wrong", "thats wrong", "my bad",
    ];
    PHRASES.contains(&joined.as_str()) || (words[0] == "stop" && words.len() <= 2)
}

/// Collapses a phrase repeated back to back into one copy: "Open Chrome. Open Chrome. Open
/// Chrome." → "Open Chrome.", "given the given the given the" → "given the". Speech recognition
/// sometimes loops like this, and people repeat themselves when they think they weren't heard;
/// either way it's one request. A cut-off last copy ("… Make him prett") is dropped too. A word
/// or two must repeat 3 times (so "very very good" stays) unless each copy is its own sentence.
/// Run the stop check first: "no no no" collapses to "no".
pub fn collapse_repeats(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let norm = |w: &str| -> String { w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let n_words: Vec<String> = words.iter().map(|w| norm(w)).collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let mut chosen = None;
        // The shortest unit that repeats: "Open Chrome." rather than "Open Chrome. Open Chrome."
        for n in 1..=12 {
            if i + 2 * n > words.len() {
                continue;
            }
            let block = &n_words[i..i + n];
            if block.iter().all(|w| w.is_empty()) {
                continue;
            }
            let mut k = 1;
            while i + (k + 1) * n <= words.len() && &n_words[i + k * n..i + (k + 1) * n] == block {
                k += 1;
            }
            let sentence = words[i + n - 1].ends_with(['.', '!', '?']);
            let need = if n <= 2 && !sentence { 3 } else { 2 };
            if k >= need {
                chosen = Some((n, k));
                break;
            }
        }
        match chosen {
            Some((n, k)) => {
                out.extend_from_slice(&words[i..i + n]);
                i += k * n;
                // A partial copy at the very end: the speaker (or the recognizer) was cut off.
                let rest = &n_words[i..];
                if !rest.is_empty() && rest.len() <= n {
                    let last = rest.len() - 1;
                    let matches = rest[..last] == n_words[i - n..i - n + last]
                        && n_words[i - n + last].starts_with(rest[last].as_str());
                    if matches {
                        i = words.len();
                    }
                }
            }
            None => {
                out.push(words[i]);
                i += 1;
            }
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::{collapse_repeats, is_stop_phrase, obvious_command};

    #[test]
    fn collapses_repeated_phrases() {
        assert_eq!(collapse_repeats("Open Chrome. Open Chrome. Open Chrome. Open Chrome."), "Open Chrome.");
        assert_eq!(
            collapse_repeats("Make him prettier. Make him prettier. Make him prettier. Make him prett"),
            "Make him prettier."
        );
        assert_eq!(collapse_repeats("given the given the given the given the"), "given the");
        assert_eq!(collapse_repeats("Open Chrome, open Chrome"), "Open Chrome, open Chrome");
        assert_eq!(collapse_repeats("that is very very good"), "that is very very good");
        assert_eq!(collapse_repeats("Scroll down. Scroll down."), "Scroll down.");
        assert_eq!(collapse_repeats("Open Spotify and play my liked songs"), "Open Spotify and play my liked songs");
        assert_eq!(collapse_repeats("Type hello hello hello world"), "Type hello world");
    }

    #[test]
    fn obvious_commands_skip_the_router() {
        assert_eq!(obvious_command("Open Chrome.").as_deref(), Some("Open Chrome"));
        for t in ["Little more. Little more.", "More.", "Again", "Keep going", "a bit further please", "Do it again"] {
            assert!(super::is_follow_up(t), "{t}");
        }
        for t in ["No more.", "I want more coffee", "Little Mark."] {
            assert!(!super::is_follow_up(t), "{t}");
        }
        assert_eq!(obvious_command("Please, scroll down").as_deref(), Some("Scroll down"));
        assert_eq!(obvious_command("hey Panoram, go to YouTube").as_deref(), Some("Go to YouTube"));
        for t in ["Open", "Open Spotify and", "I think we should open a bakery?", "Can we talk later", "So, click,", "Yes"] {
            assert_eq!(obvious_command(t), None, "{t}");
        }
    }

    #[test]
    fn emergency_words() {
        for t in [
            "Stop!", "stop stop stop", "Wait.", "No, no, no!", "Cancel that.", "Freeze", "Never mind.", "Stop, please.",
            "Oops.", "Whoops!", "Actually.", "Wait, actually.", "No, actually.", "Oh wait.", "Oh no.", "Hang on.", "Not that.",
        ] {
            assert!(is_stop_phrase(t), "{t}");
        }
        for t in [
            "No.", "Oh.", "Stop the music in Spotify and open my email", "Wait for the page to load", "Please open Chrome",
            "Actually, open Firefox instead.", "Oops, I meant the second tab.",
        ] {
            assert!(!is_stop_phrase(t), "{t}");
        }
    }
}

#[cfg(test)]
mod voice_toggle_tests {
    use super::{is_stop_phrase, voice_toggle};

    #[test]
    fn voice_replies_by_voice() {
        for t in ["Turn on voice replies.", "Panoram, talk to me", "Voice on!", "Please enable voice."] {
            assert_eq!(voice_toggle(t), Some(true), "{t}");
        }
        for t in ["Be quiet.", "Stop talking!", "Turn off voice replies", "Don’t talk.", "Mute yourself"] {
            assert_eq!(voice_toggle(t), Some(false), "{t}");
        }
        for t in ["Turn off voice chat in Discord", "Open Spotify", "Stop", "Talk to me about this email"] {
            assert_eq!(voice_toggle(t), None, "{t}");
        }
        // "Stop" alone still stops a task; "stop talking" only silences Panoram (checked first).
        assert!(is_stop_phrase("Stop"));
    }
}

#[cfg(test)]
mod turn_off_tests {
    use super::is_turn_off;

    #[test]
    fn turn_off_by_voice() {
        for t in ["Okay, disable the program.", "Disable Panoram", "Panorama, turn yourself off.", "Stop listening", "Go to sleep.", "Turn off."] {
            assert!(is_turn_off(t), "{t}");
        }
        for t in ["Turn off dark mode", "Disable the VPN", "Shut down the computer", "Turn off the lights in the game", "Stop"] {
            assert!(!is_turn_off(t), "{t}");
        }
    }
}

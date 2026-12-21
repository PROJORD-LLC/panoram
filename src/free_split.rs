//! Which AI does a task on the computer when Panoram's own free model (free_model.rs) is the AI
//! chosen (owner, Dec 21, 2026).
//!
//! The free model is small. It answers questions and understands what was said well enough, but
//! on longer tasks it guessed window ids, clicked a title bar's corner (closing Chrome and VS Code)
//! and opened Docker instead of Chrome. So it does only questions and simple one-step commands,
//! and everything else goes to a stronger model:
//!
//! | Set up | Questions, understanding | One-step commands | Longer tasks |
//! |---|---|---|---|
//! | Free model and an AI key | free model | the key's model | the key's model |
//! | Free model, signed in to Projord | free model | free model | Projord's AI |
//! | Free model only | free model | free model | Pano says it can't yet |
//!
//! One-step is decided here, by plain rules on the words ([`one_step`]), never by the small
//! model: the router's quick or complex only picks Projord's level. A one-step command on the free
//! model that fails or takes more than [`FREE_STEPS`] steps moves to Projord's AI, or stops with
//! [`NOT_ON_FREE`]. With connected services, the free model may read from one once (a calendar,
//! today's sales); anything that changes something goes to a stronger model the same way.

/// Who does a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doer {
    /// The AI as set up: anything but the free model, or the free model on a one-step command.
    Here,
    /// The person's own AI key's model.
    OwnKey,
    /// Projord's AI, counted against their Projord usage.
    Projord,
    /// Nothing able to: Pano says [`NOT_ON_FREE`] instead of trying.
    NotOnFree,
}

/// The one place that decides. `free`: the free model is the AI chosen. `simple`: [`simple`].
pub fn decide(free: bool, has_key: bool, signed_in: bool, simple: bool) -> Doer {
    match () {
        _ if !free => Doer::Here,
        _ if has_key => Doer::OwnKey,
        _ if simple => Doer::Here,
        _ if signed_in => Doer::Projord,
        _ => Doer::NotOnFree,
    }
}

/// Said instead of trying a longer task with only the free model, once for each such request.
pub const NOT_ON_FREE: &str = "That's more than I can do well on the free model yet. On it I can answer questions and do one thing at a time, like opening an app or scrolling. If you connect your own AI or sign in to your Projord account, I can take on longer tasks like this.";

/// A one-step command on the free model gets this many steps (each a look at the screen) to
/// finish, and no failed action.
pub const FREE_STEPS: usize = 3;

/// Told to the free model with a one-step command.
pub const FREE_NOTE: &str = "<one_step>This is a one-step command. Do it with one direct action where you can (open an app by name, a keyboard shortcut, a key, scrolling, typing), check the screenshot once, and finish. Don't do anything else.</one_step>\n";

/// Told to the free model when a connected service is involved.
pub const FREE_CONNECTOR_NOTE: &str = "Not done: on the free model, Panoram only reads from a connected service, once a request. Finish now and tell the user in one short sentence that this needs a stronger AI.";

/// What the free model may do on its own: a one-step command, or one look-up in a connected
/// service. Judged on the request as the router or the quick check rewrote it.
pub fn simple(request: &str) -> bool {
    one_step(request) || service_lookup(request)
}

/// Words that start a request but don't change it.
const LEADS: &[&str] = &["hey", "hi", "ok", "okay", "pano", "panno", "panoram", "panorama", "please", "can", "could", "would", "will", "you", "now", "just", "go", "ahead", "and"];
const TAILS: &[&str] = &["please", "for", "me", "now", "thanks", "thank", "you", "pano"];

/// Lower case words, without punctuation, lead-ins or a polite ending.
fn words(text: &str) -> Vec<String> {
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' || c == '-' || c == '+' { c } else { ' ' })
        .collect();
    let mut w: Vec<String> = norm.split_whitespace().map(str::to_string).collect();
    // "Go to YouTube" keeps its "go": only strip "go" in "go ahead".
    while let Some(first) = w.first() {
        let keep_go = first == "go" && w.get(1).is_some_and(|n| n != "ahead");
        if LEADS.contains(&first.as_str()) && !keep_go {
            w.remove(0);
        } else {
            break;
        }
    }
    while w.last().is_some_and(|l| TAILS.contains(&l.as_str())) {
        w.pop();
    }
    w
}

/// "Open Spotify", "scroll down a bit", "press enter", "pause the video", "type hello", "click
/// Reply": one direct action. Anything joined to more ("open Chrome and play a video"), closing
/// things (unsaved work is lost), moving windows, and clicking anything not named (a corner, "the
/// first result", "here") isn't.
pub fn one_step(request: &str) -> bool {
    // A follow-up ("a little more") is judged by the request it repeats.
    if let Some(rest) = request.split_once("(follow-up:") {
        return rest.1.split('"').nth(1).is_some_and(one_step);
    }
    // Several sentences, or steps joined, are more than one step.
    let t = request.trim().trim_end_matches(['.', '!']);
    if t.contains(['.', ';', '\n']) && !t.split_once(' ').is_some_and(|(v, _)| v.eq_ignore_ascii_case("type")) {
        return false;
    }
    let w = words(t);
    let Some(verb) = w.first().map(String::as_str) else { return false };
    let rest = &w[1..];
    let has = |x: &str| rest.iter().any(|r| r == x);
    let joined = ["and", "then", "after", "before", "until", "while", "also", "so"].iter().any(|j| has(j));
    // Typing is one step whatever the words are.
    if verb == "type" {
        return !rest.is_empty() && rest.len() <= 30 && !rest.iter().any(|r| r == "then");
    }
    if joined || w.len() > 8 {
        return false;
    }
    let only = |allowed: &[&str]| rest.iter().all(|r| allowed.contains(&r.as_str()));
    const HOW_MUCH: &[&str] = &["a", "bit", "little", "lot", "more", "some", "way", "the", "all", "to", "page", "of", "it", "this", "back", "again"];
    const MEDIA: &[&str] = &["the", "video", "music", "song", "track", "it", "this", "that", "podcast", "episode", "playback", "sound", "audio", "ad", "intro"];
    // Things a click mustn't be aimed at: places, not names.
    const PLACES: &[&str] = &[
        "here", "there", "it", "that", "this", "corner", "top", "bottom", "left", "right", "middle", "center", "centre", "x", "close", "first",
        "second", "third", "last", "result", "link", "image", "picture", "icon", "thing", "one", "title", "edge", "somewhere", "anywhere",
    ];
    match verb {
        "open" | "launch" | "start" | "run" => {
            !rest.is_empty() && rest.len() <= 4 && !rest.iter().any(|r| matches!(r.as_str(), "it" | "that" | "this" | "first" | "link" | "result" | "file" | "email" | "message"))
        }
        "switch" => rest.first().is_some_and(|r| r == "to") && (2..=4).contains(&rest.len()),
        "go" => matches!(rest.first().map(String::as_str), Some("to" | "back" | "forward")) && rest.len() <= 4,
        "scroll" => only(&[HOW_MUCH, &["up", "down", "left", "right", "top", "bottom"]].concat()),
        "page" => only(&["up", "down"]),
        "press" | "hit" => (1..=3).contains(&rest.len()),
        "pause" | "resume" | "mute" | "unmute" | "stop" => only(MEDIA),
        "play" => only(MEDIA),
        "skip" | "next" | "previous" => only(&[MEDIA, &["ahead", "forward", "back", "next", "previous", "one"]].concat()),
        "volume" => only(&["up", "down"]),
        "turn" => rest.iter().any(|r| r == "volume" || r == "sound") && only(&["the", "volume", "sound", "up", "down", "a", "bit", "little"]),
        "undo" | "redo" | "copy" | "paste" | "refresh" | "reload" | "minimize" | "maximize" | "save" | "print" => only(&["it", "this", "that", "the", "page", "window", "file", "all"]),
        "select" => only(&["all"]) && !rest.is_empty(),
        "zoom" => only(&["in", "out", "a", "bit", "little", "more"]) && !rest.is_empty(),
        "new" => only(&["tab", "window"]) && rest.len() == 1,
        "click" | "tap" | "double-click" => {
            let target: Vec<&str> = rest.iter().map(String::as_str).filter(|r| !matches!(*r, "on" | "the" | "button" | "tab" | "link")).collect();
            !target.is_empty() && target.len() <= 3 && !target.iter().any(|r| PLACES.contains(r))
        }
        _ => false,
    }
}

/// "What's on my calendar today?", "how much did we make on Stripe?": a question to a connected
/// service (or Projord's own), changing nothing. Judged on the words; the free model is held to
/// one call of a tool that only reads in any case (agent.rs).
pub fn service_lookup(request: &str) -> bool {
    lookup_words(request) && crate::connectors::names_service(request)
}

fn lookup_words(request: &str) -> bool {
    let w = words(request);
    const ASKS: &[&str] = &[
        "what", "what's", "whats", "how", "when", "who", "which", "where", "is", "are", "do", "does", "did", "any", "show", "list", "tell",
        "check", "look", "read", "find", "get",
    ];
    const CHANGES: &[&str] = &[
        "add", "create", "send", "delete", "remove", "cancel", "refund", "move", "schedule", "reschedule", "book", "post", "pay", "update",
        "change", "edit", "rename", "invite", "reply", "mark", "complete", "archive", "connect", "disconnect", "buy", "set", "write", "assign",
        "close", "transfer", "charge", "subscribe", "unsubscribe", "share", "upgrade", "downgrade", "and", "then",
    ];
    w.first().is_some_and(|f| ASKS.contains(&f.as_str())) && !w.iter().any(|x| CHANGES.contains(&x.as_str())) && w.len() <= 20
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_does_what() {
        // Not the free model: as before.
        for (k, s, simple) in [(false, false, false), (true, true, true), (false, true, false)] {
            assert_eq!(decide(false, k, s, simple), Doer::Here);
        }
        // A key: every task on it, even one-step ones; questions stay free (router.rs, ask.rs).
        assert_eq!(decide(true, true, false, true), Doer::OwnKey);
        assert_eq!(decide(true, true, true, false), Doer::OwnKey);
        // Signed in: one-step on the free model, the rest on Projord's AI.
        assert_eq!(decide(true, false, true, true), Doer::Here);
        assert_eq!(decide(true, false, true, false), Doer::Projord);
        // The free model only.
        assert_eq!(decide(true, false, false, true), Doer::Here);
        assert_eq!(decide(true, false, false, false), Doer::NotOnFree);
    }

    #[test]
    fn one_step_commands() {
        for t in [
            "Open Spotify", "Pano, open Chrome", "Launch Microsoft Paint", "Switch to Discord", "Go to YouTube", "Go back",
            "Scroll down", "Pano, scroll down a bit", "scroll up a little more", "Scroll to the bottom of the page", "Page down",
            "Press enter", "Hit escape", "Press Ctrl+S", "Pause the video", "Pause", "Resume the music", "Mute", "Play",
            "Next song", "Skip the ad", "Turn the volume up", "Undo", "Copy that", "Paste", "Refresh the page", "Select all",
            "Zoom in a bit", "New tab", "Type hello world", "Type Dear Sam, thanks for the notes. See you Monday.",
            "Click Reply", "Click the Send button", "Click on the Downloads tab",
            "Scroll down a little more (follow-up: repeat or continue the previous request, \"Scroll down\", a bit more)",
            "Minimize this window", "Save the file", "Please, scroll down",
        ] {
            assert!(one_step(t), "{t}");
        }
    }

    #[test]
    fn more_than_one_step() {
        for t in [
            // From the log of Dec 21: each went wrong on the free model.
            "Can you move here out of the way of the VS code thing?", "Open Chrome and play a YouTube video.", "Undo the last action you performed.",
            // Several steps, judgement, or closing things.
            "Open Spotify and play my liked songs", "Write an email to my landlord asking when the heater will be fixed",
            "Find me a cheap flight to Denver next weekend", "Fill this form in with my details", "Close this tab", "Close Chrome",
            "Quit Spotify", "Click the X", "Click the top right corner", "Click here", "Click the first result", "Click on it",
            "Drag the file to the desktop", "Play my liked songs", "Play the new Taylor Swift album", "Open the first link",
            "Move the window to the left", "Reply yes to that", "Send it", "Delete this email",
            "Open Chrome. Then go to Gmail.", "Scroll down until you find the comments", "Search for cheap flights",
            "Do that again (follow-up: repeat or continue the previous request, \"Open Chrome and go to Gmail\", a bit more)",
            "", "Open",
        ] {
            assert!(!one_step(t), "{t}");
        }
    }

    #[test]
    fn service_look_ups() {
        // Projord is always there; other services only when connected.
        assert!(service_lookup("What's my usage on Projord today?"));
        assert!(service_lookup("How much Projord usage do I have left"));
        assert!(!service_lookup("Buy the Pro plan on Projord"), "changes something");
        assert!(lookup_words("What's on my calendar today?"));
        assert!(lookup_words("How much did we make on Stripe today"));
        for t in ["Add milk to my Todoist list", "Cancel my 3pm on the calendar", "Refund the last Stripe charge", "What's due today and mark it done"] {
            assert!(!lookup_words(t), "{t}");
        }
    }
}

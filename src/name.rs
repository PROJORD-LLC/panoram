//! Pano's name. It's "Pano" unless the person renames it ("can I rename you?", "I'll call you
//! Max"). Pano never brings this up; it's there when asked. Kept in profile.json (profile.rs).
//!
//! Everything inside keeps "Pano": the AI's instructions, the phrases each command matches, the
//! chat history. The new name is turned into "Pano" where it's heard (`heard`) and back where
//! Pano's words are shown or spoken (`said`). "Pano" itself keeps working too, so a name the
//! speech model mishears can never lock anyone out.

/// The name Pano starts with.
pub const DEFAULT: &str = "Pano";

/// Asked when someone wants to rename Pano without saying the new name.
pub const WHAT_NAME: &str = "What would you like to call me?";

/// The name Pano goes by now.
pub fn get() -> String {
    custom().unwrap_or_else(|| DEFAULT.to_string())
}

/// The name the person gave Pano, if they renamed it.
pub fn custom() -> Option<String> {
    if cfg!(test) {
        return TEST_NAME.with(|n| n.borrow().clone());
    }
    crate::profile::pano_name()
}

/// Renames Pano; None (or "Pano") goes back to Pano.
pub fn set(name: Option<&str>) {
    let name = name.filter(|n| !n.eq_ignore_ascii_case(DEFAULT));
    if cfg!(test) {
        TEST_NAME.with(|n| *n.borrow_mut() = name.map(str::to_string));
        return;
    }
    crate::profile::set_pano_name(name);
}

// Tests rename Pano per thread, never in the real profile.json.
thread_local! {
    static TEST_NAME: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// For the speech model's hint (whisper.rs): " Max." once renamed, so the name is heard as said.
pub fn hint_word() -> String {
    custom().map(|n| format!(" {n}.")).unwrap_or_default()
}

/// Pano's words with its new name: "Pano" as a whole word ("Pano", "Pano's", never "Panoram")
/// becomes the name the person gave it.
pub fn said(text: &str) -> String {
    match custom() {
        Some(n) => replace_word(text, DEFAULT, &n),
        None => text.to_string(),
    }
}

fn replace_word(text: &str, word: &str, with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(word) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + word.len()..].chars().next();
        out.push_str(&rest[..at]);
        if before.is_some_and(char::is_alphanumeric) || after.is_some_and(char::is_alphanumeric) {
            out.push_str(word);
        } else {
            out.push_str(with);
        }
        rest = &rest[at + word.len()..];
    }
    out.push_str(rest);
    out
}

/// Words said before a name that don't change it: "hey Max", "okay Max".
const BEFORE_NAME: &[&str] = &["hey", "hi", "hello", "ok", "okay", "oh", "um", "uh", "yo", "so"];

/// The words of `text` with where each starts and ends.
fn spans(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        let part = c.is_alphanumeric() || c == '\'' || c == '\u{2019}' || c == '-';
        match (part && i < text.len(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                let w: String = text[s..i].to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
                out.push((s, i, w));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The new name's words, lowercase letters only.
fn name_words() -> Option<Vec<String>> {
    let n = custom()?;
    let w: Vec<String> = spans(&n).into_iter().map(|(_, _, w)| w).filter(|w| !w.is_empty()).collect();
    (!w.is_empty()).then_some(w)
}

/// Where the new name starts `text`, after any greeting: the byte range it takes.
fn leading(text: &str, name: &[String]) -> Option<(usize, usize)> {
    let words = spans(text);
    let mut i = 0;
    while i < 2 && i < words.len() && BEFORE_NAME.contains(&words[i].2.as_str()) {
        if words.get(i..i + name.len()).is_some_and(|ws| ws.iter().zip(name).all(|(a, b)| a.2 == *b)) {
            break;
        }
        i += 1;
    }
    let ws = words.get(i..i + name.len())?;
    ws.iter().zip(name).all(|(a, b)| a.2 == *b).then(|| (ws[0].0, ws[ws.len() - 1].1))
}

/// What the person said, with the new name as "Pano", so every command and the AI read it the
/// way they always have: "Max, open Chrome." is "Pano, open Chrome."; "Thanks, Max." is "Thanks,
/// Pano.". Only the name said first, alone, or last after a comma: "open Chrome" stays itself
/// even if Pano is called Chrome.
pub fn heard(text: &str) -> String {
    let Some(name) = name_words() else { return text.to_string() };
    let mut text = text.to_string();
    if let Some((s, e)) = leading(&text, &name) {
        text.replace_range(s..e, DEFAULT);
    }
    let words = spans(&text);
    if words.len() > name.len() {
        let tail = &words[words.len() - name.len()..];
        let comma = text[..tail[0].0].trim_end().ends_with(',');
        if comma && tail.iter().zip(&name).all(|(a, b)| a.2 == *b) {
            let (s, e) = (tail[0].0, tail[tail.len() - 1].1);
            text.replace_range(s..e, DEFAULT);
        }
    }
    text
}

/// What follows the new name when `text` starts with it ("Hey Max, open Chrome." gives "open
/// Chrome."), for waking (sleep.rs). None when it doesn't, or Pano wasn't renamed.
pub fn after_custom(text: &str) -> Option<String> {
    let name = name_words()?;
    let (_, e) = leading(text, &name)?;
    Some(text[e..].trim_start_matches(|c: char| !c.is_alphanumeric()).to_string())
}

/// Asked to rename Pano.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rename {
    /// "Can I rename you?": Pano asks for the name.
    Ask,
    /// "I'll call you Max": Pano checks the name back, then keeps it.
    To(String),
    /// "Go back to Pano".
    Back,
}

/// Lowercase words, without filler or Pano's name at the start.
fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let w: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).collect();
    let start = w.iter().take_while(|w| matches!(**w, "hey" | "hi" | "ok" | "okay" | "so" | "um" | "uh" | "pano" | "panno" | "please")).count();
    let mut p = w[start..].join(" ");
    for end in [" please", " now"] {
        if let Some(s) = p.strip_suffix(end) {
            p = s.to_string();
        }
    }
    p
}

/// What's said after `prefix` in `text`, as said (keeping the case the speech model gave).
fn rest_after<'a>(text: &'a str, prefix_words: usize) -> &'a str {
    let lead = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let skip = {
        let lower = text.to_lowercase();
        lower
            .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}'))
            .filter(|w| !w.is_empty())
            .take_while(|w| matches!(*w, "hey" | "hi" | "ok" | "okay" | "so" | "um" | "uh" | "pano" | "panno" | "please"))
            .count()
    };
    let words = spans(lead);
    match words.get(skip + prefix_words) {
        Some((s, _, _)) => &lead[*s..],
        None => "",
    }
}

const BACK: &[&str] = &[
    "change your name back", "change your name back to pano", "go back to pano", "go back to being pano", "back to pano",
    "go back to your old name", "go back to your original name", "go back to your real name", "use your old name",
    "use your original name", "use your real name", "reset your name", "call yourself pano again", "be pano again",
    "i'll call you pano again", "your name is pano again", "you're pano again", "i want pano back", "change it back to pano",
];

const ASK: &[&str] = &[
    "can i rename you", "could i rename you", "may i rename you", "i want to rename you", "i'd like to rename you",
    "let me rename you", "rename yourself", "can you rename yourself", "rename pano", "can i rename pano",
    "can i change your name", "could i change your name", "may i change your name", "i want to change your name",
    "i'd like to change your name", "change your name", "can you change your name", "can i give you a name",
    "can i give you a new name", "can i give you a different name", "i want to give you a new name",
    "i want to give you a different name", "i'd like to give you a new name", "can i call you something else",
    "could i call you something else", "can i call you something different", "i want to call you something else",
    "i'd like to call you something else", "can i pick a name for you", "can i pick a new name for you",
    "can i choose a name for you", "can i choose your name", "can i name you", "can i name you something else",
    "can you go by a different name", "can you go by another name", "can you have a different name",
    "can i change what i call you", "i want to name you", "i'd like to name you",
];

/// Said before the new name. `true`: the words are only about renaming, so an unclear name is
/// still a request to rename ("rename yourself to, um"). `false`: ordinary words ("can I call
/// you later") that count only with a name after them.
const TO: &[(&str, bool)] = &[
    ("change your name to", true), ("rename yourself to", true), ("rename you to", true), ("i'll rename you to", true),
    ("i want to rename you to", true), ("can i rename you to", true), ("i'd like to rename you to", true),
    ("rename pano to", true), ("change pano's name to", true), ("your new name is", true), ("your name is now", true),
    ("from now on your name is", true), ("i'm renaming you to", true), ("i'm renaming you", true),
    ("i'll call you", false), ("i will call you", false), ("i'm going to call you", false), ("i'm gonna call you", false),
    ("can i call you", false), ("could i call you", false), ("let me call you", false), ("i want to call you", false),
    ("i'd like to call you", false), ("from now on i'll call you", false), ("from now on you're", false),
    ("you're now called", false), ("you are now called", false), ("your name is", false), ("your name's", false),
    ("call yourself", false), ("i want you to go by", false), ("can you go by", false), ("i'm naming you", false),
    ("i'll name you", false), ("can i name you", false),
];

/// Names that would make commands ambiguous, or aren't names.
const NOT_NAMES: &[&str] = &["stop", "pause", "play", "clear", "cancel", "hey", "panoram", "panorama", "something", "anything"];

/// A name for Pano, tidied (profile.rs `clean`), or None.
pub fn clean(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_end_matches(|c: char| matches!(c, '.' | '!' | '?' | ','));
    let mut raw = raw.to_string();
    for end in [" please", " instead", " from now on", " now", " okay", " ok"] {
        if raw.to_lowercase().ends_with(end) {
            raw.truncate(raw.len() - end.len());
        }
    }
    let n = crate::profile::clean(&raw)?;
    let lower = n.to_lowercase();
    if NOT_NAMES.contains(&lower.as_str()) || n.split_whitespace().count() > 3 {
        return None;
    }
    Some(n)
}

/// "Can I rename you?", "I'll call you Max", "go back to Pano".
pub fn rename(text: &str) -> Option<Rename> {
    let p = phrase(text);
    if BACK.contains(&p.as_str()) {
        return Some(Rename::Back);
    }
    if ASK.contains(&p.as_str()) {
        return Some(Rename::Ask);
    }
    let mut sorted: Vec<&(&str, bool)> = TO.iter().collect();
    sorted.sort_by_key(|(t, _)| std::cmp::Reverse(t.len()));
    let (prefix, strong) = sorted.into_iter().find(|(t, _)| p.starts_with(&format!("{t} ")) || p == *t)?;
    let rest = rest_after(text, prefix.split(' ').count());
    match clean(rest) {
        Some(n) if n.eq_ignore_ascii_case(DEFAULT) => Some(Rename::Back),
        Some(n) => Some(Rename::To(n)),
        None if *strong => Some(Rename::Ask),
        None => None,
    }
}

/// The name in an answer to "What would you like to call me?": "Max", "How about Max?", "Call
/// you Max", "Let's go with Max".
pub fn answer(text: &str) -> Option<String> {
    const PREFIXES: &[&str] = &[
        "how about", "what about", "let's go with", "lets go with", "let's do", "go with", "i'll call you", "i will call you",
        "i want to call you", "i'd like to call you", "call you", "your name is", "your name's", "your new name is", "you're",
        "you are", "it's", "it is", "maybe", "i think", "let's say", "name you", "call yourself", "i'd say", "just",
    ];
    let p = phrase(text);
    let mut sorted = PREFIXES.to_vec();
    sorted.sort_by_key(|t| std::cmp::Reverse(t.len()));
    match sorted.iter().find(|t| p.starts_with(&format!("{t} "))) {
        Some(t) => clean(rest_after(text, t.split(' ').count())),
        None => clean(rest_after(text, 0)),
    }
}

/// "Never mind" while Pano asks for its new name.
pub fn is_cancel(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "never mind" | "nevermind" | "cancel" | "forget it" | "forget about it" | "no thanks" | "no thank you" | "nothing"
            | "keep your name" | "keep your old name" | "keep pano" | "stay pano" | "leave it" | "not now" | "don't rename you"
            | "i changed my mind" | "actually never mind" | "no never mind"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_rename_requests() {
        assert_eq!(rename("Can I rename you?"), Some(Rename::Ask));
        assert_eq!(rename("Pano, can I change your name?"), Some(Rename::Ask));
        assert_eq!(rename("Can I call you something else?"), Some(Rename::Ask));
        assert_eq!(rename("I'll call you Max."), Some(Rename::To("Max".into())));
        assert_eq!(rename("Hey Pano, your new name is Jarvis."), Some(Rename::To("Jarvis".into())));
        assert_eq!(rename("Change your name to Ada Lovelace please."), Some(Rename::To("Ada Lovelace".into())));
        assert_eq!(rename("Rename yourself to, um"), Some(Rename::Ask));
        assert_eq!(rename("Go back to Pano."), Some(Rename::Back));
        assert_eq!(rename("Your name is Pano."), Some(Rename::Back));
        // Ordinary words aren't renaming.
        assert_eq!(rename("Can I call you later?"), None);
        assert_eq!(rename("What's your name?"), None);
        assert_eq!(rename("Call me Sam."), None);
        assert_eq!(rename("Open Chrome."), None);
        assert_eq!(answer("How about Max?"), Some("Max".into()));
        assert_eq!(answer("max"), Some("Max".into()));
        assert_eq!(answer("Let's go with Friday."), Some("Friday".into()));
        assert_eq!(answer("stop"), None);
        assert!(is_cancel("Never mind."));
    }

    #[test]
    fn the_new_name_in_and_out() {
        set(None);
        assert_eq!(said("I'm Pano."), "I'm Pano.");
        assert_eq!(heard("Max, open Chrome."), "Max, open Chrome.");
        set(Some("Max"));
        assert_eq!(get(), "Max");
        assert_eq!(said("I'm Pano, the voice of Panoram. Pano's here."), "I'm Max, the voice of Panoram. Max's here.");
        assert_eq!(heard("Max, open Chrome."), "Pano, open Chrome.");
        assert_eq!(heard("Hey max open Chrome"), "Hey Pano open Chrome");
        assert_eq!(heard("Thanks, Max."), "Thanks, Pano.");
        assert_eq!(heard("Max."), "Pano.");
        assert_eq!(heard("Open Max's folder"), "Open Max's folder");
        assert_eq!(after_custom("Hey Max, what time is it?"), Some("what time is it?".into()));
        assert_eq!(after_custom("Pano, what time is it?"), None);
        set(Some("Chrome"));
        assert_eq!(heard("Open Chrome."), "Open Chrome.");
        set(Some("Big Bob"));
        assert_eq!(heard("Big Bob, stop."), "Pano, stop.");
        assert_eq!(heard("Big, stop."), "Big, stop.");
        set(Some("Pano"));
        assert_eq!(custom(), None);
        set(None);
    }
}

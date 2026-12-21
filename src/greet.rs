//! Pano's hello each time Panoram opens (not the first time, which has its intro and the
//! terms): one short spoken line, new each time, written by the connected AI ("Hello again,
//! Jordan." "Good evening, Jordan. Let's get things done."). A model on this computer costs
//! nothing; an online service is asked with its small, cheap model.
//!
//! The AI never sees the name: it writes `{name}` and Panoram puts the name in (profile.rs).

use crate::config::RunSettings;
use chrono::Timelike;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set when Panoram opens (not the first time); taken by the first start of Pano.
static ON_OPEN: AtomicBool = AtomicBool::new(false);

pub fn set_on_open() {
    ON_OPEN.store(true, Ordering::Relaxed);
}

/// True once, for the first start after Panoram opened.
pub fn take_on_open() -> bool {
    ON_OPEN.swap(false, Ordering::Relaxed)
}

const SYSTEM: &str = "You write the one short line Pano says out loud when the user opens Panoram, the voice assistant that uses their computer for them. Write it the way a friendly person would say it: warm, natural, a little playful, never corny. At most ten words, one or two short sentences, no emoji, no quotes, no questions. Vary it: a hello, a welcome back, a nod to the time of day, or a cheerful let's-get-going.";

/// Today's hello, or None if the AI didn't give a usable one.
pub fn line(s: &RunSettings) -> Option<String> {
    let named = crate::profile::name().is_some();
    let hour = chrono::Local::now().hour();
    let part = match hour {
        5..=11 => "morning",
        12..=16 => "afternoon",
        17..=21 => "evening",
        _ => "night",
    };
    let user = if named {
        format!("It's {part}. Write {{name}} exactly where their name goes; Panoram fills it in. Write only the line.")
    } else {
        format!("It's {part}. You don't know their name, so leave it out. Write only the line.")
    };
    let system = format!("{SYSTEM}{}", crate::lang::ai_line());
    let raw = crate::llm::complete_simple(s, &system, &user).ok()?;
    let text = tidy(&raw, named)?;
    Some(crate::profile::fill(&text))
}

/// One clean line, or None if it isn't one: too long, a question, or without the name's place
/// when there is a name.
fn tidy(raw: &str, named: bool) -> Option<String> {
    // Some models think out loud first; the line is the last one.
    let line = raw.lines().map(str::trim).filter(|l| !l.is_empty()).last()?;
    let line = line.trim_matches(|c: char| matches!(c, '"' | '\'' | '\u{201c}' | '\u{201d}' | '*' | '`')).trim();
    let words = line.split_whitespace().count();
    if words == 0 || words > 14 || line.contains('?') || line.contains('\n') {
        return None;
    }
    if named != line.contains(crate::profile::MARKER) {
        return None;
    }
    if line.contains('{') && !line.contains(crate::profile::MARKER) {
        return None;
    }
    Some(line.to_string())
}

#[cfg(test)]
mod tests {
    use super::tidy;

    #[test]
    fn keeps_one_short_line() {
        assert_eq!(tidy("\"Good evening, {name}. Let's get to it.\"", true).as_deref(), Some("Good evening, {name}. Let's get to it."));
        assert_eq!(tidy("Hello again, {name}.", false), None);
        assert_eq!(tidy("Ready when you are?", false), None);
        assert_eq!(tidy("Hello again.", true), None);
        assert_eq!(tidy("Let's get it done.", false).as_deref(), Some("Let's get it done."));
        assert_eq!(tidy(&"word ".repeat(20), false), None);
    }
}

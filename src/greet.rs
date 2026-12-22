//! Pano's hello each time Panoram opens (not the first time, which has its intro and the
//! terms): one short spoken line, new each time, as to someone it already knows, picking up
//! where they left off and asking what's next ("Hey Jordan, what's on the plate today?"). The
//! connected AI writes it: a model on this computer costs nothing; an online service is asked
//! with its small, cheap model. When the AI's line isn't usable, Pano says one of its own
//! ([`FALLBACK`]), so opening Panoram always gets a hello.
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

const SYSTEM: &str = "You write the one short line Pano says out loud when the user opens Panoram again, the voice assistant that uses their computer for them. Pano already knows them: greet them the way a friend would when picking back up, casual and warm, never corny, and ask what they'd like to do or how it's going. At most twelve words, one or two short sentences, no emoji, no quotes. Vary it: a quick hey, a nod to the time of day, a what's next.";

/// Pano's own hellos, when the AI's line isn't usable: `{name}` where the name goes.
const FALLBACK: &[(&str, &str)] = &[
    ("Hey {name}, what's on the plate today?", "Hey, what's on the plate today?"),
    ("Hey {name}, how's it going? What are we doing?", "Hey, how's it going? What are we doing?"),
    ("Back at it, {name}. What's next?", "Back at it. What's next?"),
    ("Hi again, {name}. What can I get going for you?", "Hi again. What can I get going for you?"),
    ("Good to see you, {name}. What do you need?", "Good to see you. What do you need?"),
];

/// One of Pano's own hellos, a different one from time to time.
fn fallback(named: bool) -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize).unwrap_or(0);
    let (with, without) = FALLBACK[n % FALLBACK.len()];
    crate::profile::fill(if named { with } else { without })
}

/// Today's hello: the AI's, or one of Pano's own when the AI's isn't usable.
pub fn line(s: &RunSettings) -> Option<String> {
    let named = crate::profile::name().is_some();
    Some(ai_line(s).unwrap_or_else(|| {
        crate::logs::append("event", "The AI's hello wasn't usable; Pano said one of its own.");
        fallback(named)
    }))
}

/// The AI's hello, or None if it didn't give a usable one.
fn ai_line(s: &RunSettings) -> Option<String> {
    let named = crate::profile::name().is_some();
    let hour = chrono::Local::now().hour();
    let part = match hour {
        5..=11 => "morning",
        12..=16 => "afternoon",
        17..=21 => "evening",
        _ => "night",
    };
    let user = if named {
        format!("It's {part}. If you use their name, write {{name}} exactly where it goes; Panoram fills it in. Write only the line.")
    } else {
        format!("It's {part}. You don't know their name, so leave it out. Write only the line.")
    };
    let system = format!("{SYSTEM}{}", crate::lang::ai_line());
    let raw = crate::llm::complete_simple(s, &system, &user).ok()?;
    let text = tidy(&raw, named)?;
    Some(crate::profile::fill(&text))
}

/// One clean line, or None if it isn't one: too long, or naming someone when there's no name.
fn tidy(raw: &str, named: bool) -> Option<String> {
    // Some models think out loud first; the line is the last one.
    let line = raw.lines().map(str::trim).filter(|l| !l.is_empty()).last()?;
    let line = line.trim_matches(|c: char| matches!(c, '"' | '\'' | '\u{201c}' | '\u{201d}' | '*' | '`')).trim();
    let words = line.split_whitespace().count();
    if words == 0 || words > 16 || line.contains('\n') {
        return None;
    }
    if !named && line.contains(crate::profile::MARKER) {
        return None;
    }
    if line.contains('{') && !line.contains(crate::profile::MARKER) {
        return None;
    }
    Some(line.to_string())
}

#[cfg(test)]
mod tests {
    use super::{tidy, FALLBACK};

    #[test]
    fn keeps_one_short_line() {
        assert_eq!(tidy("\"Good evening, {name}. Let's get to it.\"", true).as_deref(), Some("Good evening, {name}. Let's get to it."));
        assert_eq!(tidy("Hello again, {name}.", false), None);
        assert_eq!(tidy("Hey, what's on the plate?", false).as_deref(), Some("Hey, what's on the plate?"));
        assert_eq!(tidy("Hello again.", true).as_deref(), Some("Hello again."));
        assert_eq!(tidy("Let's get it done.", false).as_deref(), Some("Let's get it done."));
        assert_eq!(tidy(&"word ".repeat(20), false), None);
    }

    #[test]
    fn own_hellos_are_clean() {
        for (with, without) in FALLBACK {
            assert_eq!(tidy(with, true).as_deref(), Some(*with));
            assert_eq!(tidy(without, false).as_deref(), Some(*without));
            assert!(!without.contains('{') && with.contains("{name}"));
        }
    }
}

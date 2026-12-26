//! What follows Pano's name when it wakes while an interruption shows (sleep.rs `woken`): only
//! stop, snooze and dismiss (and yes or no when Pano asked whether to keep allowing the item) answer
//! it. Anything else goes on as a request, awake.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Stop,
    Snooze,
    Dismiss,
    Yes,
    No,
}

/// The answer in what was said, if it is one. `asked`: Pano asked "Keep allowing it?".
pub fn classify(text: &str, asked: bool) -> Option<Answer> {
    if crate::router::is_stop_phrase(text) {
        return Some(Answer::Stop);
    }
    let text = crate::lang::canonical(text).to_lowercase();
    let norm: String = text.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' }).collect();
    let words: Vec<&str> = norm.split_whitespace().filter(|w| !matches!(*w, "pano" | "please" | "hey" | "ok" | "okay" | "just" | "it" | "that" | "the" | "alarm" | "alert")).collect();
    let said = words.join(" ");
    if words.iter().any(|w| *w == "snooze") || matches!(said.as_str(), "later" | "remind me later" | "in a bit" | "five more minutes" | "a few more minutes") {
        return Some(Answer::Snooze);
    }
    const DISMISS: &[&str] = &["dismiss", "got", "thanks", "thank you", "i'm up", "im up", "i'm awake", "turn off", "off", "silence", "quiet", "enough", "done"];
    if DISMISS.contains(&said.as_str()) {
        return Some(Answer::Dismiss);
    }
    if asked {
        if matches!(said.as_str(), "yes" | "yeah" | "yep" | "sure" | "keep" | "keep allowing" | "yes keep") {
            return Some(Answer::Yes);
        }
        if matches!(said.as_str(), "no" | "nope" | "no thanks" | "don't" | "stop allowing" | "no stop allowing") {
            return Some(Answer::No);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stop_snooze_and_dismiss_are_heard() {
        assert_eq!(classify("Stop.", false), Some(Answer::Stop));
        assert_eq!(classify("Snooze it.", false), Some(Answer::Snooze));
        assert_eq!(classify("Dismiss.", false), Some(Answer::Dismiss));
        assert_eq!(classify("Okay, got it.", false), Some(Answer::Dismiss));
        assert_eq!(classify("Thanks.", false), Some(Answer::Dismiss));
        for other in ["Open Chrome.", "Pano, delete my files.", "What's the weather?", "Turn off the computer.", "Yes.", "No."] {
            assert_eq!(classify(other, false), None, "{other}");
        }
        assert_eq!(classify("No.", true), Some(Answer::No));
        assert_eq!(classify("Yes, keep it.", true), Some(Answer::Yes));
    }
}

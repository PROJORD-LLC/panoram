//! The recent conversation: what was heard and what Pano showed or said back, kept in memory for
//! a few minutes so the router and question answers can follow on from it ("what type?" right
//! after Pano said it plays games). Only what was really shown or said goes in: an AI's answer
//! only once it's the one shown (stream.rs keeps a slower model's text out of everything), never
//! a draft. Nothing is written to disk. It ends after a quiet gap, and when Panoram stops or goes
//! to sleep (the controller that holds it ends).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// After this long with nothing heard or said, the conversation starts afresh.
pub const QUIET_GAP: Duration = Duration::from_secs(180);
/// The most lines kept, for the router.
const MOST: usize = 12;
/// How many of the latest lines go with a question: few, to keep a model on this computer quick.
const FOR_ANSWER: usize = 6;
/// Longer lines are cut to this many characters for a question's context.
const LONGEST: usize = 300;
/// How Pano's own lines are marked in the store (and in the router's transcript).
pub const PANO: &str = "(Pano replied) ";

/// The store, shared between the controller and the threads that answer questions.
#[derive(Clone, Default)]
pub struct Recent(Arc<Mutex<VecDeque<(Instant, String)>>>);

impl Recent {
    /// Something heard.
    pub fn push(&self, text: String) {
        self.push_at(Instant::now(), text);
    }

    /// Something Pano showed or said.
    pub fn pano(&self, text: &str) {
        self.push(format!("{PANO}{text}"));
    }

    fn push_at(&self, at: Instant, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let mut t = self.0.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut t, at);
        t.push_back((at, text));
        while t.len() > MOST {
            t.pop_front();
        }
    }

    /// The lines of the conversation still going, oldest first.
    pub fn lines(&self) -> Vec<String> {
        self.lines_at(Instant::now())
    }

    fn lines_at(&self, now: Instant) -> Vec<String> {
        let mut t = self.0.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut t, now);
        t.iter().map(|(_, s)| s.clone()).collect()
    }
}

/// Drops everything before the last quiet gap: the conversation is what's been said since.
fn prune(t: &mut VecDeque<(Instant, String)>, now: Instant) {
    let mut later = now;
    let mut keep = t.len();
    for (i, (at, _)) in t.iter().enumerate().rev() {
        if later.saturating_duration_since(*at) > QUIET_GAP {
            break;
        }
        later = *at;
        keep = t.len() - i;
    }
    if t.back().is_some_and(|(at, _)| now.saturating_duration_since(*at) > QUIET_GAP) {
        keep = 0;
    }
    let drop = t.len() - keep;
    t.drain(..drop);
}

/// The latest lines, as a question's context: "Heard: …" for what the microphone heard (nearly
/// always the person) and "Pano: …" for Pano's replies, oldest first.
pub fn for_answer(lines: &[String]) -> Vec<String> {
    let from = lines.len().saturating_sub(FOR_ANSWER);
    lines[from..]
        .iter()
        .map(|l| match l.strip_prefix(PANO) {
            Some(said) => format!("Pano: {}", cut(said)),
            None => format!("Heard: {}", cut(l)),
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_conversation_until_a_quiet_gap() {
        let r = Recent::default();
        let t0 = Instant::now();
        r.push_at(t0, "Tell me about yourself.".into());
        r.push_at(t0 + Duration::from_secs(2), format!("{PANO}I can open apps and play games."));
        r.push_at(t0 + Duration::from_secs(20), "What type of games?".into());
        assert_eq!(r.lines_at(t0 + Duration::from_secs(25)).len(), 3);
        // Still going two minutes on from the last line, though the first is older than that.
        assert_eq!(r.lines_at(t0 + Duration::from_secs(20) + Duration::from_secs(170)).len(), 3);
        // Quiet for longer than the gap: gone.
        assert!(r.lines_at(t0 + Duration::from_secs(20) + QUIET_GAP + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn starts_afresh_after_a_gap_in_the_middle() {
        let r = Recent::default();
        let t0 = Instant::now();
        r.push_at(t0, "What's the weather?".into());
        let later = t0 + QUIET_GAP + Duration::from_secs(30);
        r.push_at(later, "Why?".into());
        assert_eq!(r.lines_at(later), vec!["Why?".to_string()]);
    }

    #[test]
    fn keeps_only_the_latest() {
        let r = Recent::default();
        for i in 0..30 {
            r.push(format!("line {i}"));
        }
        let l = r.lines();
        assert_eq!(l.len(), MOST);
        assert_eq!(l.last().map(String::as_str), Some("line 29"));
        assert_eq!(for_answer(&l).len(), FOR_ANSWER);
    }

    #[test]
    fn marks_who_said_what() {
        let lines = vec!["Tell me about yourself.".to_string(), format!("{PANO}I'm Pano. I can play games.")];
        assert_eq!(for_answer(&lines), vec!["Heard: Tell me about yourself.", "Pano: I'm Pano. I can play games."]);
        let long = "word ".repeat(200);
        assert!(for_answer(&[long])[0].chars().count() <= "Heard: ".len() + LONGEST + 1);
    }
}

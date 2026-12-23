//! The recent conversation: what was heard and what Pano showed or said back, kept in memory so
//! every model Pano asks (the router, question answers, tasks) can follow on from it ("what
//! type?" right after Pano said it plays games, "do the same for the other window" after a task).
//! Only what was really shown or said goes in: an AI's answer only once it's the one shown
//! (stream.rs keeps a slower model's text out of everything), never a draft. Nothing is written to
//! disk.
//!
//! How much carries over is judged by topic, not by a set number of lines: the router marks each
//! request it reads as carrying on the conversation or starting a new topic (router.rs `topic`),
//! in the call it already makes. A new topic leaves what came before behind: questions and tasks
//! get only the current topic's lines (the thread). The router still sees the latest lines across
//! topics, with the change marked, so it can tell when someone goes back to one.
//!
//! Hard limits keep it small whatever the topic: [`MOST`] lines kept, [`FOR_ROUTER`] of them for
//! the router, [`BUDGET`] characters of thread for a question or task, and it ends after
//! [`QUIET_GAP`] with nothing heard or said, and when Panoram stops or goes to sleep (the
//! controller that holds it ends).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// After this long with nothing heard or said, the conversation starts afresh.
pub const QUIET_GAP: Duration = Duration::from_secs(600);
/// The most lines kept, across topics.
const MOST: usize = 24;
/// The most of the latest lines the router sees (it runs on nearly everything heard).
const FOR_ROUTER: usize = 12;
/// The most characters of the current topic sent with a question or a task, besides the newest
/// line, which is always sent whole.
const BUDGET: usize = 2000;
/// Older lines are cut to this many characters.
const LONGEST: usize = 300;
/// How Pano's own lines are marked in the store (and in the router's transcript).
pub const PANO: &str = "(Pano replied) ";
/// Put between two topics in the router's transcript.
pub const NEW_TOPIC: &str = "(new topic)";

struct Line {
    at: Instant,
    text: String,
    topic: u64,
}

#[derive(Default)]
struct Store {
    lines: VecDeque<Line>,
    topic: u64,
}

/// The store, shared between the controller and the threads that answer questions and do tasks.
#[derive(Clone, Default)]
pub struct Recent(Arc<Mutex<Store>>);

impl Recent {
    /// Something heard.
    pub fn push(&self, text: String) {
        self.push_at(Instant::now(), text);
    }

    /// Something Pano showed or said.
    pub fn pano(&self, text: &str) {
        self.push(format!("{PANO}{text}"));
    }

    /// What's said from now on starts a new topic: questions and tasks no longer get what came
    /// before.
    pub fn new_topic(&self) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if s.lines.back().is_some_and(|l| l.topic == s.topic) {
            s.topic += 1;
        }
    }

    fn push_at(&self, at: Instant, text: String) {
        if text.trim().is_empty() {
            return;
        }
        // A question Pano asks waits for its answer; anything heard has had its turn (answering.rs).
        match text.strip_prefix(PANO) {
            Some(line) => crate::answering::said(line),
            None => crate::answering::close(),
        }
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut s.lines, at);
        let topic = s.topic;
        s.lines.push_back(Line { at, text, topic });
        while s.lines.len() > MOST {
            s.lines.pop_front();
        }
    }

    /// The router's transcript: the latest lines, oldest first, with [`NEW_TOPIC`] where a new
    /// topic started.
    pub fn lines(&self) -> Vec<String> {
        self.lines_at(Instant::now())
    }

    fn lines_at(&self, now: Instant) -> Vec<String> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut s.lines, now);
        let from = s.lines.len().saturating_sub(FOR_ROUTER);
        let mut out = Vec::new();
        let mut last: Option<u64> = None;
        for l in s.lines.iter().skip(from) {
            if last.is_some_and(|t| t != l.topic) {
                out.push(NEW_TOPIC.to_string());
            }
            last = Some(l.topic);
            out.push(l.text.clone());
        }
        out
    }

    /// The current topic's lines, oldest first, for a question or a task: as many of the latest
    /// as fit in [`BUDGET`], older ones cut to [`LONGEST`].
    pub fn thread(&self) -> Vec<String> {
        self.thread_at(Instant::now())
    }

    fn thread_at(&self, now: Instant) -> Vec<String> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut s.lines, now);
        let topic = s.topic;
        let current: Vec<String> = s.lines.iter().filter(|l| l.topic == topic).map(|l| l.text.clone()).collect();
        fit(&current)
    }
}

/// The latest of `lines`, oldest first: the newest whole, and as many older ones (cut) as fit in
/// [`BUDGET`].
fn fit(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut used = 0;
    for (i, l) in lines.iter().rev().enumerate() {
        let l = if i == 0 { l.clone() } else { cut(l) };
        if i > 0 {
            let n = l.chars().count();
            if used + n > BUDGET {
                break;
            }
            used += n;
        }
        out.push(l);
    }
    out.reverse();
    out
}

/// Drops everything before the last quiet gap: the conversation is what's been said since.
fn prune(t: &mut VecDeque<Line>, now: Instant) {
    let mut later = now;
    let mut keep = t.len();
    for (i, l) in t.iter().enumerate().rev() {
        if later.saturating_duration_since(l.at) > QUIET_GAP {
            break;
        }
        later = l.at;
        keep = t.len() - i;
    }
    if t.back().is_some_and(|l| now.saturating_duration_since(l.at) > QUIET_GAP) {
        keep = 0;
    }
    let drop = t.len() - keep;
    t.drain(..drop);
}

/// A thread as a question's context: "Heard: …" for what the microphone heard (nearly always the
/// person) and "Pano: …" for Pano's replies, oldest first, within [`BUDGET`].
pub fn for_answer(lines: &[String]) -> Vec<String> {
    let lines: Vec<String> = lines.iter().filter(|l| *l != NEW_TOPIC).map(|l| cut(l)).collect();
    fit(&lines)
        .into_iter()
        .map(|l| match l.strip_prefix(PANO) {
            Some(said) => format!("Pano: {said}"),
            None => format!("Heard: {l}"),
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
        // Still going a while on from the last line, though the first is older than that.
        let later = t0 + Duration::from_secs(20) + QUIET_GAP - Duration::from_secs(10);
        assert_eq!(r.lines_at(later).len(), 3);
        assert_eq!(r.thread_at(later).len(), 3);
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

    /// The owner (Dec 21): how far the conversation carries is judged by topic, not a set length.
    #[test]
    fn a_new_topic_leaves_the_last_one_behind() {
        let r = Recent::default();
        r.push("What's the weather in Paris?".into());
        r.pano("Sunny and 18 degrees.");
        r.push("And tomorrow?".into());
        r.pano("Rain in the afternoon.");
        // Same topic, however many lines: all of it goes with the next question.
        assert_eq!(r.thread().len(), 4);
        r.new_topic();
        r.push("How many ounces are in a pound?".into());
        assert_eq!(r.thread(), vec!["How many ounces are in a pound?".to_string()]);
        // The router still sees the earlier topic, with the change marked.
        let l = r.lines();
        assert_eq!(l.len(), 6);
        assert_eq!(l[4], NEW_TOPIC);
        // Two changes in a row with nothing said between are one.
        r.new_topic();
        r.new_topic();
        r.push("Open Spotify".into());
        assert_eq!(r.thread(), vec!["Open Spotify".to_string()]);
        assert_eq!(r.lines().iter().filter(|l| *l == NEW_TOPIC).count(), 2);
    }

    #[test]
    fn limits_hold_however_long_a_topic_runs() {
        let r = Recent::default();
        for i in 0..30 {
            r.push(format!("line {i}"));
        }
        let l = r.lines();
        assert_eq!(l.len(), FOR_ROUTER);
        assert_eq!(l.last().map(String::as_str), Some("line 29"));
        assert_eq!(r.thread().len(), MOST);
        // Long lines: the thread stays within the budget, and the newest is whole.
        let r = Recent::default();
        for _ in 0..20 {
            r.push("word ".repeat(200));
        }
        let newest = "please type this: ".to_string() + &"long ".repeat(800);
        r.push(newest.clone());
        let t = r.thread();
        assert_eq!(t.last(), Some(&newest));
        let older: usize = t[..t.len() - 1].iter().map(|l| l.chars().count()).sum();
        assert!(older <= BUDGET && !t[..t.len() - 1].is_empty(), "{older}");
        let a = for_answer(&r.thread());
        assert!(a.iter().map(|l| l.chars().count()).sum::<usize>() <= BUDGET + LONGEST + 1 + 8 * a.len(), "{a:?}");
    }

    #[test]
    fn marks_who_said_what() {
        let lines = vec!["Tell me about yourself.".to_string(), format!("{PANO}I'm Pano. I can play games.")];
        assert_eq!(for_answer(&lines), vec!["Heard: Tell me about yourself.", "Pano: I'm Pano. I can play games."]);
        let long = "word ".repeat(200);
        assert!(for_answer(&[long])[0].chars().count() <= "Heard: ".len() + LONGEST + 1);
    }
}

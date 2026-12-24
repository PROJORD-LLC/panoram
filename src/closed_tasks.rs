//! Tasks that ended stay ended. A task the person stopped (by voice, Esc, a click or a key) or
//! that a newer request replaced is closed: it never starts again unless the person asks for it
//! again. A finished task is only carried into what's said next for a short while.
//!
//! The owner's logs (Dec 23, 2026) showed how an old task came back. A mouse click came out as
//! "Click." and was read as a follow-up to the last task, carried with no age and no sign that it
//! had been stopped: "Click the selected AirPods Pro input option in Windows Sound settings."
//! started three times, the last two after the owner had said "Stop", the last seven minutes
//! later. So:
//! - [`carried`]: the last task goes with the next request (to the router and the task) only
//!   while it's recent and wasn't closed, or when the person asks to carry on ("keep going").
//! - [`Closed::restarts`]: a request that would start a closed task again is dropped unless the
//!   person's own words ask for it (they name it again, or say "keep going").

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long after a task ends it still goes with the next request as the task just done.
pub const CARRIES: Duration = Duration::from_secs(120);
/// The most closed tasks remembered.
const MOST: usize = 8;
/// A request is the same task as a closed one when this share of their words match.
const SAME_TASK: f32 = 0.6;
/// The person asked for a closed task again when their words carry this share of its words.
const ASKED_AGAIN: f32 = 0.5;

/// The last task: what was asked, what Pano replied, when it ended and whether it was closed.
#[derive(Clone, Debug)]
pub struct LastTask {
    pub request: String,
    pub summary: String,
    pub ended: Instant,
    /// Stopped by the person or replaced by a newer request.
    pub closed: bool,
}

/// The last task as the next request should see it (request, reply): only while it's recent and
/// open, or when `utterance` asks to carry on.
pub fn carried(last: Option<&LastTask>, utterance: &str, now: Instant) -> Option<(String, String)> {
    let t = last?;
    let recent = now.saturating_duration_since(t.ended) < CARRIES;
    let asked = carry_on(utterance) && now.saturating_duration_since(t.ended) < crate::conversation::QUIET_GAP;
    ((recent && !t.closed) || asked).then(|| (t.request.clone(), t.summary.clone()))
}

/// "Keep going", "continue", "do it again": the person asks to carry on with the last task.
pub fn carry_on(utterance: &str) -> bool {
    crate::router::is_follow_up(utterance)
}

/// Tasks closed this session, newest last.
#[derive(Default)]
pub struct Closed(VecDeque<String>);

impl Closed {
    pub fn push(&mut self, request: &str) {
        let request = first_line(request);
        if request.trim().is_empty() {
            return;
        }
        self.0.retain(|r| r != &request);
        self.0.push_back(request);
        while self.0.len() > MOST {
            self.0.pop_front();
        }
    }

    /// The closed task `request` would start again, when `utterance` (what the person said)
    /// doesn't ask for it.
    pub fn restarts(&self, request: &str, utterance: &str) -> Option<String> {
        if carry_on(utterance) {
            return None;
        }
        let asked = words(&first_line(request));
        let said = words(utterance);
        self.0.iter().rev().find_map(|closed| {
            let old = words(closed);
            let again = share(&old, &said) >= ASKED_AGAIN;
            (!again && same(&old, &asked)).then(|| closed.clone())
        })
    }
}

/// Without the note a replaced task adds ("This interrupts the task you were doing…").
fn first_line(request: &str) -> String {
    request.lines().next().unwrap_or("").trim().to_string()
}

/// The words that say what a request is about: lower case, without the small ones.
fn words(text: &str) -> Vec<String> {
    const SMALL: &[&str] = &[
        "a", "an", "the", "to", "in", "on", "of", "for", "and", "or", "my", "me", "it", "is", "at", "this", "that", "please", "can", "you", "i",
    ];
    let mut out: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && !SMALL.contains(w))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// How many of `of`'s words are in `in_`, as a share of `of`.
fn share(of: &[String], in_: &[String]) -> f32 {
    if of.is_empty() {
        return 0.0;
    }
    of.iter().filter(|w| in_.contains(w)).count() as f32 / of.len() as f32
}

/// Whether two requests are the same task: most words of each are in the other.
fn same(a: &[String], b: &[String]) -> bool {
    !a.is_empty() && !b.is_empty() && share(a, b).min(share(b, a)) >= SAME_TASK
}

#[cfg(test)]
mod tests {
    use super::*;

    const AIRPODS: &str = "Click the selected AirPods Pro input option in Windows Sound settings.";

    fn task(closed: bool, ago: u64, now: Instant) -> LastTask {
        LastTask {
            request: "The AirPods Pro were listed as an input option, and I’m connected to them.".into(),
            summary: "You’re right, I misread the screen. Windows shows “Headset, AirPods Pro” selected as the default input device.".into(),
            ended: now - Duration::from_secs(ago),
            closed,
        }
    }

    /// The owner's log, Dec 23, 2026 (18-41-28.log): the AirPods answer ended at 19:04:51 and a
    /// click heard as "Click." at 19:08:49 was read as following on from it.
    #[test]
    fn an_old_task_doesnt_go_with_whats_said_next() {
        let now = Instant::now() + Duration::from_secs(1000);
        let t = task(false, 238, now);
        assert_eq!(carried(Some(&t), "Click.", now), None);
        // Just done, it still does: "do the same for the other window".
        let t = task(false, 10, now);
        assert!(carried(Some(&t), "Do the same for the other one.", now).is_some());
    }

    #[test]
    fn a_closed_task_goes_only_when_asked_to_carry_on() {
        let now = Instant::now() + Duration::from_secs(1000);
        let t = task(true, 9, now);
        assert_eq!(carried(Some(&t), "Click.", now), None);
        assert!(carried(Some(&t), "Keep going.", now).is_some());
        assert!(carried(Some(&t), "Continue.", now).is_some());
        // Not after the conversation ended.
        let t = task(true, crate::conversation::QUIET_GAP.as_secs() + 5, now);
        assert_eq!(carried(Some(&t), "Keep going.", now), None);
    }

    /// The owner's log, Dec 23, 2026: stopped at 19:09:01, then "Click." (a mouse click) at
    /// 19:09:10 and 19:11:45 became the same request and took the mouse.
    #[test]
    fn a_stopped_task_doesnt_start_again_from_a_word() {
        let mut c = Closed::default();
        c.push(AIRPODS);
        assert_eq!(c.restarts(AIRPODS, "Click.").as_deref(), Some(AIRPODS));
        assert!(c.restarts("Click the AirPods Pro input option in Sound settings.", "Click.").is_some());
        // Asked for again, in the person's words or as "keep going": it starts.
        assert_eq!(c.restarts(AIRPODS, "Click the AirPods Pro input option in sound settings."), None);
        assert_eq!(c.restarts(AIRPODS, "Keep going."), None);
        // Something else entirely: not this rule's business.
        assert_eq!(c.restarts("Open Spotify.", "Open Spotify."), None);
        assert_eq!(c.restarts("Click the search bar in Chrome.", "Click."), None);
    }

    /// The note a replaced task carries doesn't count as its words.
    #[test]
    fn a_replaced_task_is_closed_by_its_request() {
        let mut c = Closed::default();
        c.push("Open the Southwest flight option from Milwaukee to Tampa in a Chrome tab.\n(This interrupts the task you were doing: \"x\". Check the screen for where it was left.)");
        assert!(c.restarts("Open the Southwest flight option from Milwaukee to Tampa in a Chrome tab.", "Click.").is_some());
    }

    #[test]
    fn keeps_only_the_latest() {
        let mut c = Closed::default();
        for i in 0..20 {
            c.push(&format!("Open file number{i} please"));
        }
        assert_eq!(c.0.len(), MOST);
        assert_eq!(c.0.front().map(String::as_str), Some("Open file number12 please"));
    }
}

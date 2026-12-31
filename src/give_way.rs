//! Pano lets people finish (plan AC, part 1). Pano still starts on what was said as soon as a turn
//! seems to end (turn_wait.rs). When the same person carries on while the answer is still being
//! worked out or said, it gives way at once: the reply stops with no line about it, the first
//! request's work is cancelled, and the new words join the first ones as one request, which goes
//! through the router like anything said. Never a second request, a stop or a second lane.
//!
//! Whether it's a continuation comes from signals only, never from the words: how soon they spoke
//! again against their own mid-thought pauses, the chance at the cut that they'd finished, and
//! whether it's the same voice (voiceprint.rs, when on). A stop phrase is taken by the stop gate
//! before this is asked (engine/local.rs), so a clear stop is still a stop.

use crate::voice::Echo;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// The last request that started an answer or a task, while it may still be carried on.
pub struct Open {
    /// What the person said, as it went into the conversation.
    pub said: String,
    /// When its last word ended (ears.rs `Timing::spoke_until`): turn_wait.rs knows its turn by it.
    pub spoke_until: Instant,
    /// The voice print's verdict on it (None: off or not told).
    pub mine: Option<bool>,
    /// The task it started, if any.
    pub lane: Option<u64>,
    /// Its answer was given or its task ended.
    pub done: Arc<AtomicBool>,
    /// It gave way to a continuation: its task stops without counting as a stopped task.
    pub joined: Arc<AtomicBool>,
}

impl Open {
    pub fn new(said: &str, spoke_until: Instant, mine: Option<bool>) -> Self {
        Open { said: said.to_string(), spoke_until, mine, lane: None, done: Arc::default(), joined: Arc::default() }
    }

    /// Still being worked out, or its answer still being said.
    pub fn working(&self, speaking: bool) -> bool {
        !self.done.load(Ordering::Relaxed) || speaking
    }
}

/// What to do with words heard while a request is open.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// They carry it on: one request with all the words.
    Join(String),
    /// Something of their own.
    Own,
}

/// Whether `said` (voice print `mine`) carries `open` on, while Pano is `speaking` or not.
pub fn next(open: &Open, said: &str, mine: Option<bool>, speaking: bool, echo: &Echo) -> Next {
    if !open.working(speaking) {
        return Next::Own;
    }
    joins(open, said, mine, echo)
}

/// Whether `said` carries on `held`: the last piece heard, which was taken as not for Pano. A
/// short piece can sound finished and mean nothing alone ("Close." then "Yourself."), so the
/// next piece joins it by the same signals as [`next`], and the two go on as one utterance.
pub fn next_held(held: &Open, said: &str, mine: Option<bool>, echo: &Echo) -> Next {
    joins(held, said, mine, echo)
}

/// The signals [`next`] and [`next_held`] share: the same voice, and how soon it came again.
fn joins(open: &Open, said: &str, mine: Option<bool>, echo: &Echo) -> Next {
    if said.trim().is_empty() {
        return Next::Own;
    }
    // Another person's voice never carries someone's request on.
    if open.mine == Some(false) || mine == Some(false) || (open.mine.is_some() && mine.is_some() && open.mine != mine) {
        return Next::Own;
    }
    // Carried on before Pano had begun to say anything back, after a silence this person's
    // pauses carry a turn on through (turn_wait.rs `resumed_after`): the same request, however
    // finished the first piece sounded, since no reply had begun. One sentence said in
    // pieces while a guessed command started at once became a task per piece (Dec 26, 2026, "I'm not asking how do I crash." / "I'm asking." /
    // "How do I make it?").
    let before_reply = crate::turn_wait::resumed_after(open.spoke_until)
        .is_some_and(|(at, paused_like)| paused_like && !echo.began_line_between(open.spoke_until, at));
    if !before_reply && !crate::turn_wait::continues(open.spoke_until) {
        return Next::Own;
    }
    Next::Join(format!("{} {}", open.said.trim(), said.trim()))
}

/// Gives way to the continuation: its task stops (not counted as a stopped task), any reply
/// stops at once with nothing said about it, and the pause is learned as a mid-thought one.
pub fn give_way(open: &Open, echo: &Echo) {
    open.joined.store(true, Ordering::Relaxed);
    if let Some(lane) = open.lane {
        crate::lanes::stop(lane);
    }
    echo.hush();
    crate::turn_wait::continued(open.spoke_until);
}

/// `new` starts an answer or a task. When it was said over `old`'s answer without carrying it on,
/// turn_wait.rs counts it as a new request said before the answer was done.
pub fn replace(open: &mut Option<Open>, new: Open, speaking: bool) {
    if let Some(old) = open.take() {
        if old.working(speaking) && !old.joined.load(Ordering::Relaxed) {
            crate::turn_wait::new_over_reply(old.spoke_until);
        }
    }
    *open = Some(new);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::turn_wait::{self, Judge, Kind};
    use std::time::Duration;

    /// ears.rs closing a turn at `at`, with speech again `frames` later.
    fn turn(j: &mut Judge, at: Instant, frames: usize) {
        j.closed(10, &vec![0.0; 16 * 1500], at);
        for _ in 0..frames {
            j.quiet_frame();
        }
        j.started(1);
    }

    /// "Open my budget sheet. [0.4 s] And add March.": the task it started stops, the words join,
    /// and one request goes on, in one lane. Its task isn't counted as a stopped one.
    #[test]
    fn a_continuation_joins_into_one_request() {
        let _l = crate::lanes::TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        turn_wait::reset_for_test();
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        let at = Instant::now();
        turn(&mut j, at, 3);

        let cancel = Arc::new(AtomicBool::new(false));
        let lane = crate::lanes::open("Open my budget sheet.", cancel.clone());
        let mut first = Open::new("Open my budget sheet.", at, None);
        first.lane = Some(lane);
        let next = next(&first, "And add March.", None, false, &Echo::default());
        assert_eq!(next, Next::Join("Open my budget sheet. And add March.".into()));
        give_way(&first, &Echo::default());
        assert!(cancel.load(Ordering::Relaxed), "the first request's task stops");
        assert!(first.joined.load(Ordering::Relaxed), "and isn't counted as a stopped task");
        // The joined request starts its own lane; the first one's has ended.
        crate::lanes::close(lane);
        let one = crate::lanes::open("Open my budget sheet. And add March.", Arc::default());
        let running: Vec<_> = crate::lanes::running().into_iter().filter(|r| r.request.starts_with("Open my budget sheet.")).collect();
        assert_eq!(running.len(), 1, "one lane, never a second: {running:?}");
        assert_eq!(running[0].request, "Open my budget sheet. And add March.");
        crate::lanes::close(one);
    }

    /// Long after, another voice, or after the answer is done: their own.
    #[test]
    fn not_a_continuation() {
        turn_wait::reset_for_test();
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        let at = Instant::now();
        turn(&mut j, at, 100);
        let open = Open::new("What's the weather?", at, None);
        assert_eq!(next(&open, "Open Spotify.", None, false, &Echo::default()), Next::Own, "three seconds later");

        let soon = at + Duration::from_secs(10);
        turn(&mut j, soon, 3);
        let open = Open::new("Open my budget sheet.", soon, Some(true));
        assert_eq!(next(&open, "And add March.", Some(false), false, &Echo::default()), Next::Own, "another voice");
        open.done.store(true, Ordering::Relaxed);
        let mine = next(&open, "And add March.", Some(true), false, &Echo::default());
        assert_eq!(mine, Next::Own, "its answer was given and said");
        assert!(matches!(next(&open, "And add March.", Some(true), true, &Echo::default()), Next::Join(_)), "its answer still being said");
    }

    /// One sentence said in pieces, the next piece heard before Pano began any reply: one request,
    /// even with the sound sure the first piece was finished. A piece after Pano began a line goes by
    /// those odds as before.
    #[test]
    fn a_piece_before_any_reply_joins() {
        turn_wait::reset_for_test();
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        let base = Instant::now();
        // They often carry on after a pause.
        for i in 0..12 {
            let at = base + Duration::from_secs(i * 2);
            turn(&mut j, at, 30);
            turn_wait::continued(at);
        }
        // A piece that sounded finished: the turn closed early, the sound sure of it, and the
        // next piece came a moment later.
        let at = base + Duration::from_secs(60);
        turn_wait::close_for_test(at, 1500, 5, 50.0, 8);
        assert!(!turn_wait::continues(at), "the sound at the cut alone says it's new");
        let first = Open::new("I'm not asking how do I crash.", at, None);
        let echo = Echo::default();
        assert_eq!(
            next(&first, "I'm asking.", None, false, &echo),
            Next::Join("I'm not asking how do I crash. I'm asking.".into())
        );

        // The same, but Pano had begun a line before the next piece came: the odds at the cut decide.
        let now = Instant::now();
        turn_wait::close_for_test(now, 1500, 5, 50.0, 8);
        echo.record("You're asking the same question as before.");
        let answered = Open::new("I'm not asking how do I crash.", now, None);
        assert_eq!(next(&answered, "I'm asking.", None, true, &echo), Next::Own);
    }

    /// The owner's log, Dec 31, 2026: "Close." was taken as not for Pano, then "Yourself." became a
    /// task of its own. A piece taken as not for Pano is carried on like an open request: the two
    /// join, and together they're one of Pano's own commands. A piece long after stays its own.
    #[test]
    fn a_piece_not_for_pano_joins_the_next() {
        turn_wait::reset_for_test();
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        let at = Instant::now();
        turn(&mut j, at, 3);
        let held = Open::new("Close.", at, None);
        // Taken as not for Pano, so nothing is being worked out for it: as an open request it
        // would be done with, and only next_held joins it.
        held.done.store(true, Ordering::Relaxed);
        assert_eq!(next(&held, "Yourself.", None, false, &Echo::default()), Next::Own);
        let joined = next_held(&held, "Yourself.", None, &Echo::default());
        assert_eq!(joined, Next::Join("Close. Yourself.".into()));
        let Next::Join(all) = joined else { unreachable!() };
        assert!(crate::router::is_turn_off(&all), "{all}");

        let later = at + Duration::from_secs(10);
        turn(&mut j, later, 100);
        let held = Open::new("Close.", later, None);
        assert_eq!(next_held(&held, "Yourself.", None, &Echo::default()), Next::Own, "three seconds later");
        assert_eq!(next_held(&Open::new("Close.", later, Some(true)), "Yourself.", Some(false), &Echo::default()), Next::Own, "another voice");
    }

    /// A clear stop never reaches this: the stop gate takes it first (engine/local.rs `stop`), so
    /// it stays a stop and stops every lane, and nothing joins it.
    #[test]
    fn a_stop_is_still_a_stop() {
        for said in ["Stop.", "Never mind.", "Cancel.", "Stop, stop."] {
            assert!(crate::router::is_stop_phrase(said), "{said}");
        }
        assert!(!crate::router::is_stop_phrase("And add March."));
    }

    /// A new request said over the answer counts toward how often this person does that, which
    /// makes later quick follow-ups less likely to be joined.
    #[test]
    fn new_requests_over_answers_are_learned() {
        turn_wait::reset_for_test();
        let mut j = Judge::new(true, 16_000, |_| None, || Kind::Talk);
        let base = Instant::now();
        let mut open = None;
        // Each time: a request, then a new one 20 frames (600 ms) later, not joined.
        for i in 0..12 {
            let at = base + Duration::from_secs(i * 2);
            turn(&mut j, at, 10);
            replace(&mut open, Open::new("x", at, None), false);
        }
        let at = base + Duration::from_secs(60);
        turn(&mut j, at, 10);
        assert!(!turn_wait::continues(at), "someone who often starts something new over answers");
    }
}

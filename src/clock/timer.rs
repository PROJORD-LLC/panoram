//! Timers set by voice ("set a timer for 5 minutes") or by the AI's timer tool ("remind me in 10
//! minutes to call mom", with a label): each runs on its own, rings when it ends (chime.rs `ring`)
//! and says so with its label, and the bar shows the next one to end with the time left and a
//! track that empties (bar_media.rs). Each keeps its end time in clock.json (store.rs), so a
//! restart picks them up where they were; one that ended while Panoram was closed is gone.

use super::{Rung, What};
use chrono::{DateTime, Utc};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The longest timer, and how many can run at once: anything more goes to the AI.
pub const LONGEST: Duration = Duration::from_secs(24 * 3600);
pub const MOST: usize = 10;

struct Running {
    id: u64,
    ends: Instant,
    total: Duration,
    /// The language it was set in: its end is said in it.
    lang: &'static str,
    /// What it's for ("call mom"), when it was set with one.
    label: Option<String>,
    /// Its end on the wall clock, kept across a restart.
    wall: DateTime<Utc>,
    /// A snooze rings as what was snoozed.
    rings_as: Option<What>,
}

/// A running timer as clock.json keeps it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    pub ends: DateTime<Utc>,
    pub total: Duration,
    pub lang: &'static str,
    pub label: Option<String>,
    pub rings_as: Option<What>,
}

static TIMERS: Mutex<Vec<Running>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn timers() -> std::sync::MutexGuard<'static, Vec<Running>> {
    TIMERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the bar shows: the next timer to end.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub left: Duration,
    pub total: Duration,
    /// How many others run besides it.
    pub more: usize,
    pub lang: &'static str,
    pub label: Option<String>,
}

/// Starts a timer, which rings (clock `rang`) when it ends. Returns its number; None when it's
/// too long or too many run.
pub fn start(total: Duration, lang: &'static str, label: Option<String>) -> Option<u64> {
    start_as(total, lang, label, None)
}

/// [`start`], ringing as `rings_as` when it's a snooze.
pub(super) fn start_as(total: Duration, lang: &'static str, label: Option<String>, rings_as: Option<What>) -> Option<u64> {
    start_then(total, total, lang, label, rings_as, super::rang)
}

/// [`start`] for a timer of `total` with `left` to go, with `done` run on the timer's own thread
/// when it ends (not when it's cancelled).
fn start_then(total: Duration, left: Duration, lang: &'static str, label: Option<String>, rings_as: Option<What>, done: impl FnOnce(Rung) + Send + 'static) -> Option<u64> {
    let label = label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
    if total.is_zero() || total > LONGEST || left.is_zero() || left > total {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let ends = Instant::now() + left;
    let wall = Utc::now() + chrono::Duration::from_std(left).ok()?;
    {
        let mut t = timers();
        if t.len() >= MOST {
            return None;
        }
        t.push(Running { id, ends, total, lang, label: label.clone(), wall, rings_as });
    }
    changed();
    let spawned = std::thread::Builder::new().name("timer".into()).spawn(move || {
        loop {
            let now = Instant::now();
            if !timers().iter().any(|r| r.id == id) {
                return;
            }
            if now >= ends {
                break;
            }
            std::thread::sleep((ends - now).min(Duration::from_millis(250)));
        }
        // Ended: taken off before it's said, so "how long is left" no longer counts it.
        let was_running = {
            let mut t = timers();
            let before = t.len();
            t.retain(|r| r.id != id);
            t.len() != before
        };
        changed();
        if was_running {
            done(Rung { what: rings_as.unwrap_or(What::Timer(total)), lang, label });
        }
    });
    if spawned.is_err() {
        timers().retain(|r| r.id != id);
        return None;
    }
    Some(id)
}

/// The time left on each timer, the soonest first, with each one's length.
pub fn left() -> Vec<(Duration, Duration)> {
    let now = Instant::now();
    let mut v: Vec<(Duration, Duration)> = timers().iter().map(|r| (r.ends.saturating_duration_since(now), r.total)).collect();
    v.sort();
    v
}

/// A running timer, for the AI's timer tool.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: u64,
    pub left: Duration,
    pub total: Duration,
    pub label: Option<String>,
}

/// Every running timer, the soonest first.
pub fn list() -> Vec<Listed> {
    let now = Instant::now();
    let mut v: Vec<(Instant, Listed)> =
        timers().iter().map(|r| (r.ends, Listed { id: r.id, left: r.ends.saturating_duration_since(now), total: r.total, label: r.label.clone() })).collect();
    v.sort_by_key(|(e, _)| *e);
    v.into_iter().map(|(_, l)| l).collect()
}

/// Cancels one timer. False when no timer has that number.
pub fn cancel(id: u64) -> bool {
    let gone = {
        let mut t = timers();
        let before = t.len();
        t.retain(|r| r.id != id);
        t.len() != before
    };
    if gone {
        changed();
    }
    gone
}

/// How many timers run.
pub fn count() -> usize {
    timers().len()
}

pub fn running() -> bool {
    !timers().is_empty()
}

/// Cancels every timer. Returns how many were running.
pub fn cancel_all() -> usize {
    let n = {
        let mut t = timers();
        let n = t.len();
        t.clear();
        n
    };
    if n > 0 {
        changed();
    }
    n
}

/// Something changed: the bubble shows it and clock.json keeps it.
fn changed() {
    crate::overlay::wake();
    super::store::save();
}

/// The running timers, for clock.json.
pub(super) fn kept() -> Vec<Kept> {
    timers().iter().map(|r| Kept { ends: r.wall, total: r.total, lang: r.lang, label: r.label.clone(), rings_as: r.rings_as }).collect()
}

/// A timer kept from before a restart runs on to its end; one that ended meanwhile is dropped.
pub(super) fn resume(k: Kept) -> bool {
    let Ok(left) = (k.ends - Utc::now()).to_std() else { return false };
    start_then(k.total, left.min(k.total), k.lang, k.label, k.rings_as, super::rang).is_some()
}

/// The next timer to end, for the bar.
pub fn sign() -> Option<Sign> {
    let now = Instant::now();
    let t = timers();
    let next = t.iter().min_by_key(|r| r.ends)?;
    Some(Sign { left: next.ends.saturating_duration_since(now), total: next.total, more: t.len() - 1, lang: next.lang, label: next.label.clone() })
}

/// "4:32", "1:05:00": the time left as a clock, rounded up to the second.
pub fn clock(left: Duration) -> String {
    let s = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    /// One test for the whole lifecycle: timers are shared by the process.
    #[test]
    fn set_count_down_ring_and_cancel() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        cancel_all();
        assert!(start(Duration::ZERO, "en", None).is_none());
        assert!(start(LONGEST + Duration::from_secs(1), "en", None).is_none());
        // A short one rings, once, and is gone after.
        let rang = Arc::new(AtomicBool::new(false));
        let r = rang.clone();
        start_then(Duration::from_millis(150), Duration::from_millis(150), "en", Some(" call mom ".into()), None, move |rung| r.store(rung.label.as_deref() == Some("call mom"), Ordering::SeqCst)).unwrap();
        assert!(running());
        let s = sign().unwrap();
        assert!(s.left <= Duration::from_millis(150) && s.more == 0 && s.lang == "en");
        std::thread::sleep(Duration::from_millis(600));
        assert!(rang.load(Ordering::SeqCst));
        assert!(!running() && sign().is_none());
        // Two at once: the soonest first; cancelling stops both, and neither rings.
        let rang = Arc::new(AtomicBool::new(false));
        let (a, b) = (rang.clone(), rang.clone());
        start_then(Duration::from_secs(300), Duration::from_secs(300), "es", None, None, move |_| a.store(true, Ordering::SeqCst)).unwrap();
        start_then(Duration::from_millis(300), Duration::from_millis(300), "es", Some("pasta".into()), None, move |_| b.store(true, Ordering::SeqCst)).unwrap();
        let l = left();
        assert_eq!(l.len(), 2);
        assert!(l[0].0 < l[1].0 && l[0].1 == Duration::from_millis(300));
        assert_eq!(sign().unwrap().more, 1);
        assert_eq!(sign().unwrap().label.as_deref(), Some("pasta"));
        // Listed soonest first; one cancelled by its number.
        let all = list();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].label.as_deref(), Some("pasta"));
        assert!(cancel(all[0].id) && !cancel(all[0].id));
        assert_eq!(list().len(), 1);
        assert_eq!(cancel_all(), 1);
        std::thread::sleep(Duration::from_millis(600));
        assert!(!rang.load(Ordering::SeqCst));
        assert_eq!(cancel_all(), 0);
        // At most MOST at once.
        for _ in 0..MOST {
            start(Duration::from_secs(60), "en", None).unwrap();
        }
        assert!(start(Duration::from_secs(60), "en", None).is_none());
        cancel_all();
    }

    /// A restart: the running timers, as clock.json keeps them, come back with the time they had
    /// left; one whose end passed while Panoram was closed doesn't.
    #[test]
    fn resume_after_a_restart() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        cancel_all();
        start(Duration::from_secs(600), "fr", Some("pâtes".into())).unwrap();
        let kept = kept();
        cancel_all();
        assert!(resume(kept[0].clone()));
        let l = list();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].total, l[0].label.as_deref()), (Duration::from_secs(600), Some("pâtes")));
        assert!(l[0].left <= Duration::from_secs(600) && l[0].left > Duration::from_secs(590));
        let ended = Kept { ends: Utc::now() - chrono::Duration::seconds(5), ..kept[0].clone() };
        assert!(!resume(ended));
        assert_eq!(cancel_all(), 1);
    }

    #[test]
    fn clock_rounds_up() {
        assert_eq!(clock(Duration::from_millis(272_400)), "4:33");
        assert_eq!(clock(Duration::from_secs(272)), "4:32");
        assert_eq!(clock(Duration::from_secs(3900)), "1:05:00");
        assert_eq!(clock(Duration::ZERO), "0:00");
    }
}

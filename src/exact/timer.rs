//! Timers set by voice ("set a timer for 5 minutes") or by the AI's timer tool ("remind me in 10
//! minutes to call mom", with a label): each runs on its own, rings when it ends (chime.rs `ring`)
//! and says so with its label, and the bar shows the next one to end with the time left and a
//! track that empties (bar_media.rs). They last while Panoram runs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
}

/// A timer that ended, for what rings and says so ([`on_ring`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Rung {
    pub total: Duration,
    pub lang: &'static str,
    pub label: Option<String>,
}

type Ringer = Arc<dyn Fn(Rung) + Send + Sync>;

/// What happens when a timer ends: set by the engine (ring, show and say it).
static RINGER: Mutex<Option<Ringer>> = Mutex::new(None);

/// Sets what happens when a timer ends, replacing what was set before.
pub fn on_ring(f: impl Fn(Rung) + Send + Sync + 'static) {
    *RINGER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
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

/// Starts a timer, which rings through [`on_ring`] when it ends. Returns its number; None when
/// it's too long or too many run.
pub fn start(total: Duration, lang: &'static str, label: Option<String>) -> Option<u64> {
    start_then(total, lang, label, |rung| {
        let ringer = RINGER.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match ringer {
            Some(r) => r(rung),
            // Before Pano has been awake: it rings all the same.
            None => crate::chime::ring(),
        }
    })
}

/// [`start`], with `done` run on the timer's own thread when it ends (not when it's cancelled).
fn start_then(total: Duration, lang: &'static str, label: Option<String>, done: impl FnOnce(Rung) + Send + 'static) -> Option<u64> {
    let label = label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
    if total.is_zero() || total > LONGEST {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let ends = Instant::now() + total;
    {
        let mut t = timers();
        if t.len() >= MOST {
            return None;
        }
        t.push(Running { id, ends, total, lang, label: label.clone() });
    }
    crate::overlay::wake();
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
        crate::overlay::wake();
        if was_running {
            done(Rung { total, lang, label });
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
        crate::overlay::wake();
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
        crate::overlay::wake();
    }
    n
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

    /// One test for the whole lifecycle: timers are shared by the process.
    #[test]
    fn set_count_down_ring_and_cancel() {
        let _one = super::super::tests::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        cancel_all();
        assert!(start(Duration::ZERO, "en", None).is_none());
        assert!(start(LONGEST + Duration::from_secs(1), "en", None).is_none());
        // A short one rings, once, and is gone after.
        let rang = Arc::new(AtomicBool::new(false));
        let r = rang.clone();
        start_then(Duration::from_millis(150), "en", Some(" call mom ".into()), move |rung| r.store(rung.label.as_deref() == Some("call mom"), Ordering::SeqCst)).unwrap();
        assert!(running());
        let s = sign().unwrap();
        assert!(s.left <= Duration::from_millis(150) && s.more == 0 && s.lang == "en");
        std::thread::sleep(Duration::from_millis(600));
        assert!(rang.load(Ordering::SeqCst));
        assert!(!running() && sign().is_none());
        // Two at once: the soonest first; cancelling stops both, and neither rings.
        let rang = Arc::new(AtomicBool::new(false));
        let (a, b) = (rang.clone(), rang.clone());
        start_then(Duration::from_secs(300), "es", None, move |_| a.store(true, Ordering::SeqCst)).unwrap();
        start_then(Duration::from_millis(300), "es", Some("pasta".into()), move |_| b.store(true, Ordering::SeqCst)).unwrap();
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

    #[test]
    fn clock_rounds_up() {
        assert_eq!(clock(Duration::from_millis(272_400)), "4:33");
        assert_eq!(clock(Duration::from_secs(272)), "4:32");
        assert_eq!(clock(Duration::from_secs(3900)), "1:05:00");
        assert_eq!(clock(Duration::ZERO), "0:00");
    }
}

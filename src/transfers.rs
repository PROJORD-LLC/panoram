//! What Panoram is downloading that someone may wait for: one list, shown by the progress
//! widget (widgets/progress.rs). Every download adds itself here (fetch.rs, the game model in
//! updates.rs, a Panoram update in main.rs) and the bar is woken when one starts, moves on by a
//! whole percent, ends or fails. A finished one stays a moment, a failed one a little longer.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a finished download stays in the list.
pub const DONE_FOR: Duration = Duration::from_secs(4);
/// How long a failed one stays.
pub const FAILED_FOR: Duration = Duration::from_secs(20);
/// With no size known, the bar is woken each time this much more has come.
const UNKNOWN_STEP: u64 = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Failed,
}

/// One download as the widget shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: u64,
    /// What it is, as Pano says it ("Pano's voice", "the speech model").
    pub what: String,
    /// Bytes done and in all (`total` is 0 while the size isn't known).
    pub done: u64,
    pub total: u64,
    pub state: State,
}

impl Seen {
    /// How far it is, 0 to 1, when the size is known.
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32)
    }
}

struct Entry {
    id: u64,
    what: String,
    done: AtomicU64,
    total: AtomicU64,
    /// Its state, and when it ended.
    end: Mutex<(State, Option<Instant>)>,
}

static LIST: Mutex<Vec<Arc<Entry>>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn wake() {
    crate::overlay::wake();
}

/// A download in the list while it runs. Dropped while running (stopped on purpose, or no
/// longer shown), it leaves the list with nothing to show; [`Transfer::finish`] and
/// [`Transfer::fail`] leave it there a moment with how it ended.
pub struct Transfer(Arc<Entry>);

/// Adds a download to the list.
pub fn start(what: &str) -> Transfer {
    let e = Arc::new(Entry { id: NEXT.fetch_add(1, Ordering::Relaxed), what: what.to_string(), done: 0.into(), total: 0.into(), end: Mutex::new((State::Running, None)) });
    if let Ok(mut l) = LIST.lock() {
        l.push(e.clone());
    }
    wake();
    Transfer(e)
}

impl Transfer {
    /// More to download (a file's size, once known).
    pub fn add_total(&self, n: u64) {
        if n > 0 {
            self.0.total.fetch_add(n, Ordering::Relaxed);
            wake();
        }
    }

    /// `n` more bytes came.
    pub fn add(&self, n: u64) {
        let before = self.0.done.fetch_add(n, Ordering::Relaxed);
        self.moved(before, before + n);
    }

    /// Where it is now, all of it known (a download counted elsewhere: the updater).
    pub fn set(&self, done: u64, total: u64) {
        let was_total = self.0.total.swap(total, Ordering::Relaxed);
        let before = self.0.done.swap(done, Ordering::Relaxed);
        if was_total != total {
            wake();
        } else {
            self.moved(before, done);
        }
    }

    /// Wakes the bar when the whole percent changes, or each step when the size isn't known.
    fn moved(&self, before: u64, now: u64) {
        let total = self.0.total.load(Ordering::Relaxed);
        let step = |b: u64| if total > 0 { b.min(total) * 100 / total } else { b / UNKNOWN_STEP };
        if step(before) != step(now) {
            wake();
        }
    }

    fn end(self, state: State) {
        if let Ok(mut e) = self.0.end.lock() {
            *e = (state, Some(Instant::now()));
        }
        wake();
    }

    /// It finished: shown done for a moment.
    pub fn finish(self) {
        self.end(State::Done);
    }

    /// It failed: shown failed for a little longer.
    pub fn fail(self) {
        self.end(State::Failed);
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        let running = self.0.end.lock().map(|e| e.0 == State::Running).unwrap_or(true);
        if running {
            if let Ok(mut l) = LIST.lock() {
                l.retain(|x| !Arc::ptr_eq(x, &self.0));
            }
            wake();
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests' downloads (fetch.rs's) stay out of the bar unless the test drawing it asks.
    pub static IN_THIS_BAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What the bar shows: the list, or in tests only for a bar that asked ([`IN_THIS_BAR`]).
pub fn for_bar() -> Vec<Seen> {
    #[cfg(test)]
    if !IN_THIS_BAR.get() {
        return vec![];
    }
    shown()
}

/// Empties the list (pictures of the bar).
#[cfg(test)]
pub fn clear() {
    if let Ok(mut l) = LIST.lock() {
        l.clear();
    }
}

/// The list now, oldest first, without what ended long enough ago.
pub fn shown() -> Vec<Seen> {
    let Ok(mut l) = LIST.lock() else { return vec![] };
    l.retain(|e| match e.end.lock().map(|x| x.clone()) {
        Ok((State::Done, Some(at))) => at.elapsed() < DONE_FOR,
        Ok((State::Failed, Some(at))) => at.elapsed() < FAILED_FOR,
        _ => true,
    });
    l.iter()
        .map(|e| Seen {
            id: e.id,
            what: e.what.clone(),
            done: e.done.load(Ordering::Relaxed),
            total: e.total.load(Ordering::Relaxed),
            state: e.end.lock().map(|x| x.0.clone()).unwrap_or(State::Running),
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Tests share the one list: each looks only at its own.
    pub(crate) fn mine(id: u64) -> Option<Seen> {
        shown().into_iter().find(|s| s.id == id)
    }

    #[test]
    fn a_download_is_listed_while_it_runs_and_for_a_moment_after() {
        let t = start("Pano's voice");
        let id = t.0.id;
        assert_eq!(mine(id).map(|s| (s.done, s.total, s.state)), Some((0, 0, State::Running)));
        t.add_total(200);
        t.add(50);
        let s = mine(id).unwrap();
        assert_eq!((s.done, s.total, s.fraction()), (50, 200, Some(0.25)));
        t.finish();
        assert_eq!(mine(id).map(|s| s.state), Some(State::Done), "a finished download stays a moment");
    }

    #[test]
    fn a_stopped_download_leaves_at_once_and_a_failed_one_stays() {
        let t = start("the speech model");
        let id = t.0.id;
        drop(t);
        assert_eq!(mine(id), None);
        let t = start("the speech model");
        let id = t.0.id;
        t.fail();
        assert_eq!(mine(id).map(|s| s.state), Some(State::Failed));
    }

    #[test]
    fn set_counts_a_download_measured_elsewhere() {
        let t = start("Panoram 9.9.9");
        t.set(30, 120);
        let s = mine(t.0.id).unwrap();
        assert_eq!((s.done, s.total), (30, 120));
        assert_eq!(s.fraction(), Some(0.25));
    }
}

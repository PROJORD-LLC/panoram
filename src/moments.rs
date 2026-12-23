//! Quiet moments, as events rather than timers: something Pano wants to say on its own (the
//! usage-data notice, usage_notice.rs) waits for the moment Panoram goes quiet, and checks its
//! own conditions then. Panoram goes quiet when Pano's voice stops (voice.rs), the last piece of
//! work ends (ui_state.rs `Busy`), a notice waiting for an answer is answered (`unpin`), or the
//! bar is cleared (`clear_all`).
//!
//! The places that report a moment only drop a note in a one-slot channel, so they never wait
//! and never run an asker while holding their own locks; the askers run on a thread of their own,
//! one moment at a time. Moments that come while one is being handled fold into one.

use crossbeam_channel::{Receiver, Sender};
use std::sync::{Mutex, OnceLock};

static TX: OnceLock<Sender<()>> = OnceLock::new();
static ASKERS: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Panoram just went quiet. Cheap, never blocks; nothing happens until an asker is added.
pub fn quiet() {
    if let Some(tx) = TX.get() {
        let _ = tx.try_send(());
    }
}

/// Runs `ask` at each quiet moment from now on, and once now (it may already be quiet).
pub fn on_quiet(ask: fn()) {
    if let Ok(mut a) = ASKERS.lock() {
        if !a.contains(&ask) {
            a.push(ask);
        }
    }
    TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let _ = std::thread::Builder::new().name("quiet-moments".into()).spawn(move || run(rx));
        tx
    });
    quiet();
}

fn run(rx: Receiver<()>) {
    while rx.recv().is_ok() {
        let askers = ASKERS.lock().map(|a| a.clone()).unwrap_or_default();
        for ask in askers {
            ask();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ASKED: AtomicUsize = AtomicUsize::new(0);

    fn count() {
        ASKED.fetch_add(1, Ordering::SeqCst);
    }

    /// An asker runs when added and at a later moment, without any timer.
    #[test]
    fn askers_run_on_moments() {
        super::on_quiet(count);
        let wait = |n: usize| {
            // A deadline only so a broken asker fails the test instead of hanging it.
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while ASKED.load(Ordering::SeqCst) < n && std::time::Instant::now() < until {
                std::thread::yield_now();
            }
            ASKED.load(Ordering::SeqCst) >= n
        };
        assert!(wait(1));
        super::quiet();
        assert!(wait(2));
    }
}

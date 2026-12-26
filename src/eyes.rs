//! Tier 1 "Eyes": non-AI frame-change detection. While a task runs, captures a tiny grayscale
//! thumbnail of the primary screen a few times a second and diffs it against the previous frame;
//! otherwise it sleeps until a task begins (actor.rs `TASKS_CHANGED`). No tokens, no network: it
//! only tells the rest of the program *when* the screen changed. Only tasks ask it (agent.rs).

use crate::screen;
use crate::ui_state::UiHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(350);
const THUMB_W: u32 = 192;
const THUMB_H: u32 = 108;
/// A thumbnail cell counts as changed when its brightness moves by more than this (0-255).
const PIXEL_DELTA: i16 = 22;
/// Fraction of the (unmasked) screen that must change to count as a "meaningful" change.
const CHANGE_THRESHOLD: f32 = 0.02;

/// Regions ignored by the diff, as fractions of the screen (x0, y0, x1, y1).
/// The clock and status icons tick constantly: the taskbar corner on Windows, the menu bar on a
/// Mac, the top panel (clock in the middle on GNOME, at the right elsewhere) on Linux.
#[cfg(windows)]
const MASKS: &[(f32, f32, f32, f32)] = &[(0.80, 0.94, 1.0, 1.0)];
#[cfg(target_os = "macos")]
const MASKS: &[(f32, f32, f32, f32)] = &[(0.60, 0.0, 1.0, 0.04)];
#[cfg(not(any(windows, target_os = "macos")))]
const MASKS: &[(f32, f32, f32, f32)] = &[(0.35, 0.0, 0.65, 0.05), (0.75, 0.0, 1.0, 0.05), (0.80, 0.94, 1.0, 1.0)];

struct State {
    seq: u64,
    last_change: Instant,
}

#[derive(Clone)]
pub struct Eyes {
    inner: Arc<(Mutex<State>, Condvar)>,
}

impl Eyes {
    pub fn spawn(running: Arc<AtomicBool>, ui: UiHandle) -> Eyes {
        let eyes = Eyes {
            inner: Arc::new((
                Mutex::new(State {
                    seq: 0,
                    last_change: Instant::now() - Duration::from_secs(60),
                }),
                Condvar::new(),
            )),
        };
        let me = eyes.clone();
        std::thread::Builder::new()
            .name("eyes".into())
            .spawn(move || me.run(running, ui))
            .expect("spawn eyes thread");
        eyes
    }

    fn run(&self, running: Arc<AtomicBool>, ui: UiHandle) {
        let monitor = match screen::primary_monitor() {
            Ok(m) => m,
            Err(e) => {
                ui.error(format!("Screen-change detection is off: {e}"));
                return;
            }
        };
        let mut prev: Option<Vec<u8>> = None;
        let mut mask: Option<Vec<bool>> = None;
        ui.log("Watching the screen for changes (on this computer, no AI).");

        while running.load(Ordering::Relaxed) {
            let seen = crate::actor::TASKS_CHANGED.seen();
            if !crate::actor::any_running() {
                // A change from before the task isn't one the task made.
                prev = None;
                crate::actor::TASKS_CHANGED.wait(seen);
                continue;
            }
            let t0 = Instant::now();
            if let Ok(mut img) = monitor.capture_image() {
                crate::screen::leave_out_bar(&mut img, monitor.x().unwrap_or(0), monitor.y().unwrap_or(0));
                let thumb = image::imageops::thumbnail(&img, THUMB_W, THUMB_H);
                let luma: Vec<u8> = thumb
                    .pixels()
                    .map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8)
                    .collect();
                let (tw, th) = (thumb.width(), thumb.height());
                let mask = mask.get_or_insert_with(|| build_mask(tw, th));
                if let Some(p) = &prev {
                    if p.len() == luma.len() {
                        let frac = changed_fraction(p, &luma, mask);
                        if frac >= CHANGE_THRESHOLD {
                            let (lock, cv) = &*self.inner;
                            if let Ok(mut s) = lock.lock() {
                                s.seq += 1;
                                s.last_change = Instant::now();
                            }
                            cv.notify_all();
                        }
                    }
                }
                prev = Some(luma);
            }
            let spent = t0.elapsed();
            if spent < POLL {
                std::thread::sleep(POLL - spent);
            }
        }
    }

    pub fn seq(&self) -> u64 {
        self.inner.0.lock().map(|s| s.seq).unwrap_or(0)
    }

    /// Wait until the screen has been still for `quiet` (animations finished, page loaded),
    /// giving up after `max`. Used before every screenshot sent to the model.
    pub fn wait_settled(&self, quiet: Duration, max: Duration) {
        // Give the UI a moment to start reacting to whatever was just done.
        std::thread::sleep(Duration::from_millis(120));
        self.wait_quiet(quiet, max);
    }

    /// Like `wait_settled`, without the initial pause: for when nothing was just done.
    /// Ends early when this thread's task is stopped (lanes.rs).
    pub fn wait_quiet(&self, quiet: Duration, max: Duration) {
        let deadline = Instant::now() + max;
        loop {
            if crate::lanes::stopped_here() {
                return;
            }
            let since = self
                .inner
                .0
                .lock()
                .map(|s| s.last_change.elapsed())
                .unwrap_or(quiet);
            if since >= quiet || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep((quiet - since).min(Duration::from_millis(100)));
        }
    }

    /// Block until the screen changes after `since_seq`, the timeout passes, or `cancel` is set.
    /// Returns true when a change was seen. This is the Tier 1 -> Tier 3 wake-up path.
    pub fn wait_for_change(&self, since_seq: u64, timeout: Duration, cancel: &AtomicBool) -> bool {
        let deadline = Instant::now() + timeout;
        let (lock, cv) = &*self.inner;
        let Ok(mut s) = lock.lock() else { return false };
        loop {
            if s.seq > since_seq {
                return true;
            }
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let wait = (deadline - now).min(Duration::from_millis(250));
            s = match cv.wait_timeout(s, wait) {
                Ok((g, _)) => g,
                Err(_) => return false,
            };
        }
    }
}

fn build_mask(w: u32, h: u32) -> Vec<bool> {
    let mut m = vec![false; (w * h) as usize];
    for &(x0, y0, x1, y1) in MASKS {
        let (ax, ay) = ((x0 * w as f32) as u32, (y0 * h as f32) as u32);
        let (bx, by) = (((x1 * w as f32) as u32).min(w), ((y1 * h as f32) as u32).min(h));
        for y in ay..by {
            for x in ax..bx {
                m[(y * w + x) as usize] = true;
            }
        }
    }
    m
}

fn changed_fraction(a: &[u8], b: &[u8], mask: &[bool]) -> f32 {
    let mut changed = 0usize;
    let mut total = 0usize;
    for i in 0..a.len() {
        if mask.get(i).copied().unwrap_or(false) {
            continue;
        }
        total += 1;
        if (a[i] as i16 - b[i] as i16).abs() > PIXEL_DELTA {
            changed += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        changed as f32 / total as f32
    }
}

//! Moves the bar off what matters on screen when it covers it: the sign-in code on the page
//! while Pano waits for the sign-in, and the text box the user is typing in. It looks about once a
//! second, only while the bar shows. The bar itself decides whether it may move: not while the
//! user holds it, has the pointer on it, or has just put it there (overlay.rs `Bar::uncover`).

use std::sync::Mutex;
use std::time::Duration;

/// The code to keep in view (letters and digits only, upper case), while Pano waits for a sign-in.
static CODE: Mutex<Option<String>> = Mutex::new(None);

/// Keep this code in view while the returned guard lives.
#[must_use]
pub fn watch_code(code: &str) -> Watching {
    if let Ok(mut c) = CODE.lock() {
        *c = Some(squash(code));
    }
    Watching
}

/// Stops watching for the code when dropped.
pub struct Watching;

impl Drop for Watching {
    fn drop(&mut self) {
        if let Ok(mut c) = CODE.lock() {
            *c = None;
        }
    }
}

/// Letters and digits only, upper case: "abcd-efgh" and "ABCD EFGH" read the same.
fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect()
}

/// Whether two rectangles (left, top, right, bottom) overlap.
fn overlaps(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Starts the watch (once; the bar calls this as it runs).
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        spawn();
    });
}

fn spawn() {
    std::thread::Builder::new()
        .name("uncover".into())
        .spawn(|| loop {
            std::thread::sleep(Duration::from_millis(900));
            check();
        })
        .ok();
}

fn check() {
    let Some(bar) = crate::overlay::bar_rect() else { return };
    // The bar is in pixels; what's on screen is read in input units (points on a Mac).
    let ipp = crate::screen::input_per_pixel();
    let to_input = |v: i32| (v as f64 * ipp).round() as i32;
    let to_px = |v: i32| (v as f64 / ipp).round() as i32;
    let code = CODE.lock().ok().and_then(|c| c.clone());
    if let Some(code) = code {
        // The bar is left out of screen reads, so this is the page under it.
        let under = crate::screen_guard::read_box(bar.map(to_input));
        if under.is_some_and(|t| squash(&t).contains(&code)) {
            crate::overlay::uncover(bar);
            return;
        }
    }
    let field = crate::screen_guard::focused().filter(|e| e.role == crate::screen_guard::Role::Field).and_then(|e| e.rect);
    if let Some(r) = field.map(|r| r.map(to_px)) {
        // A box as big as a page (a document, an editor) is covered wherever the bar goes.
        let small = (r[3] - r[1]) < 4 * (bar[3] - bar[1]).max(48) && (r[2] - r[0]) < 1400;
        if small && overlaps(r, bar) {
            crate::overlay::uncover(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_code_however_it_is_spaced() {
        assert_eq!(squash("abcd-efgh"), "ABCDEFGH");
        assert!(squash("Your code: ABCD EFGH\nApprove").contains(&squash("abcd-efgh")));
    }

    #[test]
    fn tells_overlap() {
        assert!(overlaps([0, 0, 10, 10], [5, 5, 20, 20]));
        assert!(!overlaps([0, 0, 10, 10], [10, 0, 20, 10]));
    }
}

//! Moves the bar off what matters on screen when it covers it: the sign-in code on the page
//! while Pano waits for the sign-in, and the text box the user is typing in. It looks about once a
//! second, only while the bar shows. The bar itself decides whether it may move: not while the
//! user holds it, has the pointer on it, or has just put it there (overlay.rs `Bar::uncover`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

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

/// How long after Pano opens a page the bar keeps off what's on it.
const PAGE_WATCH: Duration = Duration::from_secs(45);
/// How often the page under the bar is read meanwhile.
const PAGE_EVERY: Duration = Duration::from_secs(2);

/// Until when the bar keeps off the page Pano opened, and when it last looked.
static PAGE: Mutex<Option<(Instant, Option<Instant>)>> = Mutex::new(None);

/// Pano opened a page for the user (a sign-in, a key page): for a while, the bar moves to the
/// spot that covers least of it.
pub fn page_opened() {
    if let Ok(mut p) = PAGE.lock() {
        *p = Some((Instant::now() + PAGE_WATCH, None));
    }
}

/// Whether it's time to read the page under the bar again.
fn page_due() -> bool {
    let Ok(mut p) = PAGE.lock() else { return false };
    match *p {
        Some((until, _)) if Instant::now() > until => {
            *p = None;
            false
        }
        Some((until, last)) if last.is_none_or(|t| t.elapsed() >= PAGE_EVERY) => {
            *p = Some((until, Some(Instant::now())));
            true
        }
        _ => false,
    }
}

/// How much is written in a box on screen (letters and digits), as read there.
fn text_in(r: [i32; 4]) -> usize {
    crate::screen_guard::read_box(r).map_or(0, |t| t.chars().filter(|c| c.is_alphanumeric()).count())
}

/// The spot to go to: the one with clearly less written under it than under the bar now, and
/// the least of all. None when the bar covers little, or nowhere is better.
fn better_spot(here: usize, others: &[(bool, crate::ui_state::Col, usize)]) -> Option<(bool, crate::ui_state::Col)> {
    if here < 6 {
        return None;
    }
    let best = others.iter().min_by_key(|o| o.2)?;
    (best.2 * 2 < here).then_some((best.0, best.1))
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
    // A page Pano opened: off its words, buttons and boxes, to the spot covering least of them.
    if page_due() {
        let here = text_in(bar.map(to_input));
        if here >= 6 {
            let centre = ((bar[0] + bar[2]) / 2, (bar[1] + bar[3]) / 2);
            let others: Vec<_> = crate::overlay::spots()
                .into_iter()
                .filter(|(_, _, r)| !(r[0] <= centre.0 && centre.0 <= r[2] && r[1] <= centre.1 && centre.1 <= r[3]))
                .map(|(top, col, r)| (top, col, text_in(r.map(to_input))))
                .collect();
            if let Some((top, col)) = better_spot(here, &others) {
                crate::overlay::uncover_to(top, col);
                return;
            }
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
    fn goes_where_least_is_covered() {
        use crate::ui_state::Col;
        let others = [(true, Col::Left, 40), (false, Col::Right, 0), (false, Col::Left, 12)];
        assert_eq!(better_spot(30, &others), Some((false, Col::Right)));
        assert_eq!(better_spot(3, &others), None, "covers almost nothing: stays");
        assert_eq!(better_spot(30, &[(true, Col::Left, 20)]), None, "nowhere clearly better");
    }

    #[test]
    fn tells_overlap() {
        assert!(overlaps([0, 0, 10, 10], [5, 5, 20, 20]));
        assert!(!overlaps([0, 0, 10, 10], [10, 0, 20, 10]));
    }
}

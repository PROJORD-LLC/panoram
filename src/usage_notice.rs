//! Tells people who shared usage data that it stopped (owner, Dec 23, 2026). Usage data merged
//! into the Training Program (telemetry.rs `SENDS_EVENTS`), so a copy with `share_usage` on sends
//! nothing now. Once, after the update that ships the merge, Pano says so at the first quiet
//! moment after the terms are agreed (moments.rs: Pano stops speaking, work ends, a question is
//! answered or the bar is cleared): not while busy, speaking or with another question up. The
//! window then keeps `usage_merge_told` in config.json ([`take_told`]), so it's never said again.

use crate::ui_state::{Tone, UiHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Said to someone who's in the Training Program.
pub const MEMBER: &str =
    "Usage data isn't sent on its own anymore. How you use Panoram now reaches Projord only through the Training Program, which you're already in.";
/// Said to someone who isn't.
pub const NOT_MEMBER: &str =
    "Usage data isn't sent on its own anymore. How you use Panoram now reaches Projord only through the Training Program, and you can ask me to join it anytime.";

/// The asker is running (one per Panoram, whichever engine started it).
static STARTED: AtomicBool = AtomicBool::new(false);
/// Said: the window marks it in config.json.
static TOLD: AtomicBool = AtomicBool::new(false);
/// Said, and not yet taken by the window.
static TO_MARK: AtomicBool = AtomicBool::new(false);
/// Where to show and say it: the latest engine's.
static VOICE: Mutex<Option<(UiHandle, crate::voice::Speak)>> = Mutex::new(None);

/// What to say, for a member or not.
pub fn line(member: bool) -> &'static str {
    if member {
        MEMBER
    } else {
        NOT_MEMBER
    }
}

/// Whether this copy still has to be told: it shared usage data, and hasn't been told.
fn due(cfg: &crate::config::Config) -> bool {
    cfg.share_usage && !cfg.usage_merge_told
}

/// Called with the engine's voice (engine.rs, at start): from then on, each quiet moment checks
/// whether to say it.
pub fn set_voice(ui: &UiHandle, speak: &crate::voice::Speak) {
    if TOLD.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui.clone(), speak.clone()));
    }
    if !STARTED.swap(true, Ordering::SeqCst) {
        if !due(&crate::config::Config::load()) {
            TOLD.store(true, Ordering::SeqCst);
            return;
        }
        crate::moments::on_quiet(ask);
    }
}

/// At a quiet moment: says it if it's still due and nothing else is going on.
fn ask() {
    if TOLD.load(Ordering::SeqCst) || !crate::agreement::accepted() || crate::voice::speaking_now() {
        return;
    }
    let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) else { return };
    let shown = ui.captions().get_full();
    if ui.captions().is_busy() || shown.pinned || shown.tone == Tone::Confirm {
        return;
    }
    if TOLD.swap(true, Ordering::SeqCst) {
        return;
    }
    let said = line(crate::tester::joined());
    crate::logs::append("usage", "told that usage data is now part of the Training Program");
    ui.message(said);
    let _ = speak.send(said.to_string());
    TO_MARK.store(true, Ordering::SeqCst);
}

/// Whether it was just said: the window sets `usage_merge_told` and saves (once).
pub fn take_told() -> bool {
    TO_MARK.swap(false, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn said_once_to_those_who_shared() {
        let mut cfg = crate::config::Config::default();
        assert!(!due(&cfg));
        cfg.share_usage = true;
        assert!(due(&cfg));
        cfg.usage_merge_told = true;
        assert!(!due(&cfg));
    }

    /// The Training Program is coming to every platform: neither line ties it to one, and neither
    /// tells people the exact words to say.
    #[test]
    fn lines_name_the_training_program_only() {
        for m in [true, false] {
            let l = line(m);
            assert!(l.contains("Training Program"), "{l}");
            for w in ["Windows", "Mac", "Linux", "\u{201c}", "\"", "\u{2014}"] {
                assert!(!l.contains(w), "{l}");
            }
        }
    }
}

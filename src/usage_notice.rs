//! Tells people who shared usage data that it stopped (owner, Dec 23, 2026). Usage data merged
//! into the Training Program (telemetry.rs `SENDS_EVENTS`), so a copy with `share_usage` on sends
//! nothing now. Once, after the update that ships the merge, Pano says so at the first idle moment
//! after the terms are agreed, the way connectors/terms.rs asks: not while busy, speaking or with
//! another question up. The window then keeps `usage_merge_told` in config.json ([`take_told`]),
//! so it's never said again.

use crate::ui_state::{Tone, UiHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

/// Called with the engine's voice (engine.rs, at start). Waits for an idle moment, then says it
/// once.
pub fn set_voice(ui: &UiHandle, speak: &crate::voice::Speak) {
    if !due(&crate::config::Config::load()) || TOLD.load(Ordering::SeqCst) || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let (ui, speak) = (ui.clone(), speak.clone());
    let _ = std::thread::Builder::new().name("usage-notice".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(7));
        if !crate::agreement::accepted() || crate::voice::speaking_now() {
            continue;
        }
        let shown = ui.captions().get_full();
        if ui.captions().is_busy() || shown.pinned || shown.tone == Tone::Confirm {
            continue;
        }
        let said = line(crate::tester::joined());
        crate::logs::append("usage", "told that usage data is now part of the Training Program");
        ui.message(said);
        let _ = speak.send(said.to_string());
        TOLD.store(true, Ordering::SeqCst);
        return;
    });
}

/// Whether it was just said: the window sets `usage_merge_told` and saves (once).
pub fn take_told() -> bool {
    TOLD.swap(false, Ordering::SeqCst)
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

//! How long Pano takes to answer: from the end of what the person said (their last voiced
//! frame, not the end of the quiet that closes it) to Pano's first sound, logged as one line:
//!
//! "answered in 0.71 s: waiting 0.12, hearing 0.05, routing 0.00, model 0.00, voice 0.15"
//!
//! - waiting: the quiet that closes what was said (ears.rs);
//! - hearing: turning it into words, and the checks on it (ears.rs);
//! - routing: deciding what it is, by the router or a path on this computer;
//! - model: from there to the reply's text reaching the voice (the main model, or nothing);
//! - voice: from the reply's text to its first sound (voice.rs).
//!
//! Stamping: ears.rs fills [`Timing`] in each `Heard`; the engine calls [`begin`] as it takes
//! one, [`routed`] once it knows what the utterance is (any router, local or online, stamps it
//! the same way); the voice calls [`first_sound`]. A stage with no stamp counts as nothing.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// When each part of hearing an utterance ended.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// The last frame with a voice in it.
    pub spoke_until: Instant,
    /// The quiet after it closed the utterance.
    pub closed: Instant,
    /// Its words were ready.
    pub heard: Instant,
}

impl Timing {
    /// All now: for an utterance not heard through the microphone (typed, a test).
    pub fn now() -> Timing {
        let t = Instant::now();
        Timing { spoke_until: t, closed: t, heard: t }
    }
}

struct Pending {
    t: Timing,
    routed: Option<Instant>,
}

static NOW: Mutex<Option<Pending>> = Mutex::new(None);

/// A reply's first sound later than this after the words were ready belongs to something else
/// (the utterance was ignored, and Pano spoke later of its own accord).
const WITHIN: Duration = Duration::from_secs(20);

/// The engine took an utterance: what Pano says next is timed from it.
pub fn begin(t: Timing) {
    if let Ok(mut n) = NOW.lock() {
        *n = Some(Pending { t, routed: None });
    }
}

/// It's known what the utterance is (routed, or taken by a path on this computer).
pub fn routed() {
    if let Ok(mut n) = NOW.lock() {
        if let Some(p) = n.as_mut() {
            p.routed.get_or_insert_with(Instant::now);
        }
    }
}

/// The voice took up a reply at `asked` and its first sound plays now: the line for the log, once
/// per utterance.
pub fn first_sound(asked: Instant) -> Option<String> {
    let p = NOW.lock().ok()?.take()?;
    let now = Instant::now();
    if now.duration_since(p.t.heard) > WITHIN || asked < p.t.heard {
        return None;
    }
    Some(line(&p, asked, now))
}

fn line(p: &Pending, asked: Instant, sound: Instant) -> String {
    let secs = |a: Instant, b: Instant| b.saturating_duration_since(a).as_secs_f32();
    let routed = p.routed.unwrap_or(p.t.heard).clamp(p.t.heard, asked);
    format!(
        "answered in {:.2} s: waiting {:.2}, hearing {:.2}, routing {:.2}, model {:.2}, voice {:.2}",
        secs(p.t.spoke_until, sound),
        secs(p.t.spoke_until, p.t.closed),
        secs(p.t.closed, p.t.heard),
        secs(p.t.heard, routed),
        secs(routed, asked),
        secs(asked, sound),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stages_add_up() {
        let s = Instant::now();
        let ms = |n: u64| s + Duration::from_millis(n);
        let p = Pending { t: Timing { spoke_until: s, closed: ms(120), heard: ms(170) }, routed: Some(ms(180)) };
        assert_eq!(line(&p, ms(900), ms(1050)), "answered in 1.05 s: waiting 0.12, hearing 0.05, routing 0.01, model 0.72, voice 0.15");
        // Nothing routed: a path on this computer, counted as no routing.
        let p = Pending { routed: None, ..p };
        assert_eq!(line(&p, ms(200), ms(350)), "answered in 0.35 s: waiting 0.12, hearing 0.05, routing 0.00, model 0.03, voice 0.15");
    }

    #[test]
    fn timed_once_and_only_from_its_own_utterance() {
        begin(Timing::now());
        let asked = Instant::now();
        assert!(first_sound(asked).is_some());
        assert!(first_sound(asked).is_none(), "the next sound isn't the answer again");
        // A reply taken up before the words were ready is an older one.
        let early = Instant::now();
        std::thread::sleep(Duration::from_millis(2));
        begin(Timing::now());
        assert!(first_sound(early).is_none());
    }
}

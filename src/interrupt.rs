//! Pano stops when you start talking, like a person would.
//!
//! The ears hand every 30 ms of microphone sound here while Pano is speaking. Pano's own voice
//! comes back through the mic too, so each frame is compared with what Pano was playing just
//! before (Panoram has it exactly, speaker.rs): sound well above what that echo explains is
//! someone else.
//!
//! - At once: Pano fades down within about 100 ms of the first voiced sound that isn't its own.
//!   A thud, a tap or a door (no pitch) doesn't fade it at all.
//! - A short sound that turns out not to be talking brings it back up.
//! - Real speech (a voice's pitch for a few frames) makes it stop: it finishes the syllable it's
//!   on, with the consonants that close it, then stops with a short fade, never a click.
//! - It keeps the rest until the sound is written out: words drop it, and anything else (a laugh,
//!   a cough, its own voice) lets it carry on from where it went quiet (ears.rs, [`only_sounds`]).
//!
//! How it stops can be changed for listening tests (PANORAM_STOP): `plain` stops at once with a
//! 12 ms fade and no fading down first, `fade` fades down then stops at once once it's sure,
//! `syllable` (the default) fades down then finishes the syllable.

use crate::speaker::Control;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Pano is reading something that has to be heard whole (the terms): talking over it neither
/// fades nor stops it.
static HELD: AtomicBool = AtomicBool::new(false);

/// Whether talking over Pano is ignored right now.
pub fn held() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// Pano can't be talked over until the returned guard is dropped.
pub fn hold() -> Hold {
    HELD.store(true, Ordering::Relaxed);
    Hold
}

pub struct Hold;

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.store(false, Ordering::Relaxed);
    }
}

/// Frames of someone else's sound (30 ms each) before Pano fades down.
const DUCK_FRAMES: usize = 2;
/// Pitched frames of someone else's voice before Pano stops.
const STOP_PITCHED: usize = 4;
/// Quiet frames after which a fade-down is undone (a cough, a door).
const RESUME_FRAMES: usize = 8;
/// How loud Pano gets while it's deciding.
const DUCKED: f32 = 0.18;
/// Sound this many times above the echo Pano's own voice explains is someone else.
const OVER_ECHO: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Plain,
    Fade,
    Syllable,
}

impl Mode {
    pub fn from_env() -> Mode {
        match std::env::var("PANORAM_STOP").as_deref() {
            Ok("plain") => Mode::Plain,
            Ok("fade") => Mode::Fade,
            _ => Mode::Syllable,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Act {
    None,
    Duck,
    Resume,
    /// Stopped; how long until it's silent.
    Stop(Duration),
}

pub struct Watch {
    mode: Mode,
    /// How loud Pano's echo is at the mic for how loud it plays (learned while it talks).
    coupling: f32,
    learned: usize,
    other: usize,
    pitched: usize,
    quiet: usize,
    ducked: bool,
    stopped: bool,
    /// When someone else's sound began, for measuring.
    pub onset: Option<Instant>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch::new(Mode::from_env())
    }
}

fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

impl Watch {
    pub fn new(mode: Mode) -> Watch {
        Watch { mode, coupling: 0.0, learned: 0, other: 0, pitched: 0, quiet: 0, ducked: false, stopped: false, onset: None }
    }

    /// Whether Pano is faded down, deciding.
    pub fn ducked(&self) -> bool {
        self.ducked
    }

    /// Pano started or stopped a reply: start over (the room's echo is kept).
    pub fn reset(&mut self) {
        self.other = 0;
        self.pitched = 0;
        self.quiet = 0;
        self.ducked = false;
        self.stopped = false;
        self.onset = None;
    }

    /// The loudest 30 ms of what Pano played in the 300 ms before now: the echo can arrive any
    /// time in that window (speaker and mic delays).
    fn echo_level(played: &[f32]) -> f32 {
        let w = 720; // 30 ms at 24 kHz
        played.chunks(240).enumerate().map(|(i, _)| rms(&played[i * 240..(i * 240 + w).min(played.len())])).fold(0.0, f32::max)
    }

    /// One frame of the mic. `mic_rms` is its loudness, `voiced` whether it's above the room's
    /// noise, `pitched` whether it has a voice's steady pitch, `played` what Pano played over the
    /// 330 ms before now (24 kHz). Acts on `ctl`.
    pub fn frame(&mut self, mic_rms: f32, voiced: bool, pitched: bool, played: &[f32], ctl: Option<&Control>) -> Act {
        if self.stopped {
            return Act::None;
        }
        let echo = Self::echo_level(played);
        let ratio = if echo > 1e-4 { mic_rms / echo } else { f32::INFINITY };
        // Learn the echo from frames that look like it: the first few while Pano plays (nobody
        // interrupts in the first tenth of a second), then any frame close to what's known.
        let learning = self.learned < 5 && echo > 1e-3;
        let someone = voiced && !learning && (echo <= 1e-4 || mic_rms > OVER_ECHO * self.coupling.max(0.01) * echo);
        // Only from frames close to the echo already known: quieter talking nearby (louder than the
        // echo, under the "someone" line) taught it a louder echo each time, until talking over
        // Pano no longer stopped it.
        if voiced && echo > 1e-3 && !someone && ratio.is_finite() && (self.learned < 5 || ratio <= self.coupling * 1.5) {
            self.coupling = if self.learned == 0 { ratio } else { self.coupling * 0.9 + ratio.min(self.coupling * 1.5) * 0.1 };
            self.learned += 1;
        }
        if someone {
            if self.other == 0 {
                self.onset = Some(Instant::now() - Duration::from_millis(30));
            }
            self.other += 1;
            self.quiet = 0;
            if pitched {
                self.pitched += 1;
            }
        } else {
            self.quiet += 1;
        }
        // A short sound that went away (before Pano faded down) is forgotten.
        if !self.ducked && self.quiet >= RESUME_FRAMES {
            self.other = 0;
            self.pitched = 0;
            self.onset = None;
        }
        let Some(ctl) = ctl else { return Act::None };
        match self.mode {
            Mode::Plain => {
                if self.other >= DUCK_FRAMES && self.pitched >= 1 {
                    self.stopped = true;
                    ctl.stop();
                    return Act::Stop(Duration::from_millis(12));
                }
            }
            Mode::Fade | Mode::Syllable => {
                // Only a voice fades it down: a thud or a tap (no pitch) leaves it alone.
                if !self.ducked && self.other >= DUCK_FRAMES && self.pitched >= 1 {
                    self.ducked = true;
                    ctl.fade_to(DUCKED, crate::fade::DOWN_MS);
                    return Act::Duck;
                }
                if self.ducked && self.pitched >= STOP_PITCHED {
                    self.stopped = true;
                    let left = if self.mode == Mode::Fade {
                        ctl.stop();
                        12 * 24
                    } else {
                        ctl.hold_at_mark(12 * 24)
                    };
                    return Act::Stop(Duration::from_secs_f32(left as f32 / 24_000.0));
                }
                if self.ducked && self.quiet >= RESUME_FRAMES {
                    self.ducked = false;
                    self.other = 0;
                    self.pitched = 0;
                    self.onset = None;
                    ctl.fade_to(1.0, crate::fade::UP_MS);
                    return Act::Resume;
                }
            }
        }
        Act::None
    }
}

/// Whether what was heard is a laugh or a sound written out ("(laughs)", "[coughs]", "Hahaha!"),
/// with no words in it: it shouldn't stop Pano.
pub fn only_sounds(text: &str) -> bool {
    let (mut words, mut laughs, mut sounds) = (0, 0, 0);
    let mut end_word = |w: &mut String, inside: bool| {
        if !w.is_empty() {
            if inside {
                sounds += 1;
            } else if is_laugh(w) {
                laughs += 1;
            } else {
                words += 1;
            }
            w.clear();
        }
    };
    let mut inside: Option<char> = None;
    let mut word = String::new();
    for c in text.chars() {
        match (c, inside) {
            ('(' | '[' | '*' | '\u{266a}', None) => {
                end_word(&mut word, false);
                inside = Some(match c {
                    '(' => ')',
                    '[' => ']',
                    other => other,
                });
            }
            (c, Some(close)) if c == close => {
                end_word(&mut word, true);
                inside = None;
            }
            (c, _) if c.is_alphanumeric() || c == '\'' => word.extend(c.to_lowercase()),
            _ => end_word(&mut word, inside.is_some()),
        }
    }
    end_word(&mut word, inside.is_some());
    // "He." alone is more likely a word than a laugh.
    words == 0 && (sounds > 0 || laughs > 1 || (laughs == 1 && text.trim().len() > 3))
}

/// "ha", "haha", "heh", "hehehe", "ahaha", "hoho": only h and a, e or o, with both.
fn is_laugh(word: &str) -> bool {
    let w = word.strip_prefix('a').unwrap_or(word);
    w.starts_with('h') && w.chars().all(|c| matches!(c, 'h' | 'a' | 'e' | 'o')) && w.chars().any(|c| c != 'h')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_laugh_isnt_words() {
        for laugh in ["Hahaha!", "Ha ha ha.", "(laughs)", "[LAUGHTER]", "*wheezes*", "Heh heh.", "Ahahaha", "(laughing) Ha!"] {
            assert!(only_sounds(laugh), "{laugh}");
        }
        for words in ["He.", "Hi.", "Ha, stop.", "Hold on", "(laughs) wait, what?", "Oh", "Hey", ""] {
            assert!(!only_sounds(words), "{words}");
        }
    }

    fn tone(amp: f32) -> Vec<f32> {
        (0..7920).map(|i| amp * (i as f32 * 0.05).sin()).collect()
    }

    #[test]
    fn own_echo_never_stops_it() {
        let mut w = Watch::new(Mode::Syllable);
        let played = tone(0.3);
        // The mic hears Pano at a tenth of its level, a little louder or softer each frame.
        for i in 0..200 {
            let mic = 0.3 * 0.707 * 0.1 * (1.0 + 0.3 * ((i as f32) * 0.7).sin());
            assert_eq!(w.frame(mic, true, true, &played, None), Act::None, "frame {i}");
            assert!(w.other == 0, "frame {i} taken for someone else");
        }
    }

    #[test]
    fn a_voice_over_it_stops_it_and_a_cough_doesnt() {
        let played = tone(0.3);
        let echo = 0.3 * 0.707 * 0.1;
        let mut w = Watch::new(Mode::Syllable);
        for _ in 0..20 {
            w.frame(echo, true, true, &played, None);
        }
        // A cough: loud, no pitch, two frames; then quiet.
        let mut someone = 0;
        for i in 0..12 {
            let loud = i < 2;
            w.frame(if loud { echo * 10.0 } else { echo }, true, false, &played, None);
            someone += w.other.min(1);
        }
        assert!(someone > 0 && w.other == 0 && w.pitched == 0, "the cough was forgotten");
        // A voice: loud and pitched.
        for _ in 0..STOP_PITCHED {
            w.frame(echo * 8.0, true, true, &played, None);
        }
        assert!(w.pitched >= STOP_PITCHED);
    }

    /// Quieter talking nearby (under the "someone" line) for a long while mustn't teach it that
    /// the echo is louder: then a voice over Pano no longer stopped it at all.
    #[test]
    fn talk_nearby_doesnt_raise_the_bar() {
        let played = tone(0.3);
        let echo = 0.3 * 0.707 * 0.1;
        let mut w = Watch::new(Mode::Syllable);
        for _ in 0..20 {
            w.frame(echo, true, true, &played, None);
        }
        for _ in 0..400 {
            w.frame(echo * 3.0, true, true, &played, None);
        }
        w.reset();
        for _ in 0..DUCK_FRAMES {
            w.frame(echo * 6.0, true, true, &played, None);
        }
        assert!(w.other >= DUCK_FRAMES, "a voice over Pano wasn't heard as someone");
    }

    /// A phone set down on the desk: loud, short, no pitch. Pano doesn't even fade.
    #[test]
    fn a_thud_doesnt_fade_it() {
        let played = tone(0.3);
        let echo = 0.3 * 0.707 * 0.1;
        let mut w = Watch::new(Mode::Syllable);
        for _ in 0..20 {
            w.frame(echo, true, true, &played, None);
        }
        for i in 0..6 {
            w.frame(if i < 3 { echo * 20.0 } else { echo }, true, false, &played, None);
            assert!(!w.ducked(), "frame {i}");
            assert!(!(w.other >= DUCK_FRAMES && w.pitched >= 1), "frame {i} would fade it");
        }
    }
}

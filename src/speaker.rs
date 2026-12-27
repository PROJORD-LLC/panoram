//! Plays Pano's voice on the default speakers, moving to others when they're picked
//! (audio_devices.rs `hold`): 24 kHz samples queued as they're made, resampled to the device's
//! rate. It can fade the voice down and back up, and stop at a given sample with
//! a short fade (never a click), which is how Pano stops when it's interrupted (interrupt.rs).
//! It also keeps the last few seconds it played, so the ears can tell Pano's voice coming back
//! through the mic from the user's.

use cpal::traits::{DeviceTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use crate::fade::Fade;

pub const RATE: usize = crate::neural::kokoro::RATE as usize;
/// The fade at a stop: 12 ms, short enough to sound like a stop and long enough not to click.
const STOP_FADE: usize = RATE * 12 / 1000;
/// The fade in as Pano starts speaking after a quiet spell (ms): too short to hear as a fade.
const START_FADE: f32 = 10.0;
/// The fade in as Pano carries on after being held (ms).
const CARRY_ON_FADE: f32 = 40.0;
/// Played samples kept for comparing with the microphone.
const KEEP: usize = RATE * 3;

struct State {
    /// Samples from index `start` on: played ones (kept for comparing) and the ones still to play.
    buf: VecDeque<f32>,
    start: u64,
    /// Where playback is, in 24 kHz samples (fractional for resampling).
    pos: f64,
    /// The voice's volume (crate::fade, Panoram's one fade).
    fade: Fade,
    /// Silence from this sample on (with the stop fade before it).
    stop_at: Option<u64>,
    /// Held quiet at this sample, keeping the rest: someone made a sound over Pano, and until
    /// it's known whether they said something, it may carry on from here (interrupt.rs).
    hold_at: Option<u64>,
    /// Allowed places to stop (ends of syllables and words), as sample indices, in order.
    marks: VecDeque<u64>,
    /// Stopped for good: what's still pushed for the same reply is dropped, not played, until the
    /// next one starts ([`Control::start`]). A sentence being made as the stop came played after it.
    closed: bool,
}

impl State {
    fn end(&self) -> u64 {
        self.start + self.buf.len() as u64
    }

    /// Whether it's at the place it's held at.
    fn holding(&self) -> bool {
        self.hold_at.is_some_and(|h| self.pos as u64 >= h)
    }

    fn next(&mut self) -> f32 {
        let i = self.pos as u64;
        if self.holding() {
            return 0.0;
        }
        if i + 1 >= self.end() || self.stop_at.is_some_and(|s| i >= s) {
            if self.stop_at.is_some_and(|s| i >= s) {
                // Everything after the stop is dropped.
                let keep = (i.saturating_sub(self.start)) as usize;
                self.buf.truncate(keep.min(self.buf.len()));
                self.stop_at = None;
                self.marks.clear();
                self.fade.set(1.0);
            }
            return 0.0;
        }
        let f = (self.pos - i as f64) as f32;
        let a = self.buf[(i - self.start) as usize];
        let b = self.buf[(i + 1 - self.start) as usize];
        let mut v = a + (b - a) * f;
        v *= self.fade.next();
        if let Some(s) = self.stop_at.into_iter().chain(self.hold_at).min() {
            let left = s.saturating_sub(i) as f32;
            if left < STOP_FADE as f32 {
                v *= left / STOP_FADE as f32;
            }
        }
        v
    }
}

/// The speakers, while this is kept.
pub struct Speaker {
    pub ctl: Control,
    _held: crate::audio_devices::Held,
}

/// What other threads use to queue, fade and stop the voice.
#[derive(Clone)]
pub struct Control {
    state: Arc<Mutex<State>>,
    /// Samples handed to the device so far, and when the last were.
    played: Arc<AtomicU64>,
    last_call: Arc<Mutex<Instant>>,
}

impl Speaker {
    /// Opens the default speakers, and the ones in use whenever they change. None when there are
    /// none, or they refuse.
    pub fn open() -> Option<Speaker> {
        let state = Arc::new(Mutex::new(State {
            buf: VecDeque::new(),
            start: 0,
            pos: 0.0,
            fade: Fade::new(1.0),
            stop_at: None,
            hold_at: None,
            marks: VecDeque::new(),
            closed: false,
        }));
        let played = Arc::new(AtomicU64::new(0));
        let last_call = Arc::new(Mutex::new(Instant::now()));
        let ctl = Control { state, played, last_call };
        let c = ctl.clone();
        let held = crate::audio_devices::hold("voice", crate::audio_devices::On::Speakers, move |lost| open_stream(&c, lost));
        if let Err(e) = &held {
            crate::logs::append("voice", &format!("the speakers wouldn't open: {e}"));
        }
        Some(Speaker { ctl, _held: held.ok()? })
    }
}

/// One stream on the speakers in use, playing from `ctl`'s queue at the device's rate.
fn open_stream(ctl: &Control, lost: &crate::audio_devices::Lost) -> Result<cpal::Stream, String> {
    let device = crate::audio_devices::output().ok_or("no speakers")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config = config.config();
    let ch = config.channels as usize;
    let step = RATE as f64 / config.sample_rate as f64;
    let fill = {
        let (state, played, last_call) = (ctl.state.clone(), ctl.played.clone(), ctl.last_call.clone());
        move |out: &mut dyn FnMut(usize, f32), len: usize| {
            let Ok(mut s) = state.lock() else { return };
            let mut sum = 0f32;
            let frames = len / ch.max(1);
            for n in 0..frames {
                let v = s.next();
                sum += v * v;
                if (s.pos as u64) + 1 < s.end() && !s.holding() {
                    s.pos += step;
                }
                for c in 0..ch {
                    out(n * ch + c, v);
                }
            }
            // Forget what's long past.
            let done = (s.pos as u64).saturating_sub(s.start) as usize;
            if done > KEEP {
                let drop = done - KEEP;
                s.buf.drain(..drop);
                s.start += drop as u64;
            }
            played.store(s.pos as u64, Ordering::Relaxed);
            // How loud Pano is right now: the orb's edge ripples with it (part P).
            crate::orb::speaking(crate::orb::level_of((sum / frames.max(1) as f32).sqrt()));
            if let Ok(mut t) = last_call.lock() {
                *t = Instant::now();
            }
        }
    };
    // What goes to the speakers, for the echo canceller where they can't be recorded (playback.rs).
    let mut tap = crate::playback::own::Tap::new(config.sample_rate as usize, ch);
    // Safe listening (safe_listening/guard.rs): every sample on its way out.
    let mut guard = crate::safe_listening::Guard::new(config.sample_rate, ch);
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |d: &mut [f32], _: &_| {
                let len = d.len();
                fill(&mut |i, v| { let v = guard.next(v); d[i] = v; tap.sample(i, v) }, len);
            tap.send()
            },
            crate::audio_devices::lost_on(lost, "voice"),
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |d: &mut [i16], _: &_| {
                let len = d.len();
                fill(&mut |i, v| d[i] = (guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i16, len)
            },
            crate::audio_devices::lost_on(lost, "voice"),
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            config,
            move |d: &mut [u16], _: &_| {
                let len = d.len();
                fill(&mut |i, v| d[i] = ((guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i32 + 32768) as u16, len)
            },
            crate::audio_devices::lost_on(lost, "voice"),
            None,
        ),
        f => return Err(format!("the speakers take {f:?} samples")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

impl Control {

    /// A new reply (or sound) starts: what it pushes plays, even after the last one was stopped.
    pub fn start(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.closed = false;
        }
    }

    /// Queues samples, with the places it may stop at (absolute indices from [`Speaker::end`]).
    /// False, and nothing queued, once what's playing was stopped for good ([`Control::stop`],
    /// [`Control::drop_held`]): the rest of that reply is never heard.
    pub fn push(&self, samples: &[f32], marks: &[u64]) -> bool {
        if let Ok(mut s) = self.state.lock() {
            if s.closed {
                return false;
            }
            // Nothing queued: start right away rather than where the last sound ended long ago.
            if (s.pos as u64) + 1 >= s.end() && s.hold_at.is_none() {
                s.pos = s.end() as f64;
                // And up to full volume from silence over START_FADE: a fade-down for a sound
                // that wasn't talking must not carry over into what Pano says next, and starting
                // from silence means no jump in the sound (heard as a pop as Pano starts).
                s.fade.set(0.0);
                s.fade.to(1.0, START_FADE, RATE as f32);
            }
            s.buf.extend(samples.iter().copied());
            s.marks.extend(marks.iter().copied());
            return true;
        }
        false
    }

    /// The sample playing now: where the voice was stopped, once it's stopped (spoken.rs).
    pub fn position(&self) -> u64 {
        self.played.load(Ordering::Relaxed)
    }

    /// The index the next pushed sample gets.
    pub fn end(&self) -> u64 {
        self.state.lock().map(|s| s.end().max(s.pos as u64)).unwrap_or(0)
    }

    /// Whether anything is still to play.
    pub fn playing(&self) -> bool {
        self.state.lock().map(|s| (s.pos as u64) + 1 < s.end() && s.stop_at.is_none_or(|a| (s.pos as u64) < a)).unwrap_or(false)
    }

    /// Fades to `gain` (1 is full) over `ms`.
    pub fn fade_to(&self, gain: f32, ms: f32) {
        if let Ok(mut s) = self.state.lock() {
            s.fade.to(gain, ms, RATE as f32);
        }
    }

    /// Stops now, with the short fade.
    pub fn stop(&self) {
        if let Ok(mut s) = self.state.lock() {
            let at = s.pos as u64 + STOP_FADE as u64;
            let at = s.hold_at.take().map_or(at, |h| h.min(at));
            s.stop_at = Some(s.stop_at.map_or(at, |a| a.min(at)));
            s.closed = true;
        }
    }

    /// Goes quiet at the next place it may stop (the end of the syllable or word it's in, at
    /// least `ahead` samples on so the fade fits; returns how far that is), but keeps the
    /// rest, to carry on with [`Control::carry_on`] or drop with [`Control::drop_held`].
    pub fn hold_at_mark(&self, ahead: u64) -> u64 {
        let Ok(mut s) = self.state.lock() else { return 0 };
        let now = s.pos as u64;
        let at = s.marks.iter().copied().find(|&m| m >= now + ahead).unwrap_or_else(|| s.end()).max(now + STOP_FADE as u64);
        s.hold_at = Some(s.hold_at.map_or(at, |h| h.min(at)));
        at - now
    }

    /// Whether it's held (or going quiet to be held).
    pub fn held(&self) -> bool {
        self.state.lock().map(|s| s.hold_at.is_some()).unwrap_or(false)
    }

    /// Carries on from where it was held, fading in over CARRY_ON_FADE.
    pub fn carry_on(&self) {
        if let Ok(mut s) = self.state.lock() {
            if s.hold_at.take().is_some() {
                s.fade.set(0.0);
                s.fade.to(1.0, CARRY_ON_FADE, RATE as f32);
            }
        }
    }

    /// Drops what was held: it stays stopped.
    pub fn drop_held(&self) {
        if let Ok(mut s) = self.state.lock() {
            if let Some(h) = s.hold_at.take() {
                s.stop_at = Some(s.stop_at.map_or(h, |a| a.min(h)));
                s.closed = true;
            }
        }
    }

    /// What it played from `ago` before now, for `len`: (samples at 24 kHz). Empty if it wasn't
    /// playing then.
    pub fn played_around(&self, at: Instant, len: Duration) -> Vec<f32> {
        let Ok(s) = self.state.lock() else { return vec![] };
        let last = self.last_call.lock().map(|t| *t).unwrap_or_else(|_| Instant::now());
        let now = self.played.load(Ordering::Relaxed) as i64;
        let back = (last.saturating_duration_since(at).as_secs_f64() * RATE as f64) as i64 - (at.saturating_duration_since(last).as_secs_f64() * RATE as f64) as i64;
        let from = now - back;
        let n = (len.as_secs_f64() * RATE as f64) as i64;
        (from..from + n)
            .map(|i| if i >= s.start as i64 && i < s.end() as i64 { s.buf[(i - s.start as i64) as usize] } else { 0.0 })
            .collect()
    }
}

#[cfg(test)]
impl Control {
    /// A voice with no speakers: [`Control::pull`] plays it.
    pub(crate) fn for_test() -> Control {
        let state = State { buf: VecDeque::new(), start: 0, pos: 0.0, fade: Fade::new(1.0), stop_at: None, hold_at: None, marks: VecDeque::new(), closed: false };
        Control { state: Arc::new(Mutex::new(state)), played: Arc::default(), last_call: Arc::new(Mutex::new(Instant::now())) }
    }

    /// The next `n` samples the speakers would play, at 24 kHz.
    pub(crate) fn pull(&self, n: usize) -> Vec<f32> {
        let mut s = self.state.lock().unwrap();
        let out = (0..n)
            .map(|_| {
                let v = s.next();
                if (s.pos as u64) + 1 < s.end() && !s.holding() {
                    s.pos += 1.0;
                }
                v
            })
            .collect();
        self.played.store(s.pos as u64, Ordering::Relaxed);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loud(n: usize) -> Vec<f32> {
        vec![0.5; n]
    }

    fn heard(x: &[f32]) -> bool {
        x.iter().any(|v| v.abs() > 0.01)
    }

    /// The owner's log, Dec 26, 2026: talked over, Pano went quiet, and a sentence still being made
    /// as the words dropped it was pushed after the stop and played. Once dropped, the rest of that
    /// reply stays unheard; the next reply plays.
    #[test]
    fn a_dropped_reply_stays_stopped() {
        let c = Control::for_test();
        assert!(c.push(&loud(RATE), &[2_400, 4_800]));
        assert!(heard(&c.pull(1_000)));
        c.hold_at_mark(STOP_FADE as u64);
        c.pull(4_000);
        assert!(c.held());
        // A sentence made while held waits behind the hold.
        assert!(c.push(&loud(RATE), &[]));
        assert!(!heard(&c.pull(2_000)), "held: quiet");
        // Words: it's dropped.
        c.drop_held();
        assert!(!heard(&c.pull(2_000)));
        // The sentence that was being made as it was dropped comes in after.
        assert!(!c.push(&loud(RATE), &[]), "taken after the stop");
        assert!(!heard(&c.pull(RATE)), "played after the stop");
        assert!(!c.playing());
        // The next reply plays.
        c.start();
        assert!(c.push(&loud(RATE), &[]));
        assert!(heard(&c.pull(2_000)));
    }

    /// A short sound that wasn't words: it carries on from where it went quiet, with what was made
    /// meanwhile.
    #[test]
    fn a_held_reply_carries_on() {
        let c = Control::for_test();
        c.push(&loud(RATE), &[2_400]);
        c.pull(1_000);
        c.hold_at_mark(STOP_FADE as u64);
        c.pull(3_000);
        assert!(c.push(&loud(RATE), &[]));
        c.carry_on();
        assert!(heard(&c.pull(4_000)));
    }

    /// Stopped at once (a newer answer, Esc): the rest of that reply isn't pushed either.
    #[test]
    fn a_stopped_reply_takes_no_more() {
        let c = Control::for_test();
        c.push(&loud(RATE), &[]);
        c.pull(1_000);
        c.stop();
        c.pull(1_000);
        assert!(!c.push(&loud(RATE), &[]));
        assert!(!heard(&c.pull(2_000)));
    }
}

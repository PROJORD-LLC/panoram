//! Hears what the computer itself is playing (videos, ads, games, calls) by recording the
//! speakers' output ("loopback"). The ears compare it with what the microphone heard, so a
//! voice in a video isn't taken for a command. Works on Windows, on macOS 14.6 and later, and on
//! Linux where PulseAudio or PipeWire offers a "Monitor of …" input. Wherever it can't start,
//! Panoram simply works as before.

use cpal::traits::{DeviceTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much recent playback to keep.
const KEEP: Duration = Duration::from_secs(30);

/// macOS: the streams waiting for Screen & System Audio Recording, opened again by [`screen_allowed`].
#[cfg(target_os = "macos")]
static WAITING: Mutex<Option<crate::audio_devices::Lost>> = Mutex::new(None);

/// A picture of the screen was just taken, so the permission is on: on macOS, the speakers start
/// being recorded if they were waiting for it. Nothing elsewhere.
pub fn screen_allowed() {
    #[cfg(target_os = "macos")]
    if let Some(lost) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        lost.store(true, Ordering::SeqCst);
    }
}

/// What the speakers play, kept whichever speakers are in use: it's recorded again from new ones
/// as they're picked (audio_devices.rs `hold`). A clone shares the same recording.
#[derive(Clone)]
pub struct Playback {
    /// Mono chunks, each stamped with when it arrived.
    chunks: Arc<Mutex<VecDeque<(Instant, Vec<f32>)>>>,
    /// Where each chunk also goes as it arrives, once the echo canceller asks (aec.rs).
    live: Arc<Mutex<Option<crossbeam_channel::Sender<(Instant, Vec<f32>)>>>>,
    /// The rate of the speakers it records now.
    rate: Arc<AtomicUsize>,
    /// The recording, when this keeps its own (not the microphone's, ears.rs).
    _held: Option<Arc<crate::audio_devices::Held>>,
}

impl Playback {
    /// Starts recording what the speakers play. None where that isn't possible.
    pub fn start() -> Option<Playback> {
        let pb = Playback::unopened();
        let p = pb.clone();
        let held = crate::audio_devices::hold("playback", crate::audio_devices::On::Speakers, move |lost| p.open(lost)).ok()?;
        Some(Playback { _held: Some(Arc::new(held)), ..pb })
    }

    /// One that records nothing until [`Playback::open`] opens a stream for it.
    pub(crate) fn unopened() -> Playback {
        Playback { chunks: Arc::default(), live: Arc::default(), rate: Arc::new(AtomicUsize::new(0)), _held: None }
    }

    /// The rate of the speakers it records now.
    pub fn rate(&self) -> usize {
        self.rate.load(Ordering::Relaxed)
    }

    /// Records the speakers in use now into this, for as long as the stream is kept. Err where
    /// that isn't possible.
    pub(crate) fn open(&self, lost: &crate::audio_devices::Lost) -> Result<cpal::Stream, String> {
        // macOS asks for "Screen & System Audio Recording" the moment the speakers are recorded.
        // That's asked only when something needs it (a task's first look at the screen), so until
        // it's on this records nothing. macOS gives no notice when it's turned on, so the streams
        // are opened again on the next event that shows it is: a picture of the screen taken
        // (screen.rs calls [`screen_allowed`]).
        #[cfg(target_os = "macos")]
        if !objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(lost.clone());
            return Err("waits for Screen & System Audio Recording".into());
        }
        let (device, config) = if cfg!(any(windows, target_os = "macos")) {
            // Opening the speakers as an input records what they play.
            let d = crate::audio_devices::output().ok_or("no speakers")?;
            let c = d.default_output_config().map_err(|e| e.to_string())?;
            (d, c)
        } else {
            let d = crate::audio_devices::inputs()
                .into_iter()
                .find(|d| d.description().is_ok_and(|n| n.name().to_lowercase().contains("monitor")))
                .ok_or("no monitor of the speakers")?;
            let c = d.default_input_config().map_err(|e| e.to_string())?;
            (d, c)
        };
        let format = config.sample_format();
        let config = config.config();
        let channels = config.channels as usize;
        let rate = config.sample_rate as usize;
        self.rate.store(rate, Ordering::Relaxed);
        let push = {
            let chunks = self.chunks.clone();
            let live = self.live.clone();
            move |mono: Vec<f32>| {
                let now = Instant::now();
                if let Ok(mut l) = live.lock() {
                    if l.as_ref().is_some_and(|tx| tx.send((now, mono.clone())).is_err()) {
                        *l = None;
                    }
                }
                if let Ok(mut c) = chunks.lock() {
                    c.push_back((now, mono));
                    while c.front().is_some_and(|(at, _)| now.duration_since(*at) > KEEP) {
                        c.pop_front();
                    }
                }
            }
        };
        let stream = match format {
            cpal::SampleFormat::F32 => {
                let push = push.clone();
                device.build_input_stream(
                    config.clone(),
                    move |d: &[f32], _: &_| {
                        // Measured for safe listening, in memory only (safe_listening/apps.rs).
                        crate::safe_listening::apps::feed(d.iter().copied(), channels, rate as u32);
                        push(crate::ears::to_mono(d.iter().copied(), channels))
                    },
                    crate::audio_devices::lost_on(lost, "playback"),
                    None,
                )
            }
            cpal::SampleFormat::I16 => device.build_input_stream(
                config.clone(),
                move |d: &[i16], _: &_| {
                    crate::safe_listening::apps::feed(d.iter().map(|&s| s as f32 / 32768.0), channels, rate as u32);
                    push(crate::ears::to_mono(d.iter().map(|&s| s as f32 / 32768.0), channels))
                },
                crate::audio_devices::lost_on(lost, "playback"),
                None,
            ),
            f => return Err(format!("the speakers give {f:?} samples")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(stream)
    }

    /// Each chunk from now on, stamped with when it arrived, for the echo canceller. Asking
    /// again replaces the earlier receiver.
    pub fn subscribe(&self) -> crossbeam_channel::Receiver<(Instant, Vec<f32>)> {
        let (tx, rx) = crossbeam_channel::unbounded();
        if let Ok(mut l) = self.live.lock() {
            *l = Some(tx);
        }
        rx
    }

    /// The chunks that arrived between `from` and `to`, each stamped with when it arrived, at
    /// [`Playback::rate`]: for timing what played (tempo.rs).
    pub fn chunks_between(&self, from: Instant, to: Instant) -> Vec<(Instant, Vec<f32>)> {
        let Ok(c) = self.chunks.lock() else {
            return vec![];
        };
        c.iter().filter(|(at, _)| *at >= from && *at <= to).cloned().collect()
    }

    /// What played between `from` and `to` (silence while nothing plays may be left out).
    pub fn between(&self, from: Instant, to: Instant) -> Vec<f32> {
        let Ok(c) = self.chunks.lock() else {
            return vec![];
        };
        c.iter()
            .filter(|(at, _)| *at >= from && *at <= to)
            .flat_map(|(_, s)| s.iter().copied())
            .collect()
    }
}

/// The recording of the speakers the microphone's canceller uses, once it has started (ears.rs):
/// for what else needs to hear the computer's sound (the metronome matching a song).
static SHARED: std::sync::OnceLock<Playback> = std::sync::OnceLock::new();

/// Keeps `pb` as the one recording others read.
pub fn share(pb: &Playback) {
    let _ = SHARED.set(pb.clone());
}

/// The recording of the speakers, when one is running.
pub fn shared() -> Option<Playback> {
    SHARED.get().cloned()
}

/// Panoram's own sound (its voice, chimes, clips and the metronome) as it goes to the speakers:
/// the echo canceller's reference where the speakers' sound can't be recorded (macOS before 14.6,
/// Linux without a PulseAudio or PipeWire monitor input). Then at least what Panoram plays is
/// taken out of what the microphone hears, as call apps do with their own call's sound; other
/// apps' sound can't be.
pub mod own {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::Instant;

    /// The rate the reference goes to the canceller at: every source is brought to it.
    pub const RATE: usize = 48_000;

    static ON: AtomicBool = AtomicBool::new(false);
    static TX: Mutex<Option<crossbeam_channel::Sender<(Instant, Vec<f32>)>>> = Mutex::new(None);

    /// Panoram's own sound from now on, for the echo canceller (ears.rs).
    pub fn subscribe() -> crossbeam_channel::Receiver<(Instant, Vec<f32>)> {
        let (tx, rx) = crossbeam_channel::unbounded();
        if let Ok(mut t) = TX.lock() {
            *t = Some(tx);
        }
        ON.store(true, Ordering::Relaxed);
        rx
    }

    /// Collects one output stream's first channel as it's written, and hands each callback's
    /// worth on at [`RATE`]. Costs nothing while no one subscribed.
    pub struct Tap {
        rate: usize,
        ch: usize,
        buf: Vec<f32>,
    }

    impl Tap {
        pub fn new(rate: usize, ch: usize) -> Tap {
            Tap { rate: rate.max(1), ch: ch.max(1), buf: vec![] }
        }

        /// One sample written at index `i` of the interleaved output.
        pub fn sample(&mut self, i: usize, v: f32) {
            if i % self.ch == 0 && ON.load(Ordering::Relaxed) {
                self.buf.push(v);
            }
        }

        /// The callback's samples, sent on.
        pub fn send(&mut self) {
            if self.buf.is_empty() {
                return;
            }
            let out = resample(&self.buf, self.rate, RATE);
            self.buf.clear();
            if let Ok(mut t) = TX.lock() {
                if t.as_ref().is_some_and(|tx| tx.send((Instant::now(), out)).is_err()) {
                    *t = None;
                    ON.store(false, Ordering::Relaxed);
                }
            }
        }
    }

    /// Straight-line resampling: enough for a reference the canceller lines up itself.
    pub fn resample(x: &[f32], from: usize, to: usize) -> Vec<f32> {
        if from == to || x.is_empty() {
            return x.to_vec();
        }
        let n = ((x.len() as u64 * to as u64) / from as u64).max(1) as usize;
        (0..n)
            .map(|i| {
                let p = i as f64 * from as f64 / to as f64;
                let k = p.floor() as usize;
                let f = (p - k as f64) as f32;
                let a = x[k.min(x.len() - 1)];
                let b = x[(k + 1).min(x.len() - 1)];
                a + (b - a) * f
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn resamples() {
            assert_eq!(super::resample(&[0.0, 1.0], 24_000, 48_000).len(), 4);
            assert_eq!(super::resample(&[0.5; 480], 48_000, 48_000).len(), 480);
            assert_eq!(super::resample(&[0.5; 441], 44_100, 48_000).len(), 480);
        }
    }
}

/// Whether audio is loud enough to hold speech worth comparing.
pub fn audible(samples: &[f32]) -> bool {
    if samples.is_empty() {
        return false;
    }
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    rms > 0.003
}

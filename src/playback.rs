//! Hears what the computer itself is playing (videos, ads, games, calls) by recording the
//! speakers' output ("loopback"). The ears compare it with what the microphone heard, so a
//! voice in a video isn't taken for a command. Works on Windows, on macOS 14.6 and later, and on
//! Linux where PulseAudio or PipeWire offers a "Monitor of …" input. Wherever it can't start,
//! Panoram simply works as before.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much recent playback to keep.
const KEEP: Duration = Duration::from_secs(30);

pub struct Playback {
    /// Mono chunks, each stamped with when it arrived.
    chunks: Arc<Mutex<VecDeque<(Instant, Vec<f32>)>>>,
    /// Where each chunk also goes as it arrives, once the echo canceller asks (aec.rs).
    live: Arc<Mutex<Option<crossbeam_channel::Sender<(Instant, Vec<f32>)>>>>,
    pub rate: usize,
    _stream: cpal::Stream,
}

impl Playback {
    /// Starts recording what the speakers play. None where that isn't possible.
    pub fn start() -> Option<Playback> {
        let host = cpal::default_host();
        let (device, config) = if cfg!(any(windows, target_os = "macos")) {
            // Opening the speakers as an input records what they play.
            let d = host.default_output_device()?;
            let c = d.default_output_config().ok()?;
            (d, c)
        } else {
            let d = host.input_devices().ok()?.find(|d| {
                d.description().is_ok_and(|n| n.name().to_lowercase().contains("monitor"))
            })?;
            let c = d.default_input_config().ok()?;
            (d, c)
        };
        let format = config.sample_format();
        let config = config.config();
        let channels = config.channels as usize;
        let rate = config.sample_rate as usize;
        let chunks: Arc<Mutex<VecDeque<(Instant, Vec<f32>)>>> = Arc::default();
        let live: Arc<Mutex<Option<crossbeam_channel::Sender<(Instant, Vec<f32>)>>>> = Arc::default();
        let push = {
            let chunks = chunks.clone();
            let live = live.clone();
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
                    move |d: &[f32], _: &_| push(crate::ears::to_mono(d.iter().copied(), channels)),
                    |e| eprintln!("playback stream error: {e}"),
                    None,
                )
            }
            cpal::SampleFormat::I16 => device.build_input_stream(
                config.clone(),
                move |d: &[i16], _: &_| push(crate::ears::to_mono(d.iter().map(|&s| s as f32 / 32768.0), channels)),
                |e| eprintln!("playback stream error: {e}"),
                None,
            ),
            _ => return None,
        }
        .ok()?;
        stream.play().ok()?;
        Some(Playback {
            chunks,
            live,
            rate,
            _stream: stream,
        })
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

/// Whether audio is loud enough to hold speech worth comparing.
pub fn audible(samples: &[f32]) -> bool {
    if samples.is_empty() {
        return false;
    }
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    rms > 0.003
}

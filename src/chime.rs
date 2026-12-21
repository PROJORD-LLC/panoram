//! Panoram's sounds: the intro the first time it ever starts, the start chime every other time,
//! and the quit chime when it closes normally. Built into Panoram (assets/sounds: 48 kHz, 16-bit
//! stereo) and played on the default speakers.
//!
//! A sound that can't play (no speakers, a device that refuses, Panoram being ended) is skipped
//! quietly: nothing here can stop Panoram starting or closing.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

static INTRO: &[u8] = include_bytes!("../assets/sounds/intro.wav");
static START: &[u8] = include_bytes!("../assets/sounds/start.wav");
static QUIT: &[u8] = include_bytes!("../assets/sounds/quit.wav");

#[derive(Clone, Copy, Debug)]
pub enum Sound {
    Intro,
    Start,
    Quit,
}

/// The sounds' sample rate and channels (checked in a test).
const RATE: usize = 48_000;
const CHANNELS: usize = 2;

impl Sound {
    /// The 16-bit samples after the 44-byte WAV header.
    fn samples(self) -> &'static [u8] {
        let wav = match self {
            Sound::Intro => INTRO,
            Sound::Start => START,
            Sound::Quit => QUIT,
        };
        &wav[44..]
    }

    /// How long it plays.
    pub fn length(self) -> Duration {
        Duration::from_secs_f64(self.samples().len() as f64 / (2 * CHANNELS * RATE) as f64)
    }
}

/// Plays a sound without waiting. Returns how long it lasts.
pub fn play(sound: Sound) -> Duration {
    let _ = std::thread::Builder::new().name("chime".into()).spawn(move || {
        let _ = play_now(sound);
    });
    sound.length()
}

/// Plays a sound and waits for it to finish (at most its length and a little more), for the quit
/// chime before Panoram exits.
pub fn play_and_wait(sound: Sound) {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("chime".into()).spawn(move || {
        let _ = play_now(sound);
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(sound.length() + Duration::from_millis(500));
}

/// Plays on this thread until the sound ends. None when there's no way to play it.
fn play_now(sound: Sound) -> Option<()> {
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    let format = config.sample_format();
    let config = config.config();
    let out_ch = config.channels as usize;
    let out_rate = config.sample_rate as usize;
    // Resampled to the device's rate by straight lines between samples: fine for short chimes.
    let src: Vec<[f32; 2]> = sound
        .samples()
        .chunks_exact(4)
        .map(|c| [i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0, i16::from_le_bytes([c[2], c[3]]) as f32 / 32768.0])
        .collect();
    let step = RATE as f64 / out_rate as f64;
    // Silence first: Bluetooth headphones (AirPods and the like) wake their link when sound
    // starts and drop the first moment of it, which cut the chime's start.
    let lead = out_rate * LEAD_MS / 1000;
    let frames = lead + (src.len() as f64 / step) as usize;
    let at = Arc::new(AtomicUsize::new(0));
    let frame_of = {
        let src = Arc::new(src);
        move |i: usize| -> [f32; 2] {
            let Some(i) = i.checked_sub(lead) else { return [0.0, 0.0] };
            let pos = i as f64 * step;
            let k = pos as usize;
            let f = (pos - k as f64) as f32;
            match (src.get(k), src.get(k + 1)) {
                (Some(a), Some(b)) => [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f],
                (Some(a), None) => *a,
                _ => [0.0, 0.0],
            }
        }
    };
    // Stereo to the device's channels: the first two get left and right, any more stay silent;
    // a mono device gets both mixed.
    let fill = {
        let at = at.clone();
        move |out: &mut dyn FnMut(usize, f32), len: usize| {
            let start = at.fetch_add(len / out_ch.max(1), Ordering::Relaxed);
            for n in 0..len / out_ch.max(1) {
                let [l, r] = frame_of(start + n);
                for c in 0..out_ch {
                    let v = match (out_ch, c) {
                        (1, _) => 0.5 * (l + r),
                        (_, 0) => l,
                        (_, 1) => r,
                        _ => 0.0,
                    };
                    out(n * out_ch + c, v);
                }
            }
        }
    };
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |d: &mut [f32], _: &_| {
                let len = d.len();
                fill(&mut |i, v| d[i] = v, len)
            },
            |_| {},
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |d: &mut [i16], _: &_| {
                let len = d.len();
                fill(&mut |i, v| d[i] = (v.clamp(-1.0, 1.0) * 32767.0) as i16, len)
            },
            |_| {},
            None,
        ),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    // Until every frame has been handed over, then a moment for the device to play the last.
    let until = std::time::Instant::now() + sound.length() + Duration::from_millis(LEAD_MS as u64 + 400);
    while at.load(Ordering::Relaxed) < frames && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Bluetooth plays a few hundred milliseconds behind what's handed over: closing sooner cut
    // the chime's end.
    std::thread::sleep(Duration::from_millis(TAIL_MS));
    Some(())
}

/// Silence before a chime, and how long the device is kept open after its last sample.
const LEAD_MS: usize = 200;
const TAIL_MS: u64 = 450;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_48k_16_bit_stereo() {
        for wav in [INTRO, START, QUIT] {
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[36..40], b"data", "the samples start right after a 44-byte header");
            assert_eq!(u16::from_le_bytes([wav[22], wav[23]]) as usize, CHANNELS);
            assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]) as usize, RATE);
            assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
        }
        assert!((Sound::Intro.length().as_secs_f32() - 3.0).abs() < 0.01);
        assert!((Sound::Start.length().as_secs_f32() - 1.714).abs() < 0.01);
    }
}

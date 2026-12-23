//! A tiny shared meter of the user's voice: loudness, pitch, and whether they're talking right now.
//! The microphone thread writes it every 30 ms; the on-screen bubble reads it every frame.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Default)]
pub struct VoiceMeter {
    level: AtomicU32,
    pitch: AtomicU32,
    active: AtomicBool,
    /// This frame is loud, pitched and clear of the speakers' leftover sound: the first sign of a
    /// voice, about 30 ms in, before it's confirmed as talking (`active`, about 120 ms in).
    voiced: AtomicBool,
}

#[derive(Clone, Copy, Debug)]
pub struct Reading {
    /// Loudness above the room's noise floor, 0 (silence) to 1 (loud).
    pub level: f32,
    /// Voice pitch mapped onto 0 (low, ~85 Hz) to 1 (high, ~400 Hz).
    pub pitch: f32,
    /// Someone is talking.
    pub active: bool,
}

impl VoiceMeter {
    pub fn new() -> Arc<VoiceMeter> {
        Arc::new(VoiceMeter::default())
    }

    pub fn set(&self, level: f32, pitch: f32, active: bool, voiced: bool) {
        self.voiced.store(voiced, Ordering::Relaxed);
        self.level.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.pitch.store(pitch.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        // Speech wakes the bar; the overlay sleeps while nothing happens.
        if active && !self.active.swap(active, Ordering::Relaxed) {
            crate::overlay::wake();
        }
        self.active.store(active, Ordering::Relaxed);
    }

    /// A voice is heard: a loud, pitched frame clear of the speakers' leftover sound, from the
    /// voice's first one. A timer's ring goes down on this (media.rs `duck_while_talking`): it
    /// can't be set off by the ring's own echo.
    pub fn voice_heard(&self) -> bool {
        self.voiced.load(Ordering::Relaxed)
    }

    pub fn read(&self) -> Reading {
        Reading {
            level: f32::from_bits(self.level.load(Ordering::Relaxed)),
            pitch: f32::from_bits(self.pitch.load(Ordering::Relaxed)),
            active: self.active.load(Ordering::Relaxed),
        }
    }
}

/// Maps a frame's RMS to 0..1: decibels above the noise floor, with 30 dB as full scale.
pub fn level_from_rms(rms: f32, noise: f32) -> f32 {
    let db = 20.0 * (rms.max(1e-6) / noise.max(1e-4)).log10();
    ((db - 6.0) / 30.0).clamp(0.0, 1.0)
}

/// Maps a frequency in Hz to 0..1 on a log scale between 85 and 400 Hz.
pub fn pitch_norm(hz: f32) -> f32 {
    ((hz.max(1.0).log2() - 85f32.log2()) / (400f32.log2() - 85f32.log2())).clamp(0.0, 1.0)
}

/// Estimates the fundamental frequency of a short frame by normalized autocorrelation, after
/// decimating to about 8 kHz. Returns `None` for frames that aren't clearly voiced.
pub fn estimate_pitch(frame: &[f32], rate: usize) -> Option<f32> {
    let step = (rate / 8000).max(1);
    let sr = rate as f32 / step as f32;
    let x: Vec<f32> = frame
        .chunks(step)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect();
    let mean = x.iter().sum::<f32>() / x.len().max(1) as f32;
    let x: Vec<f32> = x.iter().map(|v| v - mean).collect();
    let min_lag = (sr / 400.0) as usize;
    let max_lag = ((sr / 75.0) as usize).min(x.len().saturating_sub(x.len() / 3));
    if min_lag < 2 || max_lag <= min_lag {
        return None;
    }
    let mut corr = Vec::with_capacity(max_lag - min_lag + 1);
    for lag in min_lag..=max_lag {
        let (a, b) = (&x[..x.len() - lag], &x[lag..]);
        let (mut num, mut ea, mut eb) = (0.0f32, 0.0f32, 0.0f32);
        for (p, q) in a.iter().zip(b) {
            num += p * q;
            ea += p * p;
            eb += q * q;
        }
        corr.push(num / (ea * eb).sqrt().max(1e-9));
    }
    // Multiples of the true period correlate about as well as the period itself, so take the first
    // local peak that comes close to the best one, not the best one outright (avoids octave errors).
    let best = corr.iter().copied().fold(0.0f32, f32::max);
    if best <= 0.5 {
        return None;
    }
    let i = (0..corr.len()).find(|&i| {
        corr[i] >= best * 0.9
            && (i == 0 || corr[i] >= corr[i - 1])
            && (i + 1 == corr.len() || corr[i] >= corr[i + 1])
    })?;
    Some(sr / (min_lag + i) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pitch_of_a_tone() {
        let rate = 48_000;
        let f = 180.0;
        let frame: Vec<f32> = (0..rate * 30 / 1000)
            .map(|i| (2.0 * std::f32::consts::PI * f * i as f32 / rate as f32).sin() * 0.3)
            .collect();
        let hz = estimate_pitch(&frame, rate).unwrap();
        assert!((hz - f).abs() < 8.0, "{hz}");
    }
}

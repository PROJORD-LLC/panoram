//! The tune in a few seconds of sound, worked out on this computer: the pitch over time (pitch.rs,
//! from a low hum to a high whistle) and the notes it holds. It tells a hummed, whistled or sung
//! tune (one clear pitch most of the time) from a recording (many sounds at once), and whether
//! anything was heard at all, so silence never costs a lookup.

/// The rate the tune is worked out at.
pub const RATE: usize = 16_000;
/// One pitch every 10 ms.
const HOP: usize = RATE / 100;
/// A hum's lowest pitch and a whistle's highest, in Hz.
const LOW: f32 = 70.0;
const HIGH: f32 = 2_200.0;
/// Quieter than this (RMS of a 10 ms step) counts as silence.
const QUIET: f32 = 0.004;
/// At least this much of the sound must be heard (not silence) for a lookup: 1.5 s.
const MIN_HEARD_STEPS: usize = 150;
/// A tune holds one clear pitch in most of what's heard: hummed, whistled or sung alone. A
/// recording with instruments has one clear pitch far less often.
const TUNE_PITCHED: f32 = 0.6;
/// The shortest note, in steps (80 ms).
const MIN_NOTE: usize = 8;

/// What the sound held.
#[derive(Debug, Clone, PartialEq)]
pub struct Melody {
    /// The pitch every 10 ms as a MIDI note number with fractions (69 is A 440 Hz), None where
    /// there's no clear pitch.
    pub pitch: Vec<Option<f32>>,
    /// How many 10 ms steps were louder than silence.
    pub heard: usize,
}

/// A held note: its MIDI number (the median of its pitch) and its length in 10 ms steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Note {
    pub midi: f32,
    pub steps: usize,
}

impl Melody {
    /// Works out the tune in `x` (mono, at `rate`).
    pub fn of(x: &[f32], rate: usize) -> Melody {
        let x = if rate == RATE { x.to_vec() } else { crate::playback::own::resample(x, rate, RATE) };
        let hz = crate::pitch::track(&x, RATE as f32, HOP, LOW, HIGH);
        let loud: Vec<bool> = (0..hz.len())
            .map(|i| {
                let w = &x[i * HOP..((i + 1) * HOP).min(x.len())];
                !w.is_empty() && (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).sqrt() > QUIET
            })
            .collect();
        let pitch = hz.iter().zip(&loud).map(|(&f, &l)| (l && f > 0.0).then(|| 69.0 + 12.0 * (f / 440.0).log2())).collect();
        Melody { pitch, heard: loud.iter().filter(|&&l| l).count() }
    }

    /// Enough sound for a lookup.
    pub fn enough(&self) -> bool {
        self.heard >= MIN_HEARD_STEPS
    }

    /// How much of what was heard had one clear pitch.
    pub fn pitched(&self) -> f32 {
        self.pitch.iter().filter(|p| p.is_some()).count() as f32 / self.heard.max(1) as f32
    }

    /// A tune hummed, whistled or sung alone, rather than a recording.
    pub fn is_tune(&self) -> bool {
        self.enough() && self.pitched() >= TUNE_PITCHED
    }

    /// The notes held: runs of pitch that stay within half a semitone of where they started, at
    /// least [`MIN_NOTE`] long.
    pub fn notes(&self) -> Vec<Note> {
        let mut out = vec![];
        let mut run: Vec<f32> = vec![];
        let mut close = |run: &mut Vec<f32>, out: &mut Vec<Note>| {
            if run.len() >= MIN_NOTE {
                let mut s = run.clone();
                s.sort_by(f32::total_cmp);
                out.push(Note { midi: s[s.len() / 2], steps: run.len() });
            }
            run.clear();
        };
        for p in &self.pitch {
            match p {
                Some(m) if run.first().is_none_or(|f| (m - f).abs() <= 0.5) => run.push(*m),
                Some(m) => {
                    close(&mut run, &mut out);
                    run.push(*m);
                }
                None => close(&mut run, &mut out),
            }
        }
        close(&mut run, &mut out);
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tone at each (Hz, seconds), with `harmonics` overtones, at 16 kHz.
    pub(crate) fn tune(notes: &[(f32, f32)], harmonics: usize) -> Vec<f32> {
        let mut out = vec![];
        let mut phase = 0f64;
        for &(hz, secs) in notes {
            for _ in 0..(secs * RATE as f32) as usize {
                phase += hz as f64 / RATE as f64;
                let p = phase * std::f64::consts::TAU;
                out.push(((1..=harmonics).map(|h| (p * h as f64).sin() / h as f64).sum::<f64>() * 0.2) as f32);
            }
        }
        out
    }

    #[test]
    fn hears_the_notes_of_a_hum_and_a_whistle() {
        // Hummed: C3, E3, G3. Whistled: C6, E6, G6 (a whistle is nearly a pure tone).
        for (notes, harmonics, midi) in [([130.81, 164.81, 196.0], 6, [48.0, 52.0, 55.0]), ([1046.5, 1318.5, 1568.0], 1, [84.0, 88.0, 91.0])] {
            let x = tune(&notes.map(|hz| (hz, 0.7)), harmonics);
            let m = Melody::of(&x, RATE);
            assert!(m.enough() && m.is_tune(), "pitched {}", m.pitched());
            let got: Vec<f32> = m.notes().iter().map(|n| n.midi).collect();
            assert_eq!(got.len(), 3, "{got:?}");
            for (g, w) in got.iter().zip(midi) {
                assert!((g - w).abs() < 0.3, "{got:?}");
            }
        }
    }

    #[test]
    fn silence_and_noise_are_not_a_tune() {
        let quiet = vec![0.0f32; RATE * 4];
        assert!(!Melody::of(&quiet, RATE).enough());
        // Noise, as from a recording of many sounds at once: heard, but no clear pitch.
        let mut seed = 7u32;
        let noise: Vec<f32> = (0..RATE * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32 * 0.4 - 0.2
            })
            .collect();
        let m = Melody::of(&noise, RATE);
        assert!(m.enough() && !m.is_tune(), "pitched {}", m.pitched());
    }

    #[test]
    fn resamples_other_rates() {
        let x = tune(&[(220.0, 2.0)], 4);
        let up = crate::playback::own::resample(&x, RATE, 48_000);
        let m = Melody::of(&up, 48_000);
        let n = m.notes();
        assert!(!n.is_empty() && (n[0].midi - 57.0).abs() < 0.3, "{n:?}");
    }
}

//! The tempo and the beat of what the computer is playing (playback.rs), worked out on this
//! computer for the metronome (connectors/metronome.rs `metronome_match_playing`). Nothing here is
//! kept or sent anywhere.
//!
//! - **Onsets.** The sound, brought to about 12 kHz, in 512-sample frames every 10 ms: how much
//!   each frame's spectrum rose over the last one's (spectral flux, on a log scale so quiet
//!   instruments count too), with a slow average taken off. A drum hit, a strum or a new chord is
//!   a peak.
//! - **Tempo.** The lag at which the onsets line up with themselves best (autocorrelation, with
//!   their average taken off so noise lines up with nothing), between [`SLOWEST`] and [`FASTEST`]
//!   beats a minute, weighed towards the tempos songs are usually counted in (a log-normal around
//!   [`USUAL_BPM`]). Found faster than that with every other beat the stronger one, the beat is
//!   those: half the tempo (a song with eighth notes on the hi-hat isn't counted at double time). The peak is
//!   refined between lags, for a tempo to a fraction of a beat.
//! - **The beat's place.** Each onset as a point on a circle one beat round; their weighted
//!   average is where the beat falls ([`phase`]). The metronome's own clicks are found the same
//!   way through the same recording ([`tones`]), so both carry the same delays, which cancel. The
//!   song's beat is taken from before the clicks start, so their attacks don't blur it.

use std::time::{Duration, Instant};

/// The rate the sound is analysed at, about: enough for drums, strums and the clicks' notes.
const NEAR_HZ: usize = 12_000;
/// Onsets a second: one every 10 ms.
pub const FPS: f64 = 100.0;
const FRAME: usize = 512;
/// The tempo range searched, in beats a minute: a slow ballad to fast drum and bass.
pub const SLOWEST: f64 = 40.0;
pub const FASTEST: f64 = 220.0;
/// Where songs' tempos cluster, and how far (in octaves) the weighing spreads: Ellis (2007),
/// "Beat Tracking by Dynamic Programming", Journal of New Music Research 36(1), 51-60, found a
/// listener's tempo best centred on 120 beats a minute.
const USUAL_BPM: f64 = 120.0;
const SPREAD_OCTAVES: f64 = 1.0;
/// Below this, the onsets don't repeat at any tempo: no steady beat to match.
pub const MIN_STRENGTH: f32 = 0.1;
/// When the beats found alternate strong and weak by at least this much (the agreement on a beat
/// twice as long, 0 to 1), the strong ones are the beat.
const ALTERNATE: f32 = 0.1;
/// How strong, next to the chosen peak, the peak at half its lag must be to be the beat. With the
/// mean taken away a lag with no beat on it is near zero; a beat between whole frames splits its
/// peak over two lags (0.75 of the full peak in tests), and a weaker beat in between (a snare) is
/// handed back by the alternation check below.
const SAME_PEAK: f32 = 0.5;

/// Mono sound on an even clock from `start`, at `rate`.
pub struct Signal {
    pub rate: f64,
    pub x: Vec<f32>,
    pub start: Instant,
}

/// Recorded chunks (each stamped with when it arrived, `rate` samples a second) laid on one clock
/// from `from` to `to`, brought down to about [`NEAR_HZ`]. Gaps (nothing playing) stay silent.
pub fn signal(chunks: &[(Instant, Vec<f32>)], rate: usize, from: Instant, to: Instant) -> Signal {
    let len = (to.saturating_duration_since(from).as_secs_f64() * rate as f64) as usize;
    let mut full = vec![0f32; len];
    for (at, s) in chunks {
        let end = (at.saturating_duration_since(from).as_secs_f64() * rate as f64) as isize;
        let start = end - s.len() as isize;
        for (i, v) in s.iter().enumerate() {
            let j = start + i as isize;
            if j >= 0 && (j as usize) < len {
                full[j as usize] = *v;
            }
        }
    }
    let k = (rate / NEAR_HZ).max(1);
    let x = full.chunks(k).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    Signal { rate: rate as f64 / k as f64, x, start: from }
}

/// A value every 1/[`FPS`] s from `start`.
pub struct Envelope {
    pub v: Vec<f32>,
    pub start: Instant,
}

/// In-place radix-2 transform of `re` + i`im` (a power of two long).
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (a * k as f64).sin_cos();
                let (c, s) = (c as f32, s as f32);
                let (p, q) = (start + k, start + k + len / 2);
                let (xr, xi) = (re[q] * c - im[q] * s, re[q] * s + im[q] * c);
                re[q] = re[p] - xr;
                im[q] = im[p] - xi;
                re[p] += xr;
                im[p] += xi;
            }
        }
        len *= 2;
    }
}

/// The onsets of `s`, leaving out the bins within `skip_hz` ± 100 Hz (the metronome's own notes,
/// while it clicks over the music).
pub fn onsets(s: &Signal, skip_hz: &[f64]) -> Envelope {
    let hop = (s.rate / FPS).round().max(1.0) as usize;
    let bins = FRAME / 2;
    let hz = s.rate / FRAME as f64;
    let keep: Vec<bool> = (0..bins).map(|b| skip_hz.iter().all(|f| ((b as f64 * hz) - f).abs() > 100.0)).collect();
    let hann: Vec<f32> = (0..FRAME).map(|n| (0.5 - 0.5 * (std::f64::consts::TAU * n as f64 / FRAME as f64).cos()) as f32).collect();
    let mut prev = vec![0f32; bins];
    let mut flux = Vec::new();
    let mut at = 0;
    while at + FRAME <= s.x.len() {
        let mut re: Vec<f32> = s.x[at..at + FRAME].iter().zip(&hann).map(|(v, w)| v * w).collect();
        let mut im = vec![0f32; FRAME];
        fft(&mut re, &mut im);
        let mut rise = 0f32;
        for b in 0..bins {
            let mag = (1.0 + 100.0 * (re[b] * re[b] + im[b] * im[b]).sqrt()).ln();
            if keep[b] {
                rise += (mag - prev[b]).max(0.0);
            }
            prev[b] = mag;
        }
        flux.push(rise);
        at += hop;
    }
    // The first frame rises from nothing.
    if let Some(f) = flux.first_mut() {
        *f = 0.0;
    }
    // A slow average (half a second) taken off, and what's left above it.
    let half = (FPS / 4.0) as usize;
    let v = (0..flux.len())
        .map(|i| {
            let w = &flux[i.saturating_sub(half)..(i + half + 1).min(flux.len())];
            (flux[i] - w.iter().sum::<f32>() / w.len() as f32).max(0.0)
        })
        .collect();
    // Each value is timed at its frame's middle (timing it at the end moves the beat less than
    // the 10 ms between frames).
    Envelope { v, start: s.start + Duration::from_secs_f64(FRAME as f64 / 2.0 / s.rate) }
}

/// How loud the notes `hz` are in each 10 ms of `s` (Goertzel's filter): the metronome's clicks.
pub fn tones(s: &Signal, hz: &[f64]) -> Envelope {
    let hop = (s.rate / FPS).round().max(1.0) as usize;
    let v = s
        .x
        .chunks(hop)
        .map(|c| {
            hz.iter()
                .map(|f| {
                    let coeff = 2.0 * (std::f64::consts::TAU * f / s.rate).cos();
                    let (mut s1, mut s2) = (0f64, 0f64);
                    for &x in c {
                        let s0 = x as f64 + coeff * s1 - s2;
                        s2 = s1;
                        s1 = s0;
                    }
                    (s1 * s1 + s2 * s2 - coeff * s1 * s2) as f32
                })
                .sum()
        })
        .collect::<Vec<f32>>();
    // Squared, so the clicks' sharp peaks count far above speech or music in the same notes.
    Envelope { v: v.into_iter().map(|x| x * x).collect(), start: s.start }
}

/// A tempo found, and how strongly the onsets repeat at it (0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tempo {
    pub bpm: f64,
    pub strength: f32,
}

/// The tempo of `e`, when the onsets repeat at all.
pub fn tempo(e: &Envelope) -> Option<Tempo> {
    let mean = e.v.iter().sum::<f32>() / e.v.len().max(1) as f32;
    let v: Vec<f32> = e.v.iter().map(|x| x - mean).collect();
    let v = &v;
    let lo = (FPS * 60.0 / FASTEST).floor() as usize;
    let hi = ((FPS * 60.0 / SLOWEST).ceil() as usize).min(v.len() / 2);
    if hi <= lo + 2 {
        return None;
    }
    let ac = |lag: usize| -> f32 { v.iter().zip(&v[lag..]).map(|(a, b)| a * b).sum::<f32>() / (v.len() - lag) as f32 };
    let zero = ac(0);
    if zero <= 0.0 {
        return None;
    }
    let r: Vec<f32> = (0..=hi + 1).map(|l| if l < lo - 1 { 0.0 } else { ac(l) / zero }).collect();
    let usual = FPS * 60.0 / USUAL_BPM;
    let weight = |lag: f64| (-0.5 * ((lag / usual).log2() / SPREAD_OCTAVES).powi(2)).exp() as f32;
    let mut best = (lo..=hi).max_by(|a, b| (r[*a] * weight(*a as f64)).total_cmp(&(r[*b] * weight(*b as f64))))?;
    // A beat repeats at twice its period just as strongly, so the usual-tempo weight can pick
    // the slower of the two. When half the lag is about as strong, that is the beat.
    let half = (best as f64 / 2.0).round() as usize;
    if half > lo {
        let near = (half - 1..=(half + 1).min(hi)).max_by(|a, b| r[*a].total_cmp(&r[*b]))?;
        if r[near] >= SAME_PEAK * r[best] {
            best = near;
        }
    }
    // The peak between lags: a parabola through it and its neighbours.
    let (y0, y1, y2) = (r[best - 1], r[best], r[best + 1]);
    let bend = y0 - 2.0 * y1 + y2;
    let shift = if bend < 0.0 { (0.5 * (y0 - y2) / bend).clamp(-0.5, 0.5) } else { 0.0 };
    let lag = best as f64 + shift as f64;
    let mut bpm = FPS * 60.0 / lag;
    // Faster than songs are usually counted, with every other beat the stronger: those are the
    // beat. At usual tempos a strong and weak beat (a kick and a snare) stay two beats.
    let at = e.start;
    if bpm > USUAL_BPM && bpm / 2.0 >= SLOWEST && phase(e, bpm / 2.0, at).is_some_and(|(_, firm)| firm >= ALTERNATE) {
        bpm /= 2.0;
    }
    // Whole-frame lags leave the tempo off by up to a few tenths, which over the window moves the
    // beat by tens of milliseconds: the tempo within 2 % on which the onsets agree most is kept.
    let firm = |b: f64| phase(e, b, at).map_or(0.0, |(_, f)| f);
    bpm = (-100..=100).map(|k| bpm * (1.0 + k as f64 * 0.0002)).max_by(|a, b| firm(*a).total_cmp(&firm(*b)))?;
    Some(Tempo { bpm, strength: y1.clamp(0.0, 1.0) })
}

/// Where the beat of `e` falls at tempo `bpm`: seconds after `at` (from 0 up to a beat), and how
/// firmly the onsets agree on it (0 to 1). None with nothing heard.
pub fn phase(e: &Envelope, bpm: f64, at: Instant) -> Option<(f64, f32)> {
    let period = 60.0 / bpm;
    let (mut x, mut y, mut total) = (0f64, 0f64, 0f64);
    for (i, w) in e.v.iter().enumerate() {
        let t = e.start + Duration::from_secs_f64(i as f64 / FPS);
        let d = if t >= at { (t - at).as_secs_f64() } else { -(at - t).as_secs_f64() };
        let a = std::f64::consts::TAU * d / period;
        x += *w as f64 * a.cos();
        y += *w as f64 * a.sin();
        total += *w as f64;
    }
    if total <= 0.0 {
        return None;
    }
    let turn = y.atan2(x).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
    Some((turn * period, ((x * x + y * y).sqrt() / total) as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `secs` of drum-like hits at `bpm`, the first `offset` s in, with a quieter hit between
    /// beats (as songs have), at `rate`, as chunks arriving every 10 ms from `start`.
    fn song(bpm: f64, offset: f64, secs: f64, rate: usize, start: Instant) -> Vec<(Instant, Vec<f32>)> {
        let n = (secs * rate as f64) as usize;
        let mut x = vec![0f32; n];
        let mut seed = 1u32;
        let mut hit = |at: f64, level: f32, x: &mut Vec<f32>| {
            let i0 = (at * rate as f64) as usize;
            for k in 0..(rate / 20) {
                if i0 + k < n {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let noise = (seed >> 16) as f32 / 32_768.0 - 1.0;
                    x[i0 + k] += level * noise * (-(k as f32) / (rate as f32 / 200.0)).exp();
                }
            }
        };
        let period = 60.0 / bpm;
        let mut t = offset;
        while t < secs {
            hit(t, 0.8, &mut x);
            hit(t + period / 2.0, 0.3, &mut x);
            t += period;
        }
        let step = rate / 100;
        x.chunks(step).enumerate().map(|(i, c)| (start + Duration::from_secs_f64((i + 1) as f64 * step as f64 / rate as f64), c.to_vec())).collect()
    }

    fn found(bpm: f64, rate: usize) -> (Tempo, f64) {
        let start = Instant::now();
        let chunks = song(bpm, 0.137, 10.0, rate, start);
        let s = signal(&chunks, rate, start, start + Duration::from_secs(10));
        let e = onsets(&s, &[]);
        let t = tempo(&e).expect("a tempo");
        let (p, _) = phase(&e, t.bpm, start).expect("a beat");
        (t, p)
    }

    /// Tempos across the range, at the two usual speaker rates: within half a beat a minute, at
    /// the tempo counted (not half or double), and the beat within 15 ms of where it falls.
    #[test]
    fn finds_the_tempo_and_the_beat() {
        for (bpm, rate) in [(72.0, 48_000), (98.5, 44_100), (120.0, 48_000), (143.0, 44_100), (174.0, 48_000)] {
            let (t, p) = found(bpm, rate);
            assert!((t.bpm - bpm).abs() < 0.5, "{bpm} at {rate}: found {t:?}");
            assert!(t.strength >= MIN_STRENGTH, "{t:?}");
            let period = 60.0 / bpm;
            let off = (p - 0.137).rem_euclid(period);
            assert!(off.min(period - off) < 0.015, "{bpm}: beat at {p}, not 0.137");
        }
    }

    /// Noise with no beat has no steady tempo.
    #[test]
    fn no_beat_no_tempo() {
        let rate = 48_000;
        let start = Instant::now();
        let mut seed = 7u32;
        let x: Vec<f32> = (0..rate * 10)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as f32 / 65_536.0 - 0.25
            })
            .collect();
        let chunks: Vec<_> = x.chunks(480).enumerate().map(|(i, c)| (start + Duration::from_millis((i as u64 + 1) * 10), c.to_vec())).collect();
        let s = signal(&chunks, rate, start, start + Duration::from_secs(10));
        assert!(tempo(&onsets(&s, &[])).is_none_or(|t| t.strength < MIN_STRENGTH));
    }

    /// The clicks' notes are found apart from the music, and left out of its onsets.
    #[test]
    fn clicks_apart_from_the_music() {
        let rate = 48_000;
        let start = Instant::now();
        let clean = song(100.0, 0.2, 6.0, rate, start);
        let s = signal(&clean, rate, start, start + Duration::from_secs(6));
        let (song_at, _) = phase(&onsets(&s, &[]), 100.0, start).unwrap();
        let mut chunks = clean;
        // Clicks at 100 beats a minute, 0.35 s in: 150 ms after the song's beat.
        let click: Vec<f32> = (0..1440).map(|i| 0.5 * (std::f64::consts::TAU * 1174.66 * i as f64 / rate as f64).sin() as f32 * (-(i as f32) / 300.0).exp()).collect();
        let mut x: Vec<f32> = chunks.iter().flat_map(|(_, c)| c.iter().copied()).collect();
        let mut t = 0.35;
        while t < 6.0 {
            let i0 = (t * rate as f64) as usize;
            for (k, v) in click.iter().enumerate() {
                if i0 + k < x.len() {
                    x[i0 + k] += v;
                }
            }
            t += 0.6;
        }
        chunks = x.chunks(480).enumerate().map(|(i, c)| (start + Duration::from_millis((i as u64 + 1) * 10), c.to_vec())).collect();
        let s = signal(&chunks, rate, start, start + Duration::from_secs(6));
        let (click_at, _) = phase(&tones(&s, &[1174.66, 1567.98]), 100.0, start).unwrap();
        let gap = (click_at - song_at).rem_euclid(0.6);
        assert!((gap - 0.15).abs() < 0.02, "song {song_at}, clicks {click_at}");
    }
}

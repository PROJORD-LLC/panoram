//! Makes the games' sounds: plain game sounds, synthesized here from sine waves and noise, so
//! Projord owns them outright (no recordings, no samples from anywhere). Each game's go in its own
//! first-use pack (`<out>/solitaire/*.wav`, `<out>/pool/*.wav`), uploaded to Projord's download
//! server; none are built into Panoram. Run again to remake them: the noise has a fixed seed, so
//! the files come out the same.
//!
//! `cargo run --release --example sounds -- <out folder>`
//!
//! 48 kHz, 16-bit mono WAV with a 44-byte header. Knocks peak at -6 dBFS, so the host's gain
//! (0 to 1, from how hard the knock was) does the rest; the win and loss peak at -12 dBFS.

use std::f64::consts::TAU;
use std::path::Path;

const RATE: f64 = 48_000.0;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "packs".into());
    let out = Path::new(&out);
    let mut n = Noise(0x5eed_9a3e);
    let sounds: Vec<(&str, &str, Vec<f64>, f64)> = vec![
        ("solitaire", "snap", snap(&mut n), -6.0),
        ("solitaire", "flip", flip(&mut n), -6.0),
        ("solitaire", "shuffle", shuffle(&mut n), -6.0),
        ("solitaire", "win", chime(&[0, 4, 7, 12], 0.11), -12.0),
        ("pool", "clack", clack(&mut n), -6.0),
        ("pool", "cushion", cushion(&mut n), -6.0),
        ("pool", "pocket", pocket(&mut n), -6.0),
        ("pool", "win", chime(&[0, 4, 7, 12], 0.11), -12.0),
        ("pool", "lose", chime(&[7, 3], 0.2), -12.0),
        // Added later: last, so the noise the others take stays the same and their files don't change.
        ("pool", "cue", cue(&mut n), -6.0),
    ];
    for (game, id, s, peak_db) in sounds {
        let dir = out.join(game);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.wav"));
        let bytes = wav(&normalize(s, peak_db));
        std::fs::write(&path, &bytes).unwrap();
        println!("{} {} bytes", path.display(), bytes.len());
    }
}

/// A fixed-seed noise source (xorshift), -1 to 1.
struct Noise(u64);
impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

fn len(secs: f64) -> usize {
    (secs * RATE) as usize
}

/// A two-pole band-pass filter (RBJ), centre `f` Hz, quality `q`.
struct Band {
    b0: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x: [f64; 2],
    y: [f64; 2],
}
impl Band {
    fn new(f: f64, q: f64) -> Band {
        let mut b = Band { b0: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, x: [0.0; 2], y: [0.0; 2] };
        b.tune(f, q);
        b
    }
    fn tune(&mut self, f: f64, q: f64) {
        let w = TAU * f / RATE;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        self.b0 = alpha / a0;
        self.b2 = -alpha / a0;
        self.a1 = -2.0 * w.cos() / a0;
        self.a2 = (1.0 - alpha) / a0;
    }
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b2 * self.x[1] - self.a1 * self.y[0] - self.a2 * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// A decaying sine: frequency, time constant (seconds), level, starting at `at` seconds.
fn ring(s: &mut [f64], at: f64, f: f64, tau: f64, level: f64) {
    let start = len(at);
    for i in start..s.len() {
        let t = (i - start) as f64 / RATE;
        let e = (-t / tau).exp();
        if e < 1e-4 {
            break;
        }
        s[i] += level * e * (TAU * f * t).sin();
    }
}

/// Band-passed noise with an attack and a decay, starting at `at` seconds.
fn burst(s: &mut [f64], n: &mut Noise, at: f64, f: f64, q: f64, attack: f64, tau: f64, level: f64) {
    let mut b = Band::new(f, q);
    let start = len(at);
    for i in start..s.len() {
        let t = (i - start) as f64 / RATE;
        let e = (t / attack).min(1.0) * (-(t - attack).max(0.0) / tau).exp();
        if t > attack && e < 1e-4 {
            break;
        }
        s[i] += level * e * b.run(n.next());
    }
}

/// A card laid down: a short papery tick and a little body under it.
fn snap(n: &mut Noise) -> Vec<f64> {
    let mut s = vec![0.0; len(0.09)];
    burst(&mut s, n, 0.0, 3200.0, 1.2, 0.0008, 0.010, 1.0);
    burst(&mut s, n, 0.0, 900.0, 1.5, 0.001, 0.018, 0.6);
    ring(&mut s, 0.0, 190.0, 0.022, 0.25);
    s
}

/// A card turned over: a quick "fwip", noise swept upward.
fn flip(n: &mut Noise) -> Vec<f64> {
    let total = 0.085;
    let mut s = vec![0.0; len(total)];
    let mut b = Band::new(1200.0, 1.4);
    for (i, x) in s.iter_mut().enumerate() {
        let t = i as f64 / RATE;
        let k = t / total;
        b.tune(1200.0 + 4800.0 * k * k, 1.4);
        // A soft rise and fall.
        let e = (std::f64::consts::PI * k).sin().powf(1.6);
        *x = e * b.run(n.next());
    }
    s
}

/// The deck shuffled: a riffle of small ticks, quick in the middle, then the deck squared.
fn shuffle(n: &mut Noise) -> Vec<f64> {
    let mut s = vec![0.0; len(0.52)];
    let ticks = 26;
    for k in 0..ticks {
        let u = k as f64 / (ticks - 1) as f64;
        // Ease in and out: closer together in the middle.
        let at = 0.02 + 0.36 * (0.5 - 0.5 * (std::f64::consts::PI * u).cos());
        let level = 0.35 + 0.25 * (std::f64::consts::PI * u).sin() + 0.1 * n.next();
        let f = 2600.0 + 900.0 * n.next();
        burst(&mut s, n, at, f, 1.6, 0.0005, 0.006, level);
    }
    // Squared up.
    burst(&mut s, n, 0.43, 1400.0, 1.0, 0.001, 0.016, 0.8);
    ring(&mut s, 0.43, 160.0, 0.03, 0.2);
    s
}

/// Two balls meeting: a hard, bright click with a few short inharmonic rings.
fn clack(n: &mut Noise) -> Vec<f64> {
    let mut s = vec![0.0; len(0.07)];
    burst(&mut s, n, 0.0, 5000.0, 0.9, 0.0002, 0.0015, 1.0);
    for (f, tau, l) in [(2950.0, 0.012, 0.55), (4370.0, 0.009, 0.4), (6120.0, 0.006, 0.3), (7810.0, 0.004, 0.2)] {
        ring(&mut s, 0.0, f, tau, l);
    }
    s
}

/// The cue's leather tip on the cue ball: a duller, shorter knock than two balls meeting, with
/// a little wooden body from the cue.
fn cue(n: &mut Noise) -> Vec<f64> {
    let mut s = vec![0.0; len(0.06)];
    burst(&mut s, n, 0.0, 2200.0, 1.1, 0.0004, 0.003, 1.0);
    for (f, tau, l) in [(1650.0, 0.008, 0.45), (2480.0, 0.005, 0.3), (380.0, 0.012, 0.35)] {
        ring(&mut s, 0.0, f, tau, l);
    }
    s
}

/// A ball against a cushion: a soft, low thump.
fn cushion(n: &mut Noise) -> Vec<f64> {
    let mut s = vec![0.0; len(0.12)];
    burst(&mut s, n, 0.0, 420.0, 0.9, 0.002, 0.03, 1.0);
    ring(&mut s, 0.0, 115.0, 0.045, 0.6);
    burst(&mut s, n, 0.0, 1800.0, 1.0, 0.0005, 0.004, 0.25);
    s
}

/// A ball into a pocket: a thud, then a short roll and settle in the pocket.
fn pocket(n: &mut Noise) -> Vec<f64> {
    let mut s = vec![0.0; len(0.36)];
    ring(&mut s, 0.0, 95.0, 0.07, 0.8);
    burst(&mut s, n, 0.0, 600.0, 1.0, 0.002, 0.03, 0.7);
    // The roll: a few soft knocks, further apart and quieter.
    for (at, l) in [(0.09, 0.32), (0.16, 0.22), (0.215, 0.14), (0.255, 0.08)] {
        burst(&mut s, n, at, 1300.0, 1.4, 0.0005, 0.008, l);
        ring(&mut s, at, 210.0, 0.02, l * 0.5);
    }
    s
}

/// A short chime: soft bell notes `steps` semitones above A4, `gap` seconds apart.
fn chime(steps: &[i32], gap: f64) -> Vec<f64> {
    let last = gap * (steps.len() - 1) as f64;
    let mut s = vec![0.0; len(last + 0.75)];
    for (k, st) in steps.iter().enumerate() {
        let f = 523.25 * 2f64.powf(*st as f64 / 12.0);
        let at = k as f64 * gap;
        // A bell-ish tone: the note, a soft octave, a touch of the twelfth; the last note rings on.
        let tau = if k + 1 == steps.len() { 0.28 } else { 0.16 };
        ring(&mut s, at, f, tau, 1.0);
        ring(&mut s, at, f * 2.0, tau * 0.5, 0.25);
        ring(&mut s, at, f * 3.0, tau * 0.3, 0.08);
    }
    // A few milliseconds of rise on every note: no clicks.
    let rise = len(0.004);
    for (k, _) in steps.iter().enumerate() {
        let start = len(k as f64 * gap);
        for i in 0..rise {
            if let Some(x) = s.get_mut(start + i) {
                *x *= i as f64 / rise as f64;
            }
        }
    }
    s
}

/// Scales to the peak in dB below full scale, fades the last 5 ms out, and trims the silence.
fn normalize(mut s: Vec<f64>, peak_db: f64) -> Vec<f64> {
    let peak = s.iter().fold(0.0f64, |m, x| m.max(x.abs())).max(1e-9);
    let k = 10f64.powf(peak_db / 20.0) / peak;
    for x in s.iter_mut() {
        *x *= k;
    }
    while s.last().is_some_and(|x| x.abs() < 1.0 / 32768.0) {
        s.pop();
    }
    let fade = len(0.005).min(s.len());
    let n = s.len();
    for i in 0..fade {
        s[n - fade + i] *= 1.0 - i as f64 / fade as f64;
    }
    s
}

fn wav(s: &[f64]) -> Vec<u8> {
    let data = (s.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&(RATE as u32).to_le_bytes());
    b.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for x in s {
        b.extend_from_slice(&((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    b
}

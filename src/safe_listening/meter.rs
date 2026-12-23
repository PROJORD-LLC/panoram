//! Loudness and true peak as ITU-R BS.1770-5 measures them: K-weighting (a high shelf and a
//! high-pass), 400 ms blocks every 100 ms, gating at -70 LUFS and 10 LU below the ungated level,
//! and true peak through 4x oversampling. Everything here works on samples in memory.

use std::collections::VecDeque;

/// BS.1770's absolute gate, in LUFS.
pub const ABS_GATE: f64 = -70.0;
/// BS.1770's relative gate, in LU below the level after the absolute gate.
pub const REL_GATE: f64 = -10.0;

/// One second-order section, transposed direct form II, in f64 (the 38 Hz high-pass's poles
/// sit too close to the unit circle for f32).
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Biquad {
    #[inline]
    fn run(&self, z: &mut [f64; 2], x: f64) -> f64 {
        let y = self.b0 * x + z[0];
        z[0] = self.b1 * x - self.a1 * y + z[1];
        z[1] = self.b2 * x - self.a2 * y;
        y
    }
}

/// BS.1770's two K-weighting stages for any sample rate (the analogue prototypes behind its 48 kHz
/// coefficients, through the bilinear transform, as libebur128 does).
pub fn k_weighting(rate: f64) -> [Biquad; 2] {
    let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (std::f64::consts::PI * f0 / rate).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad {
        b0: (vh + vb * k / q + k * k) / a0,
        b1: 2.0 * (k * k - vh) / a0,
        b2: (vh - vb * k / q + k * k) / a0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / q + k * k) / a0,
    };
    let (f0, q) = (38.13547087602444, 0.5003270373238773);
    let k = (std::f64::consts::PI * f0 / rate).tan();
    let a0 = 1.0 + k / q + k * k;
    let high_pass = Biquad { b0: 1.0, b1: -2.0, b2: 1.0, a1: 2.0 * (k * k - 1.0) / a0, a2: (1.0 - k / q + k * k) / a0 };
    [shelf, high_pass]
}

/// BS.1770's channel weights: 1 for left, right and centre; 0 for the LFE of a 5.1 layout
/// (L R C LFE Ls Rs); 1.41 for its surrounds.
fn weights(ch: usize) -> Vec<f64> {
    match ch {
        6 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41],
        n => vec![1.0; n.max(1)],
    }
}

/// K-weights interleaved frames and gives each frame's weighted power (summed over channels).
pub struct KWeight {
    f: [Biquad; 2],
    z: Vec<[[f64; 2]; 2]>,
    w: Vec<f64>,
}

impl KWeight {
    pub fn new(rate: u32, ch: usize) -> KWeight {
        let ch = ch.max(1);
        KWeight { f: k_weighting(rate.max(1) as f64), z: vec![[[0.0; 2]; 2]; ch], w: weights(ch) }
    }

    /// One frame (one sample per channel): its K-weighted power, channels weighted and summed.
    #[inline]
    pub fn frame(&mut self, frame: &[f32]) -> f64 {
        let mut p = 0.0;
        for ((x, z), w) in frame.iter().zip(self.z.iter_mut()).zip(&self.w) {
            let [z0, z1] = z;
            let y = self.f[1].run(z1, self.f[0].run(z0, *x as f64));
            p += w * y * y;
        }
        p
    }
}

/// Loudness in LUFS of a mean K-weighted power.
pub fn lufs(power: f64) -> f64 {
    if power > 0.0 { -0.691 + 10.0 * power.log10() } else { f64::NEG_INFINITY }
}

/// The mean K-weighted power of a loudness in LUFS.
pub fn power(lufs: f64) -> f64 {
    10f64.powf((lufs + 0.691) / 10.0)
}

/// Collects frame powers into 100 ms steps; four steps make a 400 ms block (75% overlap).
pub struct Steps {
    len: usize,
    n: usize,
    acc: f64,
    last: VecDeque<f64>,
}

impl Steps {
    pub fn new(rate: u32) -> Steps {
        Steps { len: (rate as usize / 10).max(1), n: 0, acc: 0.0, last: VecDeque::with_capacity(4) }
    }

    /// Adds a frame's power. At the end of each step: that step's mean power, and the 400 ms
    /// block's once four steps are in.
    #[inline]
    pub fn push(&mut self, p: f64) -> Option<(f64, Option<f64>)> {
        self.acc += p;
        self.n += 1;
        if self.n < self.len {
            return None;
        }
        let step = self.acc / self.n as f64;
        self.acc = 0.0;
        self.n = 0;
        if self.last.len() == 4 {
            self.last.pop_front();
        }
        self.last.push_back(step);
        let block = (self.last.len() == 4).then(|| self.last.iter().sum::<f64>() / 4.0);
        Some((step, block))
    }
}

/// Gated loudness (BS.1770's integrated loudness) of 400 ms block powers; None when every block
/// is below the absolute gate.
pub fn gated(blocks: impl Iterator<Item = f64> + Clone) -> Option<f64> {
    let abs = power(ABS_GATE);
    let (sum, n) = blocks.clone().filter(|p| *p > abs).fold((0.0, 0usize), |(s, n), p| (s + p, n + 1));
    if n == 0 {
        return None;
    }
    let rel = power(lufs(sum / n as f64) + REL_GATE).max(abs);
    let (sum, n) = blocks.filter(|p| *p > rel).fold((0.0, 0usize), |(s, n), p| (s + p, n + 1));
    (n > 0).then(|| lufs(sum / n as f64))
}

/// Taps per phase of the 4x oversampler (48 in all, as BS.1770's example filter has).
pub const TAPS: usize = 12;
/// The oversampler's delay, in input samples: its estimates are for the sample this far back.
pub const TP_DELAY: usize = TAPS / 2 - 1;

/// True peak: the signal between samples, by 4x oversampling with a windowed-sinc filter.
pub struct TruePeak {
    /// Coefficients by phase (0, 1/4, 2/4, 3/4 of a sample), newest sample first.
    h: [[f32; TAPS]; 4],
    /// The largest sum of absolute coefficients of a phase: no estimate is bigger than this times
    /// the biggest sample it saw, so quiet stretches can skip the filter.
    pub gain_bound: f32,
    hist: Vec<[f32; TAPS]>,
    at: usize,
}

impl TruePeak {
    pub fn new(ch: usize) -> TruePeak {
        let mut h = [[0f32; TAPS]; 4];
        let half = TAPS as f64 / 2.0;
        let mut bound = 0f32;
        for (k, phase) in h.iter_mut().enumerate() {
            let f = k as f64 / 4.0;
            let mut sum = 0.0;
            let mut taps = [0f64; TAPS];
            for (j, t) in taps.iter_mut().enumerate() {
                // The estimate is for the time TP_DELAY - f samples before the newest.
                let u = j as f64 - TP_DELAY as f64 - f;
                let sinc = if u.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * u).sin() / (std::f64::consts::PI * u) };
                let win = if u.abs() < half { 0.5 * (1.0 + (std::f64::consts::PI * u / half).cos()) } else { 0.0 };
                *t = sinc * win;
                sum += *t;
            }
            for (j, t) in taps.iter().enumerate() {
                phase[j] = (t / sum) as f32;
            }
            bound = bound.max(phase.iter().map(|v| v.abs()).sum());
        }
        TruePeak { h, gain_bound: bound, hist: vec![[0.0; TAPS]; ch.max(1)], at: 0 }
    }

    /// Adds a frame without estimating (cheap): for quiet stretches.
    #[inline]
    pub fn skip(&mut self, frame: &[f32]) {
        self.at = (self.at + TAPS - 1) % TAPS;
        for (h, x) in self.hist.iter_mut().zip(frame) {
            h[self.at] = *x;
        }
    }

    /// Adds a frame and gives the largest absolute value, over every channel, of the signal
    /// between the sample [`TP_DELAY`] back and the one before that.
    #[inline]
    pub fn push(&mut self, frame: &[f32]) -> f32 {
        self.skip(frame);
        let mut peak = 0f32;
        for h in &self.hist {
            for phase in &self.h {
                let mut v = 0f32;
                for (j, c) in phase.iter().enumerate() {
                    v += c * h[(self.at + j) % TAPS];
                }
                peak = peak.max(v.abs());
            }
        }
        peak
    }
}

/// What a whole clip measures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// Integrated (gated) loudness, LUFS.
    pub lufs: f64,
    /// True peak, as a linear value (1 is full scale).
    pub true_peak: f32,
}

/// Measures interleaved samples fed packet by packet.
pub struct Measure {
    ch: usize,
    k: KWeight,
    steps: Steps,
    tp: TruePeak,
    blocks: Vec<f64>,
    peak: f32,
    part: Vec<f32>,
}

impl Measure {
    pub fn new(rate: u32, ch: usize) -> Measure {
        let ch = ch.max(1);
        Measure { ch, k: KWeight::new(rate, ch), steps: Steps::new(rate), tp: TruePeak::new(ch), blocks: vec![], peak: 0.0, part: vec![] }
    }

    pub fn push(&mut self, samples: &[f32]) {
        let feed = |me: &mut Measure, frame: &[f32]| {
            if let Some((_, Some(b))) = me.steps.push(me.k.frame(frame)) {
                me.blocks.push(b);
            }
            let p = me.tp.push(frame);
            me.peak = me.peak.max(p);
        };
        let mut i = 0;
        if !self.part.is_empty() {
            while self.part.len() < self.ch && i < samples.len() {
                self.part.push(samples[i]);
                i += 1;
            }
            if self.part.len() == self.ch {
                let f = std::mem::take(&mut self.part);
                feed(self, &f);
            }
        }
        let rest = &samples[i..];
        let whole = rest.len() / self.ch * self.ch;
        for frame in rest[..whole].chunks_exact(self.ch) {
            feed(self, frame);
        }
        self.part.extend_from_slice(&rest[whole..]);
    }

    pub fn finish(mut self) -> Option<Measured> {
        // Flush the oversampler so the last samples' peaks count.
        let zero = vec![0f32; self.ch];
        for _ in 0..TAPS {
            let p = self.tp.push(&zero);
            self.peak = self.peak.max(p);
        }
        Some(Measured { lufs: gated(self.blocks.iter().copied())?, true_peak: self.peak })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A sine, `db` dBFS peak, `secs` long, on every one of `ch` channels.
    pub fn sine(rate: u32, ch: usize, hz: f64, db: f64, secs: f64, phase: f64) -> Vec<f32> {
        let a = 10f64.powf(db / 20.0);
        let n = (rate as f64 * secs) as usize;
        (0..n).flat_map(|i| std::iter::repeat_n((a * (2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64 + phase).sin()) as f32, ch)).collect()
    }

    fn measure(rate: u32, ch: usize, s: &[f32]) -> Measured {
        let mut m = Measure::new(rate, ch);
        // In uneven packets, as decoders hand them over.
        for part in s.chunks(1001) {
            m.push(part);
        }
        m.finish().unwrap()
    }

    #[test]
    fn k_weighting_matches_bs1770_at_48k() {
        let [s, h] = k_weighting(48_000.0);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-8;
        assert!(near(s.b0, 1.53512485958697) && near(s.b1, -2.69169618940638) && near(s.b2, 1.19839281085285));
        assert!(near(s.a1, -1.69065929318241) && near(s.a2, 0.73248077421585));
        assert!(near(h.a1, -1.99004745483398) && near(h.a2, 0.99007225036621));
    }

    #[test]
    fn ebu_tech_3341_levels() {
        // Case 1: 1 kHz at -23 dBFS on both channels reads -23 LUFS; case 2 the same at -33.
        for rate in [44_100, 48_000] {
            for db in [-23.0, -33.0] {
                let m = measure(rate, 2, &sine(rate, 2, 1000.0, db, 20.0, 0.0));
                assert!((m.lufs - db).abs() < 0.1, "{rate} {db}: {}", m.lufs);
            }
        }
        // Cases 3 and 4: -36, -23, -36 dBFS for 10, 60, 10 s (and -72, -36, -23, -36, -72) read
        // -23: the gates leave the quiet parts out.
        let rate = 48_000;
        let mut s = sine(rate, 2, 1000.0, -36.0, 10.0, 0.0);
        s.extend(sine(rate, 2, 1000.0, -23.0, 60.0, 0.0));
        s.extend(sine(rate, 2, 1000.0, -36.0, 10.0, 0.0));
        let m = measure(rate, 2, &s);
        assert!((m.lufs + 23.0).abs() < 0.1, "{}", m.lufs);
        let mut s = sine(rate, 2, 1000.0, -72.0, 10.0, 0.0);
        s.extend(sine(rate, 2, 1000.0, -36.0, 10.0, 0.0));
        s.extend(sine(rate, 2, 1000.0, -23.0, 60.0, 0.0));
        s.extend(sine(rate, 2, 1000.0, -36.0, 10.0, 0.0));
        s.extend(sine(rate, 2, 1000.0, -72.0, 10.0, 0.0));
        let m = measure(rate, 2, &s);
        assert!((m.lufs + 23.0).abs() < 0.1, "{}", m.lufs);
        // Silence has no loudness.
        let mut q = Measure::new(rate, 2);
        q.push(&vec![0.0; 96_000]);
        assert!(q.finish().is_none());
    }

    #[test]
    fn true_peak_between_samples() {
        // A quarter of the rate, 45 degrees off: every sample is 3 dB under the real peak.
        let rate = 48_000;
        let s = sine(rate, 1, 12_000.0, -6.0, 1.0, std::f64::consts::FRAC_PI_4);
        let sample_peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
        let m = measure(rate, 1, &s);
        let db = 20.0 * (m.true_peak as f64).log10();
        assert!((20.0 * (sample_peak as f64).log10() + 9.03).abs() < 0.05);
        assert!((db + 6.0).abs() < 0.3, "true peak {db:.2} dBTP");
        // Low frequencies: the true peak is the sample peak.
        let m = measure(rate, 2, &sine(rate, 2, 997.0, -1.0, 1.0, 0.3));
        assert!((20.0 * (m.true_peak as f64).log10() + 1.0).abs() < 0.05, "{}", m.true_peak);
    }
}

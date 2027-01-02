//! Whether someone is speaking: a small learned speech detector, Silero VAD's 16 kHz network (MIT,
//! Silero Team), run here on the processor. It tells speech from game sounds, music, taps and
//! thumps far better than loudness and pitch alone: a game's bass thumps opened the bubble and came
//! out as "Click the search bar." (Dec 24, 2026).
//!
//! `assets/speaking.bin` is made by projord-ai `training/speaking/export.py` from Silero's own
//! weights, or by `training/speaking/release.py` from a version retrained on Projord's PC: the network's
//! weights at half precision, without the short-time Fourier transform's, which are a Hann window
//! times a discrete Fourier transform and computed here. Every 512 samples (32 ms) it gives the
//! chance that they're speech, carrying a little memory (an LSTM's) from one to the next.

use crate::neural::speech::from_half;
use std::sync::OnceLock;

static FILE: &[u8] = include_bytes!(concat!(env!("PANORAM_OWN_MODELS"), "/speaking.bin"));

/// Samples per answer, at 16 kHz.
pub const CHUNK: usize = 512;
/// The rate it hears at.
pub const RATE: usize = 16_000;
/// From this chance a stretch counts as speech starting, and above [`KEEP`] as still going: the
/// values Silero's own wrapper uses.
pub const START: f32 = 0.5;
pub const KEEP: f32 = 0.35;

const CONTEXT: usize = 64;
const WINDOW: usize = 256;
const HOP: usize = 128;
const BINS: usize = WINDOW / 2 + 1;
const HIDDEN: usize = 128;

struct Conv {
    w: Vec<f32>,
    b: Vec<f32>,
    out: usize,
    inp: usize,
    stride: usize,
}

impl Conv {
    /// Three wide, padded by one each side; `x` is `inp` channels of `t` steps.
    fn run(&self, x: &[f32], t: usize) -> (Vec<f32>, usize) {
        let t_out = (t + 2 - 3) / self.stride + 1;
        // Each output step's three inputs from every channel, laid out as the weights are
        // (channel, then the three taps), zero past either end: one plain dot product a step.
        let mut taps = vec![0.0f32; t_out * self.inp * 3];
        for to in 0..t_out {
            let row = &mut taps[to * self.inp * 3..(to + 1) * self.inp * 3];
            for i in 0..self.inp {
                for j in 0..3 {
                    let ti = (to * self.stride + j) as isize - 1;
                    if ti >= 0 && (ti as usize) < t {
                        row[i * 3 + j] = x[i * t + ti as usize];
                    }
                }
            }
        }
        let mut y = vec![0.0f32; self.out * t_out];
        for o in 0..self.out {
            let w = &self.w[o * self.inp * 3..(o + 1) * self.inp * 3];
            for to in 0..t_out {
                let s = dot(w, &taps[to * self.inp * 3..(to + 1) * self.inp * 3]);
                y[o * t_out + to] = (self.b[o] + s).max(0.0);
            }
        }
        (y, t_out)
    }
}

struct Weights {
    convs: [Conv; 4],
    w_ih: Vec<f32>,
    w_hh: Vec<f32>,
    bias: Vec<f32>,
    out_w: Vec<f32>,
    out_b: f32,
}

impl Weights {
    fn read(file: &[u8]) -> Option<Weights> {
        if file.get(..4)? != b"PSPK" || u32_at(file, 4)? != 1 || u32_at(file, 8)? != 16 {
            return None;
        }
        let mut at = 12;
        let mut next = |len: usize| -> Option<Vec<f32>> {
            if u32_at(file, at)? as usize != len {
                return None;
            }
            let bytes = file.get(at + 4..at + 4 + len * 2)?;
            at += 4 + len * 2;
            Some(bytes.chunks_exact(2).map(|c| from_half(u16::from_le_bytes([c[0], c[1]]))).collect())
        };
        let mut conv = |out: usize, inp: usize, stride: usize| -> Option<Conv> {
            Some(Conv { w: next(out * inp * 3)?, b: next(out)?, out, inp, stride })
        };
        let convs = [conv(128, BINS, 1)?, conv(64, 128, 2)?, conv(64, 64, 2)?, conv(128, 64, 1)?];
        let w = Weights {
            convs,
            w_ih: next(4 * HIDDEN * HIDDEN)?,
            w_hh: next(4 * HIDDEN * HIDDEN)?,
            bias: next(4 * HIDDEN)?,
            out_w: next(HIDDEN)?,
            out_b: next(1)?[0],
        };
        (at == file.len()).then_some(w)
    }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// In tests: whether this build doesn't carry the model (own_models.rs `not_built_in`).
#[cfg(test)]
pub fn not_built_in() -> bool {
    crate::own_models::not_built_in(FILE, "speaking.bin")
}

fn weights() -> Option<&'static Weights> {
    static W: OnceLock<Option<Weights>> = OnceLock::new();
    W.get_or_init(|| Weights::read(FILE)).as_ref()
}

/// The 256-point transform's tables: the window, and the turns for each stage.
struct Fft {
    hann: [f32; WINDOW],
    cos: [f32; WINDOW / 2],
    sin: [f32; WINDOW / 2],
}

fn fft_tables() -> &'static Fft {
    static T: OnceLock<Fft> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Fft { hann: [0.0; WINDOW], cos: [0.0; WINDOW / 2], sin: [0.0; WINDOW / 2] };
        for n in 0..WINDOW {
            t.hann[n] = (0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / WINDOW as f64).cos()) as f32;
        }
        for k in 0..WINDOW / 2 {
            let a = -2.0 * std::f64::consts::PI * k as f64 / WINDOW as f64;
            t.cos[k] = a.cos() as f32;
            t.sin[k] = a.sin() as f32;
        }
        t
    })
}

/// The magnitudes of bins 0 to 128 of 256 windowed samples.
fn spectrum(x: &[f32], out: &mut [f32]) {
    let t = fft_tables();
    let mut re = [0.0f32; WINDOW];
    let mut im = [0.0f32; WINDOW];
    // In bit-reversed order, so the stages below work in place.
    for (n, &v) in x.iter().enumerate().take(WINDOW) {
        let r = (n as u8).reverse_bits() as usize;
        re[r] = v * t.hann[n];
    }
    let mut len = 2;
    while len <= WINDOW {
        let step = WINDOW / len;
        for start in (0..WINDOW).step_by(len) {
            for k in 0..len / 2 {
                let (c, s) = (t.cos[k * step], t.sin[k * step]);
                let (a, b) = (start + k, start + k + len / 2);
                let (xr, xi) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - xr;
                im[b] = im[a] - xi;
                re[a] += xr;
                im[a] += xi;
            }
        }
        len *= 2;
    }
    for k in 0..BINS {
        out[k] = (re[k] * re[k] + im[k] * im[k]).sqrt();
    }
}

/// A running detector: feed it 16 kHz sound as it comes; it answers every 32 ms.
pub struct Detector {
    w: &'static Weights,
    h: [f32; HIDDEN],
    c: [f32; HIDDEN],
    /// The last 64 samples of the previous 512, which each answer also looks at.
    context: [f32; CONTEXT],
    pending: Vec<f32>,
    last: f32,
}

impl Detector {
    /// None only if the weights built into Panoram don't read (a test checks they do).
    pub fn new() -> Option<Detector> {
        Some(Detector { w: weights()?, h: [0.0; HIDDEN], c: [0.0; HIDDEN], context: [0.0; CONTEXT], pending: Vec::with_capacity(CHUNK * 2), last: 0.0 })
    }

    /// Takes in `samples` and returns the chance of speech in the latest 32 ms heard in full.
    pub fn hear(&mut self, samples: &[f32]) -> f32 {
        self.pending.extend_from_slice(samples);
        let whole = self.pending.len() / CHUNK * CHUNK;
        for i in (0..whole).step_by(CHUNK) {
            let mut chunk = [0.0f32; CHUNK];
            chunk.copy_from_slice(&self.pending[i..i + CHUNK]);
            self.last = self.answer(&chunk);
        }
        self.pending.drain(..whole);
        self.last
    }

    fn answer(&mut self, chunk: &[f32; CHUNK]) -> f32 {
        // The 64 samples before, the 512, then 64 reflected past the end.
        const LEN: usize = CONTEXT + CHUNK;
        let mut x = [0.0f32; LEN + CONTEXT];
        x[..CONTEXT].copy_from_slice(&self.context);
        x[CONTEXT..LEN].copy_from_slice(chunk);
        for i in 0..CONTEXT {
            x[LEN + i] = x[LEN - 2 - i];
        }
        self.context.copy_from_slice(&x[LEN - CONTEXT..LEN]);
        let frames = (x.len() - WINDOW) / HOP + 1;
        let mut spec = vec![0.0f32; BINS * frames];
        let mut bins = [0.0f32; BINS];
        for f in 0..frames {
            spectrum(&x[f * HOP..f * HOP + WINDOW], &mut bins);
            for k in 0..BINS {
                spec[k * frames + f] = bins[k];
            }
        }
        let (mut y, mut t) = (spec, frames);
        for conv in &self.w.convs {
            (y, t) = conv.run(&y, t);
        }
        // The first step of the last layer's output, 128 numbers, into the LSTM.
        let feed: Vec<f32> = (0..HIDDEN).map(|i| y[i * t]).collect();
        let mut gates = self.w.bias.clone();
        for (g, gate) in gates.iter_mut().enumerate() {
            let (wi, wh) = (&self.w.w_ih[g * HIDDEN..(g + 1) * HIDDEN], &self.w.w_hh[g * HIDDEN..(g + 1) * HIDDEN]);
            *gate += dot(wi, &feed) + dot(wh, &self.h);
        }
        let mut out = self.w.out_b;
        for j in 0..HIDDEN {
            let (i, f, g, o) = (sigmoid(gates[j]), sigmoid(gates[HIDDEN + j]), gates[2 * HIDDEN + j].tanh(), sigmoid(gates[3 * HIDDEN + j]));
            self.c[j] = f * self.c[j] + i * g;
            self.h[j] = o * self.c[j].tanh();
            out += self.w.out_w[j] * self.h[j].max(0.0);
        }
        sigmoid(out)
    }
}

/// In eight running sums, so the compiler can add eight at a time.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut s = [0.0f32; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let tail: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in ca.zip(cb) {
        for k in 0..8 {
            s[k] += x[k] * y[k];
        }
    }
    s.iter().sum::<f32>() + tail
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answers of the model in assets/speaking.bin on hiss, Pano saying "Pano, open Chrome."
    /// and made-up bass thumps, written beside it by projord-ai: from Silero's original model
    /// (export.py, onnxruntime at full precision), or from a retrained version at the precision the
    /// file stores (training/speaking/release.py).
    #[test]
    fn matches_the_original() {
        let r = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/speaking/reference.bin")).unwrap();
        let (n, m) = (u32_at(&r, 0).unwrap() as usize, u32_at(&r, 4).unwrap() as usize);
        let pcm: Vec<f32> = r[8..8 + n * 2].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let want: Vec<f32> = r[8 + n * 2..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(want.len(), m);
        if crate::own_models::not_built_in(FILE, "speaking.bin") {
            return;
        }
        let mut d = Detector::new().expect("assets/speaking.bin didn't read");
        let mut worst = 0.0f32;
        for (i, chunk) in pcm.chunks_exact(CHUNK).enumerate() {
            let got = d.hear(chunk);
            worst = worst.max((got - want[i]).abs());
            // Half-precision weights move an answer by at most 0.03 (export.py compare).
            assert!((got - want[i]).abs() < 0.04, "32 ms piece {i}: {got:.4}, the original {:.4}", want[i]);
            assert_eq!(got >= START, want[i] >= START, "piece {i} on the other side: {got:.4} against {:.4}", want[i]);
        }
        // The speech is heard as speech, and the hiss and thumps aren't.
        let speech_from = 16_000 / 2 / CHUNK + 2;
        let thumps_from = (n - 16_000) / CHUNK + 2;
        assert!(want[speech_from..thumps_from - 2].iter().any(|&p| p >= START));
        assert!(want[..speech_from - 2].iter().chain(&want[thumps_from..]).all(|&p| p < START));
        eprintln!("largest difference from the original: {worst:.4}");
    }

    #[test]
    fn answers_as_sound_comes_in_any_size() {
        if not_built_in() {
            return;
        }
        let r = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/speaking/reference.bin")).unwrap();
        let n = u32_at(&r, 0).unwrap() as usize;
        let pcm: Vec<f32> = r[8..8 + n * 2].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let (mut a, mut b) = (Detector::new().unwrap(), Detector::new().unwrap());
        let whole: Vec<f32> = pcm.chunks_exact(CHUNK).map(|c| a.hear(c)).collect();
        // 30 ms at a time, as the microphone's frames come: the same answers once each 512 is in.
        let mut last = Vec::new();
        let mut fed = 0;
        for f in pcm.chunks(480) {
            let p = b.hear(f);
            let before = fed / CHUNK;
            fed += f.len();
            if fed / CHUNK > before {
                last.push(p);
            }
        }
        assert_eq!(&whole[..last.len()], &last[..]);
    }
}

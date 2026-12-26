//! Whether the speaker has finished their turn, from the sound of their voice rather than their
//! words: how a sentence falls or hangs at its end, its pace, a breath held mid-thought. A small
//! learned model (8 million weights) run here on the processor, on Panoram's engine.
//!
//! The model is Whisper Tiny's encoder cut to 8 s, then a pooling over those 8 s and a small
//! classifier. Its input is the Whisper log-mel of the last 8 s of the utterance, zeros padded at
//! the start, the samples first scaled to zero mean and unit variance. `assets/turn-end.bin` is
//! made by projord-ai `training/turn_end/export.py`: a safetensors file with the encoder's matrices
//! at 8 bits in blocks of 32 (neural/quant.rs q8_0) and the rest at half precision; the position
//! table is Whisper's sinusoids, computed here. See `LICENSE-turn-end` for the model's licence.
//!
//! The encoder runs on the graphics card when one passes its check (speech's engine,
//! `Speech::encoder_only`, opened on a thread of its own at the first call), otherwise on the
//! processor. The features keep each frame's spectrum between calls while the same utterance
//! grows, so a call works out only the frames it hasn't seen. PANORAM_TURN_END=cpu keeps it on the
//! processor; =plain runs the first version (everything from scratch, on the processor).

use crate::neural::cpu::{product, product_alone};
use crate::neural::speech::{sinusoids, Tensors};
use rayon::prelude::*;
use std::sync::{Mutex, OnceLock};

static FILE: &[u8] = include_bytes!("../assets/turn-end.bin");

/// The rate it hears at.
const RATE: usize = 16_000;
/// The most it listens to: the last 8 s.
const SAMPLES: usize = RATE * 8;
const FFT: usize = 400;
const HOP: usize = 160;
const BINS: usize = FFT / 2 + 1;
const MELS: usize = 80;
/// Mel frames in 8 s, and positions after the encoder's second convolution halves them.
const FRAMES: usize = SAMPLES / HOP;
const POSITIONS: usize = FRAMES / 2;
const WIDTH: usize = 384;
const HEADS: usize = 6;
const LAYERS: usize = 4;

/// The chance (0 to 1) that the speaker has finished their turn, from `samples`: 16 kHz mono, the
/// utterance so far (only its last 8 s are heard). None when the model can't run. Measured with
/// turn_end::tests::speed while other builds ran: a call takes about 7 ms with the encoder on an
/// RTX 2080 SUPER (3.7 ms of it the card) and 30 to 35 ms on a 6-core Ryzen 5 7600X, nearly all of
/// it the encoder, so it can be asked again as a silence grows.
pub fn finished_chance(samples: &[f32]) -> Option<f32> {
    let m = model()?;
    let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.chance(samples, way()))).ok()?;
    p.is_finite().then_some(p.clamp(0.0, 1.0))
}

/// How the model runs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// The first version: features and encoder from scratch at every call, on the processor.
    Plain,
    /// Features kept between calls, the encoder on the processor.
    Cpu,
    /// As Cpu, with the encoder on the graphics card once it has passed its check.
    Card,
}

fn way() -> Way {
    static W: OnceLock<Way> = OnceLock::new();
    *W.get_or_init(|| match std::env::var("PANORAM_TURN_END").as_deref() {
        Ok("plain") => Way::Plain,
        Ok("cpu") => Way::Cpu,
        _ => Way::Card,
    })
}

fn model() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| {
        let m = Model::read(FILE);
        if m.is_some() && way() == Way::Card {
            card::start();
        }
        m
    })
    .as_ref()
}

struct Lin {
    w: Vec<f32>,
    b: Option<Vec<f32>>,
    outs: usize,
    ins: usize,
}

impl Lin {
    /// `x` (rows of `ins`) times the weights, plus the bias.
    fn run(&self, x: &[f32], rows: usize) -> Vec<f32> {
        self.run_part(x, rows, 0, self.outs)
    }

    /// Outputs `from..from + outs` only.
    fn run_part(&self, x: &[f32], rows: usize, from: usize, outs: usize) -> Vec<f32> {
        let mut out = vec![0f32; rows * outs];
        product(&mut out, rows, outs, self.ins, x, (self.ins, 1), &self.w[from * self.ins..], (1, self.ins), 1.0);
        if let Some(b) = &self.b {
            for r in out.chunks_mut(outs) {
                r.iter_mut().zip(&b[from..from + outs]).for_each(|(o, b)| *o += b);
            }
        }
        out
    }
}

struct Norm {
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Norm {
    fn run(&self, x: &[f32]) -> Vec<f32> {
        let n = self.w.len();
        let mut out = vec![0f32; x.len()];
        for (row, o) in x.chunks(n).zip(out.chunks_mut(n)) {
            let mean = row.iter().sum::<f32>() / n as f32;
            let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n as f32;
            let inv = 1.0 / (var + 1e-5).sqrt();
            for i in 0..n {
                o[i] = (row[i] - mean) * inv * self.w[i] + self.b[i];
            }
        }
        out
    }
}

struct Layer {
    norm1: Norm,
    /// The queries', keys' and values' weights as one [3 × WIDTH][WIDTH] matrix (the keys have no
    /// bias: zeros), so they're one product.
    qkv: Lin,
    o: Lin,
    norm2: Norm,
    fc1: Lin,
    fc2: Lin,
}

struct Model {
    conv1: Lin,
    conv2: Lin,
    positions: Vec<f32>,
    layers: Vec<Layer>,
    norm: Norm,
    pool1: Lin,
    pool2: Lin,
    head1: Lin,
    head_norm: Norm,
    head2: Lin,
    head3: Lin,
    /// Each mel band's weight on each frequency bin ([MELS][BINS]).
    filters: Vec<f32>,
    /// The periodic Hann window times the transform: for each of the 400 samples, the cosine and
    /// sine of each bin ([FFT][2 * BINS]), so a frame's spectrum is one matrix product.
    basis: Vec<f32>,
    /// Each column of `basis` summed: the spectrum of a frame of ones, to take a frame's mean out
    /// of its spectrum after the transform.
    ones: Vec<f64>,
    /// The frames' spectra from the last call, for the next.
    seen: Mutex<Seen>,
}

/// The last call's samples and the spectra of its frames (before the samples were scaled), so the
/// next call on the same, longer utterance reuses every frame whose samples it has already had.
#[derive(Default)]
struct Seen {
    /// The samples heard (non-finite ones as 0), from `from` in the utterance to its end.
    samples: Vec<f32>,
    from: usize,
    /// The utterance's length then.
    len: usize,
    /// Where frame 0 was centred, in the utterance (negative inside the zeros before it).
    first: i64,
    /// Each frame's spectrum ([FRAMES + 1][2 * BINS]), and whether it can be reused (not one
    /// that reflects at an end of the 8 s).
    spectra: Vec<f32>,
    kept: Vec<bool>,
}

impl Seen {
    /// How this call's samples (`tail`, the last of an utterance `len` long, non-finite ones as 0)
    /// line up with the last call's: (shift, lo, hi), where sample i now was sample i + shift then
    /// and every sample from lo to hi (now's numbering; lo may be negative, inside the zeros before
    /// the utterance) is unchanged. The same utterance grown at its end has shift 0; one whose
    /// start was cut to keep the last 8 s has its cut as the shift (tried in steps of HOP). None
    /// when nothing lines up.
    fn matching(&self, tail: &[f32], len: usize) -> Option<(i64, i64, i64)> {
        if self.len == 0 || tail.is_empty() {
            return None;
        }
        let from = (len - tail.len()) as i64;
        let (old_from, old_len) = (self.from as i64, self.len as i64);
        let same = |a: f32, b: f32| a.to_bits() == b.to_bits();
        // The first sample (from `begin`) that differs, for a shift.
        let unchanged_to = |shift: i64, begin: i64| -> i64 {
            let end = (from + tail.len() as i64).min(old_len - shift);
            let mut i = begin;
            while i < end && same(tail[(i - from) as usize], self.samples[(i + shift - old_from) as usize]) {
                i += 1;
            }
            i
        };
        let end_for = |shift: i64| (from + tail.len() as i64).min(old_len - shift);
        let try_shift = |shift: i64| -> Option<(i64, i64, i64)> {
            let begin = from.max(old_from - shift);
            let end = end_for(shift);
            if end - begin < FFT as i64 {
                return None;
            }
            let hi = unchanged_to(shift, begin);
            // The zeros before an utterance were zeros both times when both started at its start.
            let lo = if shift == 0 && old_from == 0 && from == 0 { i64::MIN / 4 } else { begin };
            (hi - begin >= FFT as i64).then_some((shift, lo, hi))
        };
        // Unchanged to near the end (the last sample or two may be resampled differently).
        let whole = |m: &(i64, i64, i64)| m.2 >= end_for(m.0) - FFT as i64;
        let grown = try_shift(0);
        if grown.as_ref().is_some_and(whole) {
            return grown;
        }
        // Cut at the start: the new samples were later in the old ones. A shift is tried in full
        // only when 64 samples spread over the overlap agree.
        let spread_agree = |shift: i64| {
            let begin = from.max(old_from - shift);
            let end = end_for(shift);
            end - begin >= FFT as i64
                && (0..64).all(|j| {
                    let i = begin + (end - begin - 1) * j / 63;
                    same(tail[(i - from) as usize], self.samples[(i + shift - old_from) as usize])
                })
        };
        (1..=(self.samples.len() / HOP) as i64)
            .map(|k| k * HOP as i64)
            .filter(|&shift| spread_agree(shift))
            .find_map(|shift| try_shift(shift).filter(whole))
            .or(grown)
    }
}

impl Model {
    fn read(file: &[u8]) -> Option<Model> {
        Self::from_tensors(&Tensors::parse(file).ok()?)
    }

    fn from_tensors(t: &Tensors) -> Option<Model> {
        let get = |name: &str| -> Option<(Vec<usize>, Vec<f32>)> { Some((t.get(name).ok()?.0.clone(), t.f32(name).ok()?)) };
        let lin = |name: &str, bias: bool| -> Option<Lin> {
            let (shape, w) = get(&format!("{name}.weight"))?;
            let b = if bias { Some(get(&format!("{name}.bias"))?.1) } else { None };
            let (outs, ins) = (shape[0], shape[1..].iter().product());
            (w.len() == outs * ins && b.as_ref().is_none_or(|b| b.len() == outs)).then_some(Lin { w, b, outs, ins })
        };
        let norm = |name: &str, n: usize| -> Option<Norm> {
            let (w, b) = (get(&format!("{name}.weight"))?.1, get(&format!("{name}.bias"))?.1);
            (w.len() == n && b.len() == n).then_some(Norm { w, b })
        };
        let layers = (0..LAYERS)
            .map(|i| {
                let p = format!("encoder.layers.{i}");
                let (q, k, v) = (
                    lin(&format!("{p}.self_attn.q_proj"), true)?,
                    lin(&format!("{p}.self_attn.k_proj"), false)?,
                    lin(&format!("{p}.self_attn.v_proj"), true)?,
                );
                if [&q, &k, &v].iter().any(|x| x.outs != WIDTH || x.ins != WIDTH) {
                    return None;
                }
                let mut b = q.b?;
                b.extend(std::iter::repeat_n(0.0, WIDTH));
                b.extend(v.b?);
                let qkv = Lin { w: [q.w, k.w, v.w].concat(), b: Some(b), outs: 3 * WIDTH, ins: WIDTH };
                Some(Layer {
                    norm1: norm(&format!("{p}.self_attn_layer_norm"), WIDTH)?,
                    qkv,
                    o: lin(&format!("{p}.self_attn.out_proj"), true)?,
                    norm2: norm(&format!("{p}.final_layer_norm"), WIDTH)?,
                    fc1: lin(&format!("{p}.fc1"), true)?,
                    fc2: lin(&format!("{p}.fc2"), true)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let m = Model {
            conv1: lin("encoder.conv1", true)?,
            conv2: lin("encoder.conv2", true)?,
            positions: sinusoids(POSITIONS, WIDTH),
            layers,
            norm: norm("encoder.layer_norm", WIDTH)?,
            pool1: lin("pool_attention.0", true)?,
            pool2: lin("pool_attention.2", true)?,
            head1: lin("classifier.0", true)?,
            head_norm: norm("classifier.1", 256)?,
            head2: lin("classifier.4", true)?,
            head3: lin("classifier.6", true)?,
            filters: crate::whisper::mel_filters(MELS, FFT, RATE),
            basis: basis(),
            ones: vec![],
            seen: Mutex::new(Seen::default()),
        };
        let mut m = m;
        m.ones = (0..2 * BINS).map(|k| (0..FFT).map(|n| m.basis[n * 2 * BINS + k] as f64).sum()).collect();
        let sizes = [
            (m.conv1.outs, m.conv1.ins, WIDTH, MELS * 3),
            (m.conv2.outs, m.conv2.ins, WIDTH, WIDTH * 3),
            (m.pool1.outs, m.pool1.ins, 256, WIDTH),
            (m.pool2.outs, m.pool2.ins, 1, 256),
            (m.head1.outs, m.head1.ins, 256, WIDTH),
            (m.head2.outs, m.head2.ins, 64, 256),
            (m.head3.outs, m.head3.ins, 1, 64),
        ];
        let layers_fit = m.layers.iter().all(|l| {
            (l.qkv.outs, l.qkv.ins, l.o.outs, l.o.ins) == (3 * WIDTH, WIDTH, WIDTH, WIDTH)
                && (l.fc1.outs, l.fc1.ins, l.fc2.outs, l.fc2.ins) == (WIDTH * 4, WIDTH, WIDTH, WIDTH * 4)
        });
        (sizes.iter().all(|&(o, i, wo, wi)| o == wo && i == wi) && layers_fit).then_some(m)
    }

    fn chance(&self, samples: &[f32], way: Way) -> f32 {
        if way == Way::Plain {
            return self.classify_plain(&self.features_plain(samples));
        }
        let mel = self.features(samples);
        let x = if way == Way::Card { card::encode(&mel) } else { None };
        self.head(&x.unwrap_or_else(|| self.encoder(&mel)))
    }

    /// The log-mel the model hears ([MELS][FRAMES]), as Whisper's feature extractor makes it with
    /// zero-mean, unit-variance samples: the last 8 s, zeros before them to fill 8 s.
    ///
    /// The samples are scaled after the transform rather than before (it's linear: a frame's
    /// spectrum less the mean times the spectrum of ones, times the scale), so a frame's spectrum
    /// depends only on its own samples. Frames wholly in the zeros before the utterance are zero;
    /// frames the last call worked out on the same samples are reused; only the rest are
    /// transformed.
    fn features(&self, samples: &[f32]) -> Vec<f32> {
        let len = samples.len();
        let tail = &samples[len.saturating_sub(SAMPLES)..];
        let pad = SAMPLES - tail.len();
        let mut x = vec![0f32; SAMPLES];
        for (o, &s) in x[pad..].iter_mut().zip(tail) {
            *o = if s.is_finite() { s } else { 0.0 };
        }
        let mean = x.iter().map(|&v| v as f64).sum::<f64>() / SAMPLES as f64;
        let var = x.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / SAMPLES as f64;
        let scale = 1.0 / (var + 1e-7).sqrt();
        let half = FFT / 2;
        let frames = FRAMES + 1;
        let width = 2 * BINS;
        // Frame f is centred at f·HOP in the 8 s, which starts at `start` in the utterance.
        let start = len as i64 - SAMPLES as i64;
        let reflects = |f: usize| f * HOP < half || f * HOP + half > SAMPLES;
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let matched = seen.matching(&x[pad..], len);
        let mut spectra = vec![0f32; frames * width];
        let mut todo = vec![];
        for f in 0..frames {
            if !reflects(f) && f * HOP + half <= pad {
                continue;
            }
            let centre = start + (f * HOP) as i64;
            if let Some((shift, lo, hi)) = matched {
                // Last time's frame at the same samples, if every one of them is unchanged.
                let old = centre + shift - seen.first;
                let fits = centre - half as i64 >= lo && centre + half as i64 <= hi;
                if fits && !reflects(f) && old >= 0 && old % HOP as i64 == 0 && ((old / HOP as i64) as usize) < frames {
                    let o = (old / HOP as i64) as usize;
                    if seen.kept[o] {
                        spectra[f * width..(f + 1) * width].copy_from_slice(&seen.spectra[o * width..(o + 1) * width]);
                        continue;
                    }
                }
            }
            todo.push(f);
        }
        if !todo.is_empty() {
            // Centred frames: the samples reflected 200 past each end.
            let at = |i: isize| -> f32 {
                let n = SAMPLES as isize;
                let j = if i < 0 { -i } else if i >= n { 2 * (n - 1) - i } else { i };
                x[j as usize]
            };
            let mut windows = vec![0f32; todo.len() * FFT];
            for (w, &f) in windows.chunks_mut(FFT).zip(&todo) {
                let first = (f * HOP) as isize - half as isize;
                for (n, v) in w.iter_mut().enumerate() {
                    *v = at(first + n as isize);
                }
            }
            let mut spec = vec![0f32; todo.len() * width];
            product(&mut spec, todo.len(), width, FFT, &windows, (FFT, 1), &self.basis, (width, 1), 1.0);
            for (row, &f) in spec.chunks(width).zip(&todo) {
                spectra[f * width..(f + 1) * width].copy_from_slice(row);
            }
        }
        let from = len.saturating_sub(SAMPLES);
        seen.samples.clear();
        seen.samples.extend_from_slice(&x[pad..]);
        seen.from = from;
        seen.len = len;
        seen.first = start;
        seen.kept = (0..frames).map(|f| !reflects(f)).collect();
        seen.spectra.clone_from(&spectra);
        drop(seen);
        // Power in each bin of the scaled samples' spectrum, laid out [BINS][frames].
        let mut power = vec![0f32; BINS * frames];
        for f in 0..frames {
            let row = &spectra[f * width..(f + 1) * width];
            for k in 0..BINS {
                let re = ((row[2 * k] as f64 - mean * self.ones[2 * k]) * scale) as f32;
                let im = ((row[2 * k + 1] as f64 - mean * self.ones[2 * k + 1]) * scale) as f32;
                power[k * frames + f] = re * re + im * im;
            }
        }
        let mut mel = vec![0f32; MELS * frames];
        product(&mut mel, MELS, frames, BINS, &self.filters, (BINS, 1), &power, (frames, 1), 1.0);
        let mut out = vec![0f32; MELS * FRAMES];
        for b in 0..MELS {
            for f in 0..FRAMES {
                out[b * FRAMES + f] = mel[b * frames + f].max(1e-10).log10();
            }
        }
        let top = out.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        out.iter_mut().for_each(|v| *v = (v.max(top - 8.0) + 4.0) / 4.0);
        out
    }

    /// The encoder's output ([POSITIONS][WIDTH], after its last norm) for the log-mel.
    fn encoder(&self, mel: &[f32]) -> Vec<f32> {
        let (col, _) = columns(mel, MELS, FRAMES, |c, t| c * FRAMES + t, 1);
        let mut h = self.conv1.run(&col, FRAMES);
        gelu_all(&mut h);
        let (col, n) = columns(&h, WIDTH, FRAMES, |c, t| t * WIDTH + c, 2);
        let mut x = self.conv2.run(&col, n);
        gelu_all(&mut x);
        x.iter_mut().zip(&self.positions).for_each(|(v, p)| *v += p);
        for l in &self.layers {
            let xn = l.norm1.run(&x);
            let qkv = l.qkv.run(&xn, n);
            let o = l.o.run(&attention_fused(&qkv, n), n);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
            let xn = l.norm2.run(&x);
            let mut h = l.fc1.run(&xn, n);
            gelu_all(&mut h);
            let o = l.fc2.run(&h, n);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
        }
        self.norm.run(&x)
    }

    /// The chance of a finished turn from the encoder's output.
    fn head(&self, x: &[f32]) -> f32 {
        let n = POSITIONS;
        // How much each position counts: a softmax over a small network's score for each.
        let mut a = self.pool1.run(x, n);
        a.iter_mut().for_each(|v| *v = v.tanh());
        let mut score = self.pool2.run(&a, n);
        softmax(&mut score);
        let mut pooled = vec![0f32; WIDTH];
        for (row, &s) in x.chunks(WIDTH).zip(&score) {
            pooled.iter_mut().zip(row).for_each(|(p, v)| *p += s * v);
        }
        let mut h = self.head_norm.run(&self.head1.run(&pooled, 1));
        h.iter_mut().for_each(|v| *v = gelu(*v));
        let mut h = self.head2.run(&h, 1);
        h.iter_mut().for_each(|v| *v = gelu(*v));
        let logit = self.head3.run(&h, 1)[0];
        1.0 / (1.0 + (-logit).exp())
    }

    /// Drops the frames kept from the last call.
    #[cfg(test)]
    fn forget(&self) {
        *self.seen.lock().unwrap() = Seen::default();
    }

    /// The first version's features ([`Model::features`] from scratch: the samples scaled before
    /// the transform, every frame transformed).
    fn features_plain(&self, samples: &[f32]) -> Vec<f32> {
        let tail = &samples[samples.len().saturating_sub(SAMPLES)..];
        let mut x = vec![0f32; SAMPLES];
        for (o, &s) in x[SAMPLES - tail.len()..].iter_mut().zip(tail) {
            *o = if s.is_finite() { s } else { 0.0 };
        }
        let mean = x.iter().map(|&v| v as f64).sum::<f64>() / SAMPLES as f64;
        let var = x.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / SAMPLES as f64;
        let scale = 1.0 / (var + 1e-7).sqrt();
        // Centred frames: the samples reflected 200 past each end.
        let half = FFT / 2;
        let at = |i: isize| -> f32 {
            let n = SAMPLES as isize;
            let j = if i < 0 { -i } else if i >= n { 2 * (n - 1) - i } else { i };
            ((x[j as usize] as f64 - mean) * scale) as f32
        };
        let frames = FRAMES + 1;
        let mut windows = vec![0f32; frames * FFT];
        for f in 0..frames {
            let start = (f * HOP) as isize - half as isize;
            for (n, w) in windows[f * FFT..(f + 1) * FFT].iter_mut().enumerate() {
                *w = at(start + n as isize);
            }
        }
        let mut spec = vec![0f32; frames * 2 * BINS];
        product(&mut spec, frames, 2 * BINS, FFT, &windows, (FFT, 1), &self.basis, (2 * BINS, 1), 1.0);
        // Power in each bin, laid out [BINS][frames] for the mel product.
        let mut power = vec![0f32; BINS * frames];
        for f in 0..frames {
            let row = &spec[f * 2 * BINS..(f + 1) * 2 * BINS];
            for k in 0..BINS {
                power[k * frames + f] = row[2 * k] * row[2 * k] + row[2 * k + 1] * row[2 * k + 1];
            }
        }
        let mut mel = vec![0f32; MELS * frames];
        product(&mut mel, MELS, frames, BINS, &self.filters, (BINS, 1), &power, (frames, 1), 1.0);
        // The last frame is dropped, as Whisper's extractor does.
        let mut out = vec![0f32; MELS * FRAMES];
        for b in 0..MELS {
            for f in 0..FRAMES {
                out[b * FRAMES + f] = mel[b * frames + f].max(1e-10).log10();
            }
        }
        let top = out.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        out.iter_mut().for_each(|v| *v = (v.max(top - 8.0) + 4.0) / 4.0);
        out
    }

    /// The first version's chance of a finished turn from the log-mel.
    fn classify_plain(&self, mel: &[f32]) -> f32 {
        let (col, _) = columns(mel, MELS, FRAMES, |c, t| c * FRAMES + t, 1);
        let mut h = self.conv1.run(&col, FRAMES);
        gelu_all(&mut h);
        let (col, n) = columns(&h, WIDTH, FRAMES, |c, t| t * WIDTH + c, 2);
        let mut x = self.conv2.run(&col, n);
        gelu_all(&mut x);
        x.iter_mut().zip(&self.positions).for_each(|(v, p)| *v += p);
        for l in &self.layers {
            let xn = l.norm1.run(&x);
            let (q, k, v) = (l.qkv.run_part(&xn, n, 0, WIDTH), l.qkv.run_part(&xn, n, WIDTH, WIDTH), l.qkv.run_part(&xn, n, 2 * WIDTH, WIDTH));
            let o = l.o.run(&attention(&q, &k, &v, n), n);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
            let xn = l.norm2.run(&x);
            let mut h = l.fc1.run(&xn, n);
            gelu_all(&mut h);
            let o = l.fc2.run(&h, n);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
        }
        let x = self.norm.run(&x);
        // How much each position counts: a softmax over a small network's score for each.
        let mut a = self.pool1.run(&x, n);
        a.iter_mut().for_each(|v| *v = v.tanh());
        let mut score = self.pool2.run(&a, n);
        softmax(&mut score);
        let mut pooled = vec![0f32; WIDTH];
        for (row, &s) in x.chunks(WIDTH).zip(&score) {
            pooled.iter_mut().zip(row).for_each(|(p, v)| *p += s * v);
        }
        let mut h = self.head_norm.run(&self.head1.run(&pooled, 1));
        h.iter_mut().for_each(|v| *v = gelu(*v));
        let mut h = self.head2.run(&h, 1);
        h.iter_mut().for_each(|v| *v = gelu(*v));
        let logit = self.head3.run(&h, 1)[0];
        1.0 / (1.0 + (-logit).exp())
    }
}

/// The transform's table: for sample n and bin k, w(n)·cos(2πkn/400) and -w(n)·sin(2πkn/400),
/// with w the periodic Hann window.
fn basis() -> Vec<f32> {
    let mut b = vec![0f32; FFT * 2 * BINS];
    for n in 0..FFT {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / FFT as f64).cos();
        for k in 0..BINS {
            let a = 2.0 * std::f64::consts::PI * ((k * n) % FFT) as f64 / FFT as f64;
            b[n * 2 * BINS + 2 * k] = (w * a.cos()) as f32;
            b[n * 2 * BINS + 2 * k + 1] = (-w * a.sin()) as f32;
        }
    }
    b
}

/// The columns of a convolution three wide, padded by one each side: for each output step, every
/// channel's three inputs (channel, then tap), as the weights are laid out.
fn columns(input: &[f32], channels: usize, len: usize, at: impl Fn(usize, usize) -> usize, stride: usize) -> (Vec<f32>, usize) {
    let out_len = (len - 1) / stride + 1;
    let mut col = vec![0f32; out_len * channels * 3];
    for t in 0..out_len {
        for c in 0..channels {
            for j in 0..3 {
                let s = (t * stride + j) as isize - 1;
                if s >= 0 && (s as usize) < len {
                    col[t * channels * 3 + c * 3 + j] = input[at(c, s as usize)];
                }
            }
        }
    }
    (col, out_len)
}

/// Every position attending to every other, in each of the six heads.
fn attention(q: &[f32], k: &[f32], v: &[f32], n: usize) -> Vec<f32> {
    let d = WIDTH / HEADS;
    let mut out = vec![0f32; n * WIDTH];
    let mut scores = vec![0f32; n * n];
    let mut head = vec![0f32; n * d];
    for h in 0..HEADS {
        product(&mut scores, n, n, d, &q[h * d..], (WIDTH, 1), &k[h * d..], (1, WIDTH), 1.0 / (d as f32).sqrt());
        scores.par_chunks_mut(n).for_each(softmax);
        product(&mut head, n, d, n, &scores, (n, 1), &v[h * d..], (WIDTH, 1), 1.0);
        for r in 0..n {
            out[r * WIDTH + h * d..r * WIDTH + h * d + d].copy_from_slice(&head[r * d..r * d + d]);
        }
    }
    out
}

/// [`attention`] from the queries, keys and values side by side in each row ([n][3 × WIDTH]): each
/// head's half of the positions on a core of its own, rather than each product spread over every
/// core (a 400 × 400 product is too small to spread well).
fn attention_fused(qkv: &[f32], n: usize) -> Vec<f32> {
    let d = WIDTH / HEADS;
    let row = 3 * WIDTH;
    let parts = 2;
    let per = n.div_ceil(parts);
    let pieces: Vec<(usize, usize, Vec<f32>)> = (0..HEADS * parts)
        .into_par_iter()
        .map(|i| {
            let (h, r0) = (i / parts, (i % parts) * per);
            let rows = per.min(n - r0);
            let mut scores = vec![0f32; rows * n];
            product_alone(&mut scores, rows, n, d, &qkv[r0 * row + h * d..], (row, 1), &qkv[WIDTH + h * d..], (1, row), 1.0 / (d as f32).sqrt());
            scores.chunks_mut(n).for_each(softmax);
            let mut head = vec![0f32; rows * d];
            product_alone(&mut head, rows, d, n, &scores, (n, 1), &qkv[2 * WIDTH + h * d..], (row, 1), 1.0);
            (h, r0, head)
        })
        .collect();
    let mut out = vec![0f32; n * WIDTH];
    for (h, r0, head) in pieces {
        for (r, v) in head.chunks(d).enumerate() {
            out[(r0 + r) * WIDTH + h * d..(r0 + r) * WIDTH + h * d + d].copy_from_slice(v);
        }
    }
    out
}

fn softmax(row: &mut [f32]) {
    let top = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.0;
    for s in row.iter_mut() {
        *s = (*s - top).exp();
        sum += *s;
    }
    row.iter_mut().for_each(|s| *s /= sum);
}

/// Every value through GELU, spread over the processor's cores.
fn gelu_all(x: &mut [f32]) {
    x.par_chunks_mut(4096).for_each(|c| c.iter_mut().for_each(|v| *v = gelu(*v)));
}

fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + erf(x * std::f32::consts::FRAC_1_SQRT_2))
}

/// erf to within 1.5e-7.
fn erf(x: f32) -> f32 {
    let a = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-a * a).exp();
    if x < 0.0 {
        -y
    } else {
        y
    }
}

/// The encoder on the graphics card, on speech's engine (the same Whisper encoder, smaller).
mod card {
    use super::*;
    use crate::neural::speech::{Shape, Speech};
    use anyhow::{anyhow, bail, Result};

    /// The card, once it has passed its check; None before, and when it can't be used.
    static CARD: Mutex<Option<Speech>> = Mutex::new(None);

    /// Opens the card on a thread of its own; calls use the processor until it's ready.
    pub(super) fn start() {
        let _ = std::thread::Builder::new().name("turn-end card".into()).spawn(|| {
            let _ = open_now();
        });
    }

    /// Opens and checks the card, and uses it from now on if it passes.
    pub(super) fn open_now() -> Result<()> {
        let t0 = std::time::Instant::now();
        let got = open();
        let note = match &got {
            Ok(s) => format!("encoder on {} ({:.0} ms to open)", s.adapter, t0.elapsed().as_secs_f64() * 1000.0),
            Err(e) => format!("encoder on the processor: {e:#}"),
        };
        crate::logs::append("turn", &note);
        let s = got?;
        *CARD.lock().unwrap_or_else(|e| e.into_inner()) = Some(s);
        Ok(())
    }

    fn open() -> Result<Speech> {
        let t = Tensors::parse(FILE)?.prefixed("model.");
        let shape = Shape { n_mels: MELS, width: WIDTH, heads: HEADS, enc_layers: LAYERS, dec_layers: 0, vocab: 0, audio_ctx: POSITIONS, text_ctx: 1 };
        Speech::encoder_only(&t, shape, "turn-end", check)
    }

    /// The card's encoder and chance against the processor's on the same made-up log-mel, and how
    /// long each takes (best of three, so first-use costs don't count).
    fn check(s: &mut Speech) -> Result<(f64, f64)> {
        let m = super::model().ok_or_else(|| anyhow!("the model didn't read"))?;
        let mel = crate::neural::sample(MELS * FRAMES, 11, -1.0, 1.5);
        let want = m.encoder(&mel);
        let got = run(s, &mel)?;
        let d = crate::neural::max_diff(&got, &want);
        if !(d <= 1e-3) {
            bail!("the encoder's output differs from the processor's by {d:.2e} of its largest value");
        }
        let (a, b) = (m.head(&got), m.head(&want));
        if !((a - b).abs() <= 1e-3) {
            bail!("the chance differs from the processor's ({a:.5} against {b:.5})");
        }
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let (mut card, mut cpu) = (f64::MAX, f64::MAX);
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            run(s, &mel)?;
            card = card.min(ms(t0));
            let t0 = std::time::Instant::now();
            std::hint::black_box(m.encoder(&mel));
            cpu = cpu.min(ms(t0));
        }
        crate::logs::append("turn", &format!("{}: encoder {card:.1} ms, processor {cpu:.1} ms", s.adapter));
        Ok((card, cpu))
    }

    fn run(s: &mut Speech, mel: &[f32]) -> Result<Vec<f32>> {
        s.encode(mel, FRAMES, FRAMES)?;
        let x = s.features()?;
        if x.len() != POSITIONS * WIDTH {
            bail!("{} numbers back from the card", x.len());
        }
        Ok(x)
    }

    /// The encoder's output from the card, or None when it isn't in use (then or after a fault,
    /// from which on the processor is used).
    pub(super) fn encode(mel: &[f32]) -> Option<Vec<f32>> {
        let mut card = CARD.lock().unwrap_or_else(|e| e.into_inner());
        let s = card.as_mut()?;
        match run(s, mel) {
            Ok(x) => Some(x),
            Err(e) => {
                crate::logs::append("turn", &format!("graphics card: {e:#}; the encoder runs on the processor from now on"));
                *card = None;
                None
            }
        }
    }

    /// The adapter in use, if any.
    #[cfg(test)]
    pub(super) fn adapter() -> Option<String> {
        CARD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.adapter.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEPT: usize = 256;

    struct Clip {
        label: String,
        pcm: Vec<f32>,
        want: f32,
    }

    /// The reference projord-ai `training/turn_end/export.py export` writes beside the weights:
    /// Pano's voices and made-up sounds with the original model's chance for each (onnxruntime at
    /// full precision), and the original's features for the first's last 256 frames (2.56 s).
    fn reference() -> (Vec<Clip>, Vec<f32>) {
        let r = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/turn_end/reference.bin")).unwrap();
        let (clips, at) = read_clips(&r);
        let mel = r[at..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>();
        assert_eq!(mel.len(), MELS * KEPT);
        (clips, mel)
    }

    /// Clips in the reference's format, and where they end.
    fn read_clips(r: &[u8]) -> (Vec<Clip>, usize) {
        assert_eq!(&r[..4], b"PTRN");
        let u32_at = |at: usize| u32::from_le_bytes(r[at..at + 4].try_into().unwrap()) as usize;
        let mut at = 8;
        let mut clips = vec![];
        for _ in 0..u32_at(4) {
            let len = u32_at(at);
            let label = String::from_utf8(r[at + 4..at + 4 + len].to_vec()).unwrap();
            at += 4 + len;
            let n = u32_at(at);
            let want = f32::from_le_bytes(r[at + 4..at + 8].try_into().unwrap());
            let pcm = r[at + 8..at + 8 + n * 2].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
            at += 8 + n * 2;
            clips.push(Clip { label, pcm, want });
        }
        (clips, at)
    }

    /// The ways this computer can run: the processor's two, and the card's when it opens here.
    fn ways() -> Vec<Way> {
        model().unwrap();
        let card = card::adapter().is_some()
            || match card::open_now() {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("no graphics card: {e:#}");
                    false
                }
            };
        if card {
            eprintln!("graphics card: {}", card::adapter().unwrap());
        }
        [Way::Plain, Way::Cpu].into_iter().chain(card.then_some(Way::Card)).collect()
    }

    #[test]
    fn hears_as_the_original_does() {
        let (clips, mel) = reference();
        let m = model().expect("assets/turn-end.bin didn't read");
        // From scratch, then again from the frames kept, then growing by 30 ms of quiet at a time.
        let mut pcm = clips[0].pcm.clone();
        for (what, got) in [("plain", m.features_plain(&pcm)), ("new", m.features(&pcm)), ("kept", m.features(&pcm))] {
            let mut worst = 0.0f32;
            for b in 0..MELS {
                for f in 0..KEPT {
                    worst = worst.max((got[b * FRAMES + FRAMES - KEPT + f] - mel[b * KEPT + f]).abs());
                }
            }
            eprintln!("{what}: largest difference in the features: {worst:.6}");
            assert!(worst < 1e-3, "{what}: features differ from the original's by {worst}");
        }
        // Frames kept from the last call give what working every frame out again gives, and
        // the first version's features to within what the original's are checked to.
        let check = |p: &[f32]| {
            let kept = m.features(p);
            m.forget();
            let fresh = m.features(p);
            let plain = m.features_plain(p);
            let d = |a: &[f32], b: &[f32]| a.iter().zip(b).fold(0f32, |w, (x, y)| w.max((x - y).abs()));
            assert!(d(&kept, &fresh) < 1e-6, "{} samples: kept frames differ from fresh ones by {}", p.len(), d(&kept, &fresh));
            assert!(d(&fresh, &plain) < 1e-3, "{} samples: differs from the first version by {}", p.len(), d(&fresh, &plain));
        };
        for (i, c) in clips.iter().enumerate() {
            pcm.extend_from_slice(&c.pcm[..c.pcm.len().min(480 + i)]);
            m.features(&pcm[..pcm.len() - 480]);
            check(&pcm);
        }
        // Past 8 s, handed over whole and as only its last 8 s (turn_wait.rs), silence growing.
        pcm.extend_from_slice(&clips.last().unwrap().pcm);
        assert!(pcm.len() > SAMPLES);
        for step in 0..6 {
            let before = pcm.clone();
            pcm.extend(std::iter::repeat_n(0.0, 480 << step));
            m.features(&before);
            check(&pcm);
            m.features(&before[before.len() - SAMPLES..]);
            check(&pcm[pcm.len() - SAMPLES..]);
        }
    }

    #[test]
    fn matches_the_original() {
        let (clips, _) = reference();
        let m = model().unwrap();
        for way in ways() {
            let mut worst = 0.0f32;
            for c in &clips {
                let got = m.chance(&c.pcm, way);
                eprintln!("{way:?} {:44} {got:.4} (the original {:.4})", c.label, c.want);
                worst = worst.max((got - c.want).abs());
                // The stored precision moves the chance by at most 0.02 (export.py compare).
                assert!((got - c.want).abs() < 0.03, "{way:?} {}: {got:.4}, the original {:.4}", c.label, c.want);
            }
            eprintln!("{way:?}: largest difference from the original: {worst:.4}");
        }
    }

    /// Every way gives the first version's chance.
    #[test]
    fn every_way_matches_the_first() {
        let (clips, _) = reference();
        let m = model().unwrap();
        for way in ways() {
            let mut worst = 0.0f32;
            for c in &clips {
                worst = worst.max((m.chance(&c.pcm, way) - m.chance(&c.pcm, Way::Plain)).abs());
            }
            eprintln!("{way:?}: largest difference from the first version: {worst:.6}");
            assert!(worst < 1e-3, "{way:?} differs from the first version by {worst}");
        }
    }

    /// Pano's voices saying sentences that end cleanly are heard as finished, and the same
    /// sentences broken off mid-thought as not (the clips in the reference, named by the check
    /// that made them: "finished" or "unfinished").
    #[test]
    fn tells_finished_from_unfinished() {
        let (clips, _) = reference();
        let th = crate::ears::FINISHED_FROM;
        let (mut finished, mut unfinished) = (0, 0);
        for c in &clips {
            let p = model().unwrap().chance(&c.pcm, Way::Cpu);
            if c.label.starts_with("finished") {
                finished += 1;
                assert!(p >= th, "{} heard as unfinished ({p:.3})", c.label);
            } else if c.label.starts_with("unfinished") {
                unfinished += 1;
                assert!(p < th, "{} heard as finished ({p:.3})", c.label);
            }
        }
        assert!(finished > 0 && unfinished > 0);
    }

    #[test]
    fn never_fails_on_odd_sound() {
        for s in [vec![], vec![0.0; 10], vec![0.0; SAMPLES * 2], vec![f32::NAN; 3200], vec![1.0; 16_000], vec![f32::INFINITY; 100]] {
            let p = finished_chance(&s).expect("the model didn't run");
            assert!((0.0..=1.0).contains(&p), "{p}");
            for way in [Way::Plain, Way::Cpu] {
                let p = model().unwrap().chance(&s, way);
                assert!((0.0..=1.0).contains(&p), "{way:?} {p}");
            }
        }
    }

    /// How long a call takes here, each way: back to back, after a second of quiet, and as a
    /// silence grows 30 ms at a time after the words (the frames kept between calls). `cargo test
    /// --profile quick turn_end::tests::speed -- --ignored --nocapture`; PANORAM_GPU picks the card.
    #[test]
    #[ignore]
    fn speed() {
        let (clips, _) = reference();
        let a = &clips[0].pcm;
        let m = model().unwrap();
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let line = |what: &str, mut t: Vec<f64>| {
            t.sort_by(f64::total_cmp);
            eprintln!("{what:28} median {:6.1} ms, fastest {:6.1}, slowest {:6.1} ({} calls)", t[t.len() / 2], t[0], t[t.len() - 1], t.len());
        };
        // Each round runs every way once, so load from other programs falls on all of them alike.
        let ways = ways();
        // First calls (threads starting, the card's first use of each kernel) aren't counted.
        for &way in &ways {
            m.chance(a, way);
        }
        let mut back = vec![vec![]; ways.len()];
        let mut quiet = a.clone();
        for i in 0..30 {
            for (w, &way) in ways.iter().enumerate() {
                // A different utterance each call, so no frames are kept from the last.
                quiet[i % 64] += 1e-4;
                let t = std::time::Instant::now();
                std::hint::black_box(m.chance(&quiet, way));
                back[w].push(ms(t));
            }
        }
        let mut idle = vec![vec![]; ways.len()];
        for i in 0..8 {
            for (w, &way) in ways.iter().enumerate() {
                std::thread::sleep(std::time::Duration::from_secs(1));
                quiet[i % 64] -= 1e-4;
                let t = std::time::Instant::now();
                std::hint::black_box(m.chance(&quiet, way));
                idle[w].push(ms(t));
            }
        }
        // As turn_wait.rs asks: the silence doubling after the words, from 300 ms; the utterance
        // whole, and past 8 s only its last 8 s.
        let mut grow = vec![vec![]; ways.len()];
        let mut slide = vec![vec![]; ways.len()];
        for round in 0..5 {
            for (w, &way) in ways.iter().enumerate() {
                let mut growing = a.clone();
                growing[round] += 1e-4;
                let mut long = clips.last().unwrap().pcm.clone();
                long.extend_from_slice(&growing);
                // The kept frames are the last call's: each sequence on its own.
                for last_8s in [false, true] {
                    let input = if last_8s { &mut long } else { &mut growing };
                    for k in 0..6 {
                        input.extend(std::iter::repeat_n(0.0, 4800 << k.min(3)));
                        let p = if last_8s { &input[input.len() - SAMPLES..] } else { &input[..] };
                        let t = std::time::Instant::now();
                        std::hint::black_box(m.chance(p, way));
                        let took = ms(t);
                        // The first call of a silence works out every frame; the rest reuse them.
                        if k > 0 {
                            if last_8s { slide[w].push(took) } else { grow[w].push(took) }
                        }
                    }
                }
            }
        }
        for (w, way) in ways.iter().enumerate() {
            line(&format!("{way:?} back to back"), back[w].clone());
            line(&format!("{way:?} after 1 s of quiet"), idle[w].clone());
            line(&format!("{way:?} silence doubling"), grow[w].clone());
            line(&format!("{way:?} last 8 s, doubling"), slide[w].clone());
        }
        let parts = |what: &str, f: &mut dyn FnMut()| {
            let t: Vec<f64> = (0..20)
                .map(|_| {
                    let t = std::time::Instant::now();
                    f();
                    ms(t)
                })
                .collect();
            line(what, t);
        };
        let mut b = a.clone();
        let mel = m.features(a);
        parts("features plain", &mut || drop(std::hint::black_box(m.features_plain(a))));
        parts("features new, none kept", &mut || {
            b[0] += 1e-4;
            drop(std::hint::black_box(m.features(&b)));
        });
        parts("features new, all kept", &mut || drop(std::hint::black_box(m.features(a))));
        parts("encoder + head plain", &mut || drop(std::hint::black_box(m.classify_plain(&mel))));
        parts("encoder new", &mut || drop(std::hint::black_box(m.encoder(&mel))));
        let x = m.encoder(&mel);
        parts("head", &mut || drop(std::hint::black_box(m.head(&x))));
        if card::adapter().is_some() {
            parts("encoder on the card", &mut || drop(std::hint::black_box(card::encode(&mel))));
        }
    }

    /// Whether a smaller file keeps every decision: the encoder's matrices from the half-precision
    /// file (projord-ai `export.py export ... --half`, named by PANORAM_TURN_HALF) stored each way,
    /// and the decisions on the test clips (PANORAM_TURN_CLIPS_BIN) against today's file's.
    #[test]
    #[ignore]
    fn smaller_storage() {
        use crate::neural::quant::{round_trip, Scheme};
        let half = Tensors::read(std::path::Path::new(&std::env::var("PANORAM_TURN_HALF").expect("set PANORAM_TURN_HALF"))).unwrap();
        let r = std::fs::read(std::env::var("PANORAM_TURN_CLIPS_BIN").expect("set PANORAM_TURN_CLIPS_BIN")).unwrap();
        let (clips, _) = read_clips(&r);
        let th = crate::ears::FINISHED_FROM;
        let today = model().unwrap();
        let base: Vec<f32> = clips.iter().map(|c| today.chance(&c.pcm, Way::Cpu)).collect();
        let right = |p: &[f32]| clips.iter().zip(p).filter(|(c, &p)| c.label.starts_with("finished") == (p >= th)).count();
        eprintln!("today's file ({} bytes): right {} of {}", FILE.len(), right(&base), clips.len());
        let encoder = |n: &str| n.starts_with("encoder.layers.") && n.ends_with(".weight") && (n.contains("_proj") || n.contains(".fc"));
        let matrix = |n: &str, shape: &[usize]| shape.len() == 2 && shape[1] % 32 == 0 && n.ends_with(".weight");
        for (kind, all) in [("half", false), ("q8_0", false), ("q8_0", true), ("q6_0", false), ("q5_1", false), ("q5_0", false), ("q4_1", false), ("q4_0", false)] {
            let mut t = Tensors::parse(&{
                let tmp = std::env::temp_dir().join("turn-end-half.bin");
                half.write(&tmp).unwrap();
                std::fs::read(&tmp).unwrap()
            })
            .unwrap();
            let mut bytes = 0usize;
            let names: Vec<(String, Vec<usize>, Vec<u16>)> = half.iter().map(|(n, (s, h))| (n.clone(), s.clone(), h.clone())).collect();
            for (n, shape, h) in names {
                let stored = kind != "half" && (encoder(&n) || (all && matrix(&n, &shape)));
                if stored {
                    let s = Scheme::parse(kind).unwrap();
                    bytes += h.len() * s.bits as usize / 8 + h.len() / 32 * if s.offset { 4 } else { 2 };
                    t.insert(n, shape, round_trip(&h, &s));
                } else {
                    bytes += h.len() * 2;
                }
            }
            let m = Model::from_tensors(&t).unwrap();
            let got: Vec<f32> = clips.iter().map(|c| m.chance(&c.pcm, Way::Cpu)).collect();
            let changed = got.iter().zip(&base).filter(|(a, b)| (**a >= th) != (**b >= th)).count();
            let worst = got.iter().zip(&base).fold(0f32, |w, (a, b)| w.max((a - b).abs()));
            eprintln!(
                "{kind}{}: about {:.2} MB, right {}, decisions unlike today's {changed}, largest change {worst:.4}",
                if all { " (every matrix)" } else { "" },
                bytes as f64 / 1e6,
                right(&got)
            );
        }
    }

    /// Panoram's decisions on Smart Turn's held-out test clips (projord-ai `training/turn_end/
    /// export.py clips`, 3,174 clips in Panoram's eight languages) at ears.rs's threshold, each
    /// way against the first version's and the original model's: `PANORAM_TURN_CLIPS_BIN=<clips.bin>
    /// cargo test --profile quick turn_end::tests::measure -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure() {
        let r = std::fs::read(std::env::var("PANORAM_TURN_CLIPS_BIN").expect("set PANORAM_TURN_CLIPS_BIN")).unwrap();
        let (clips, _) = read_clips(&r);
        let m = model().unwrap();
        let th = crate::ears::FINISHED_FROM;
        let first: Vec<f32> = clips.iter().map(|c| m.chance(&c.pcm, Way::Plain)).collect();
        let right = |p: &[f32]| clips.iter().zip(p).filter(|(c, &p)| c.label.starts_with("finished") == (p >= th)).count();
        let orig: Vec<f32> = clips.iter().map(|c| c.want).collect();
        eprintln!("{} clips; right at {th}: the original {}, first version {}", clips.len(), right(&orig), right(&first));
        for way in ways() {
            let got: Vec<f32> = clips.iter().map(|c| m.chance(&c.pcm, way)).collect();
            let changed = got.iter().zip(&first).filter(|(a, b)| (**a >= th) != (**b >= th)).count();
            let worst = got.iter().zip(&first).fold(0f32, |w, (a, b)| w.max((a - b).abs()));
            let from_orig = got.iter().zip(&orig).filter(|(a, b)| (**a >= th) != (**b >= th)).count();
            eprintln!("{way:?}: right {}, decisions unlike the first version's {changed} (largest change {worst:.5}), unlike the original's {from_orig}", right(&got));
            assert_eq!(changed, 0, "{way:?} changes {changed} decisions");
        }
    }

    /// Writes the clips the reference and the threshold are made from: Pano's voices saying
    /// sentences in full ("finished ...") and broken off mid-thought ("unfinished ..."), 16 kHz WAVs
    /// in the folder named by PANORAM_TURN_CLIPS. Needs Pano's voice downloaded.
    #[test]
    #[ignore]
    fn write_check_clips() {
        let out = std::path::PathBuf::from(std::env::var("PANORAM_TURN_CLIPS").expect("set PANORAM_TURN_CLIPS to a folder"));
        std::fs::create_dir_all(&out).unwrap();
        let model = crate::voice::model(&|s| eprintln!("{s}")).unwrap();
        for (tag, text) in CHECK_LINES {
            for v in crate::voices::VOICES {
                let spoken = model.say(v.id, text, 1.0).unwrap();
                let mut pcm = vec![0.0f32; 4800];
                pcm.extend(crate::ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize).iter().map(|s| s * 0.5));
                // The end of an utterance as ears.rs hands it over: a short silence after the words.
                pcm.extend(std::iter::repeat_n(0.0, 4800));
                let safe: String = text.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c } else { '_' }).collect();
                std::fs::write(out.join(format!("{tag} {safe} ({}).wav", v.name)), crate::wav::mono16(RATE as u32, &pcm)).unwrap();
            }
        }
    }

    const CHECK_LINES: &[(&str, &str)] = &[
        ("finished", "Can you open my email?"),
        ("finished", "Turn the volume down a little."),
        ("finished", "What's the weather like tomorrow?"),
        ("finished", "Play some music."),
        ("finished", "Remind me to call my mom at six."),
        ("finished", "That's all, thanks."),
        ("unfinished", "Can you open my email and, um"),
        ("unfinished", "I want to search for the"),
        ("unfinished", "What's the weather like in, uh"),
        ("unfinished", "Play some music by"),
        ("unfinished", "Remind me to call my mom at"),
        ("unfinished", "So the thing is, I was thinking that"),
    ];
}

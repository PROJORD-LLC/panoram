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

use crate::neural::cpu::product;
use crate::neural::speech::{sinusoids, Tensors};
use rayon::prelude::*;
use std::sync::OnceLock;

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
/// utterance so far (only its last 8 s are heard). None when the model can't run. A call took 40
/// to 80 ms on a 6-core Ryzen 5 7600X busy with other builds, nearly all of it the encoder
/// (turn_end::tests::speed), so it can be asked again as a silence grows.
pub fn finished_chance(samples: &[f32]) -> Option<f32> {
    let m = model()?;
    let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.chance(samples))).ok()?;
    p.is_finite().then_some(p.clamp(0.0, 1.0))
}

fn model() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| Model::read(FILE)).as_ref()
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
        let mut out = vec![0f32; rows * self.outs];
        product(&mut out, rows, self.outs, self.ins, x, (self.ins, 1), &self.w, (1, self.ins), 1.0);
        if let Some(b) = &self.b {
            for r in out.chunks_mut(self.outs) {
                r.iter_mut().zip(b).for_each(|(o, b)| *o += b);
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
    q: Lin,
    k: Lin,
    v: Lin,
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
}

impl Model {
    fn read(file: &[u8]) -> Option<Model> {
        let t = Tensors::parse(file).ok()?;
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
                Some(Layer {
                    norm1: norm(&format!("{p}.self_attn_layer_norm"), WIDTH)?,
                    q: lin(&format!("{p}.self_attn.q_proj"), true)?,
                    k: lin(&format!("{p}.self_attn.k_proj"), false)?,
                    v: lin(&format!("{p}.self_attn.v_proj"), true)?,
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
        };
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
            [&l.q, &l.k, &l.v, &l.o].iter().all(|x| x.outs == WIDTH && x.ins == WIDTH)
                && (l.fc1.outs, l.fc1.ins, l.fc2.outs, l.fc2.ins) == (WIDTH * 4, WIDTH, WIDTH, WIDTH * 4)
        });
        (sizes.iter().all(|&(o, i, wo, wi)| o == wo && i == wi) && layers_fit).then_some(m)
    }

    fn chance(&self, samples: &[f32]) -> f32 {
        let mel = self.features(samples);
        self.classify(&mel)
    }

    /// The log-mel the model hears ([MELS][FRAMES]), as Whisper's feature extractor makes it with
    /// zero-mean, unit-variance samples: the last 8 s, zeros before them to fill 8 s.
    fn features(&self, samples: &[f32]) -> Vec<f32> {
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

    /// The chance of a finished turn from the log-mel.
    fn classify(&self, mel: &[f32]) -> f32 {
        let (col, _) = columns(mel, MELS, FRAMES, |c, t| c * FRAMES + t, 1);
        let mut h = self.conv1.run(&col, FRAMES);
        gelu_all(&mut h);
        let (col, n) = columns(&h, WIDTH, FRAMES, |c, t| t * WIDTH + c, 2);
        let mut x = self.conv2.run(&col, n);
        gelu_all(&mut x);
        x.iter_mut().zip(&self.positions).for_each(|(v, p)| *v += p);
        for l in &self.layers {
            let xn = l.norm1.run(&x);
            let (q, k, v) = (l.q.run(&xn, n), l.k.run(&xn, n), l.v.run(&xn, n));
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
        let mel = r[at..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>();
        assert_eq!(mel.len(), MELS * KEPT);
        (clips, mel)
    }

    #[test]
    fn hears_as_the_original_does() {
        let (clips, mel) = reference();
        let got = model().expect("assets/turn-end.bin didn't read").features(&clips[0].pcm);
        let mut worst = 0.0f32;
        for b in 0..MELS {
            for f in 0..KEPT {
                worst = worst.max((got[b * FRAMES + FRAMES - KEPT + f] - mel[b * KEPT + f]).abs());
            }
        }
        eprintln!("largest difference in the features: {worst:.6}");
        assert!(worst < 1e-3, "features differ from the original's by {worst}");
    }

    #[test]
    fn matches_the_original() {
        let (clips, _) = reference();
        let mut worst = 0.0f32;
        for c in &clips {
            let got = finished_chance(&c.pcm).expect("the model didn't run");
            eprintln!("{:44} {got:.4} (the original {:.4})", c.label, c.want);
            worst = worst.max((got - c.want).abs());
            // The stored precision moves the chance by at most 0.02 (export.py compare).
            assert!((got - c.want).abs() < 0.03, "{}: {got:.4}, the original {:.4}", c.label, c.want);
        }
        eprintln!("largest difference from the original: {worst:.4}");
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
            let p = finished_chance(&c.pcm).unwrap();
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
        }
    }

    /// How long a call takes on this processor: `cargo test --profile quick turn_end::tests::speed
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn speed() {
        let (clips, _) = reference();
        let a = &clips[0].pcm;
        finished_chance(a);
        let mut times = vec![];
        for _ in 0..30 {
            let t = std::time::Instant::now();
            std::hint::black_box(finished_chance(a));
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let m = model().unwrap();
        let t = std::time::Instant::now();
        let mel = m.features(a);
        let tf = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        m.classify(&mel);
        eprintln!("features {tf:.1} ms, the rest {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        times.sort_by(f64::total_cmp);
        eprintln!("finished_chance: median {:.1} ms, fastest {:.1} ms, slowest {:.1} ms", times[15], times[0], times[29]);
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

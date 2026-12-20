//! Whisper on the processor, on Panoram's engine: the same model and the same steps as the
//! graphics-card version (`speech.rs`), for computers without a usable card and as the reference
//! the card's results are checked against when speech starts.

use super::cpu::product;
use super::speech::{from_half, sinusoids, Shape, Tensors};
use anyhow::{bail, Result};

struct Lin {
    w: Vec<f32>,
    b: Option<Vec<f32>>,
    outs: usize,
    ins: usize,
}

struct Attn {
    q: Lin,
    k: Lin,
    v: Lin,
    o: Lin,
}

struct Ln {
    w: Vec<f32>,
    b: Vec<f32>,
}

struct Block {
    ln1: Ln,
    attn: Attn,
    cross: Option<(Ln, Attn)>,
    ln2: Ln,
    fc1: Lin,
    fc2: Lin,
}

pub struct SpeechCpu {
    pub shape: Shape,
    tanh_gelu: bool,
    conv1: Lin,
    conv2: Lin,
    enc: Vec<Block>,
    enc_ln: Ln,
    dec: Vec<Block>,
    dec_ln: Ln,
    table: Vec<f32>,
    dec_pos: Vec<f32>,
    enc_pos: Vec<f32>,
    features: Vec<f32>,
    positions: usize,
    kcross: Vec<Vec<f32>>,
    vcross: Vec<Vec<f32>>,
    kself: Vec<Vec<f32>>,
    vself: Vec<Vec<f32>>,
}

fn f32s(t: &Tensors, name: &str) -> Result<Vec<f32>> {
    Ok(t.get(name)?.1.iter().map(|&h| from_half(h)).collect())
}

fn lin(t: &Tensors, name: &str, bias: bool) -> Result<Lin> {
    let (shape, _) = t.get(&format!("{name}.weight"))?;
    let (outs, ins) = (shape[0], shape[1..].iter().product());
    Ok(Lin {
        w: f32s(t, &format!("{name}.weight"))?,
        b: if bias { Some(f32s(t, &format!("{name}.bias"))?) } else { None },
        outs,
        ins,
    })
}

fn ln(t: &Tensors, name: &str) -> Result<Ln> {
    Ok(Ln { w: f32s(t, &format!("{name}.weight"))?, b: f32s(t, &format!("{name}.bias"))? })
}

fn attn(t: &Tensors, pre: &str) -> Result<Attn> {
    Ok(Attn {
        q: lin(t, &format!("{pre}.q_proj"), true)?,
        k: lin(t, &format!("{pre}.k_proj"), false)?,
        v: lin(t, &format!("{pre}.v_proj"), true)?,
        o: lin(t, &format!("{pre}.out_proj"), true)?,
    })
}

fn blocks(t: &Tensors, side: &str, n: usize, cross: bool) -> Result<Vec<Block>> {
    (0..n)
        .map(|i| {
            let pre = format!("model.{side}.layers.{i}");
            Ok(Block {
                ln1: ln(t, &format!("{pre}.self_attn_layer_norm"))?,
                attn: attn(t, &format!("{pre}.self_attn"))?,
                cross: if cross {
                    Some((ln(t, &format!("{pre}.encoder_attn_layer_norm"))?, attn(t, &format!("{pre}.encoder_attn"))?))
                } else {
                    None
                },
                ln2: ln(t, &format!("{pre}.final_layer_norm"))?,
                fc1: lin(t, &format!("{pre}.fc1"), true)?,
                fc2: lin(t, &format!("{pre}.fc2"), true)?,
            })
        })
        .collect()
}

/// erf to within 1.5e-7, the same formula as the card's.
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

impl SpeechCpu {
    pub fn new(t: &Tensors, shape: Shape, tanh_gelu: bool) -> Result<SpeechCpu> {
        let w = shape.width;
        Ok(SpeechCpu {
            tanh_gelu,
            conv1: lin(t, "model.encoder.conv1", true)?,
            conv2: lin(t, "model.encoder.conv2", true)?,
            enc: blocks(t, "encoder", shape.enc_layers, false)?,
            enc_ln: ln(t, "model.encoder.layer_norm")?,
            dec: blocks(t, "decoder", shape.dec_layers, true)?,
            dec_ln: ln(t, "model.decoder.layer_norm")?,
            table: f32s(t, "model.decoder.embed_tokens.weight")?,
            dec_pos: f32s(t, "model.decoder.embed_positions.weight")?,
            enc_pos: sinusoids(shape.audio_ctx, w),
            features: vec![],
            positions: 0,
            kcross: vec![],
            vcross: vec![],
            kself: vec![vec![0.0; shape.text_ctx * w]; shape.dec_layers],
            vself: vec![vec![0.0; shape.text_ctx * w]; shape.dec_layers],
            shape,
        })
    }

    fn gelu(&self, x: f32) -> f32 {
        if self.tanh_gelu {
            let u = (0.797_884_6 * (x + 0.044715 * x * x * x)).clamp(-15.0, 15.0);
            0.5 * x * (1.0 + u.tanh())
        } else {
            0.5 * x * (1.0 + erf(x * std::f32::consts::FRAC_1_SQRT_2))
        }
    }

    /// x (rows x l.ins) times the layer's weights, plus its bias.
    fn linear(&self, l: &Lin, x: &[f32], rows: usize) -> Vec<f32> {
        let mut out = vec![0f32; rows * l.outs];
        product(&mut out, rows, l.outs, l.ins, x, (l.ins, 1), &l.w, (1, l.ins), 1.0);
        if let Some(b) = &l.b {
            for r in out.chunks_mut(l.outs) {
                for (o, b) in r.iter_mut().zip(b) {
                    *o += b;
                }
            }
        }
        out
    }

    fn layer_norm(&self, l: &Ln, x: &[f32]) -> Vec<f32> {
        let n = self.shape.width;
        let mut out = vec![0f32; x.len()];
        for (row, o) in x.chunks(n).zip(out.chunks_mut(n)) {
            let mean = row.iter().sum::<f32>() / n as f32;
            let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n as f32;
            let inv = 1.0 / (var + 1e-5).sqrt();
            for i in 0..n {
                o[i] = (row[i] - mean) * inv * l.w[i] + l.b[i];
            }
        }
        out
    }

    /// Attention of `rows` queries over `keys` keys and values ([keys][width] each). With
    /// `causal`, query r sees keys up to `first + r`.
    fn attention(&self, q: &[f32], rows: usize, k: &[f32], v: &[f32], keys: usize, causal: Option<usize>) -> Vec<f32> {
        let w = self.shape.width;
        let heads = self.shape.heads;
        let d = w / heads;
        let mut out = vec![0f32; rows * w];
        let mut scores = vec![0f32; rows * keys];
        let mut head_out = vec![0f32; rows * d];
        for h in 0..heads {
            product(&mut scores, rows, keys, d, &q[h * d..], (w, 1), &k[h * d..], (1, w), 1.0 / (d as f32).sqrt());
            for (r, row) in scores.chunks_mut(keys).enumerate() {
                let last = causal.map_or(keys, |f| (f + r + 1).min(keys));
                let top = row[..last].iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let mut sum = 0.0;
                for s in row[..last].iter_mut() {
                    *s = (*s - top).exp();
                    sum += *s;
                }
                for s in row[..last].iter_mut() {
                    *s /= sum;
                }
                row[last..].fill(0.0);
            }
            product(&mut head_out, rows, d, keys, &scores, (keys, 1), &v[h * d..], (w, 1), 1.0);
            for r in 0..rows {
                out[r * w + h * d..r * w + h * d + d].copy_from_slice(&head_out[r * d..r * d + d]);
            }
        }
        out
    }

    /// The columns of a 1-D convolution with kernel 3 and padding 1 (like the card's `columns`).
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

    pub fn encode(&mut self, mel: &[f32], stride: usize, frames: usize) -> Result<()> {
        let sh = self.shape.clone();
        let w = sh.width;
        if frames > sh.audio_ctx * 2 || frames < 2 {
            bail!("{frames} audio frames");
        }
        let (col, _) = Self::columns(mel, sh.n_mels, frames, |c, t| c * stride + t, 1);
        let mut h1 = self.linear(&self.conv1, &col, frames);
        h1.iter_mut().for_each(|v| *v = self.gelu(*v));
        let (col, s) = Self::columns(&h1, w, frames, |c, t| t * w + c, 2);
        let mut x = self.linear(&self.conv2, &col, s);
        for (i, v) in x.iter_mut().enumerate() {
            *v = self.enc_pos[i] + self.gelu(*v);
        }
        for b in &self.enc {
            let xn = self.layer_norm(&b.ln1, &x);
            let q = self.linear(&b.attn.q, &xn, s);
            let k = self.linear(&b.attn.k, &xn, s);
            let v = self.linear(&b.attn.v, &xn, s);
            let wv = self.attention(&q, s, &k, &v, s, None);
            let o = self.linear(&b.attn.o, &wv, s);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
            let xn = self.layer_norm(&b.ln2, &x);
            let mut h = self.linear(&b.fc1, &xn, s);
            h.iter_mut().for_each(|v| *v = self.gelu(*v));
            let o = self.linear(&b.fc2, &h, s);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
        }
        self.features = self.layer_norm(&self.enc_ln, &x);
        self.positions = s;
        self.kcross = self.dec.iter().map(|b| self.linear(&b.cross.as_ref().unwrap().1.k, &self.features, s)).collect();
        self.vcross = self.dec.iter().map(|b| self.linear(&b.cross.as_ref().unwrap().1.v, &self.features, s)).collect();
        Ok(())
    }

    pub fn features(&self) -> Vec<f32> {
        self.features.clone()
    }

    /// Runs the decoder over `tokens[from..]` (earlier ones remembered) and returns the scores of
    /// the last `rows` positions.
    pub fn step(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Vec<f32>>> {
        let sh = self.shape.clone();
        let w = sh.width;
        let m = tokens.len() - from;
        if tokens.len() > sh.text_ctx || m == 0 || rows == 0 || rows > m {
            bail!("decoder step of {m} tokens at {from}");
        }
        let mut x = vec![0f32; m * w];
        for (r, &tok) in tokens[from..].iter().enumerate() {
            for c in 0..w {
                x[r * w + c] = self.table[tok as usize * w + c] + self.dec_pos[(from + r) * w + c];
            }
        }
        let keys = from + m;
        for i in 0..self.dec.len() {
            let b = &self.dec[i];
            let xn = self.layer_norm(&b.ln1, &x);
            let q = self.linear(&b.attn.q, &xn, m);
            let k = self.linear(&b.attn.k, &xn, m);
            let v = self.linear(&b.attn.v, &xn, m);
            self.kself[i][from * w..keys * w].copy_from_slice(&k);
            self.vself[i][from * w..keys * w].copy_from_slice(&v);
            let wv = self.attention(&q, m, &self.kself[i], &self.vself[i], keys, Some(from));
            let o = self.linear(&b.attn.o, &wv, m);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
            let (cl, ca) = b.cross.as_ref().unwrap();
            let xn = self.layer_norm(cl, &x);
            let q = self.linear(&ca.q, &xn, m);
            let wv = self.attention(&q, m, &self.kcross[i], &self.vcross[i], self.positions, None);
            let o = self.linear(&ca.o, &wv, m);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
            let xn = self.layer_norm(&b.ln2, &x);
            let mut h = self.linear(&b.fc1, &xn, m);
            h.iter_mut().for_each(|v| *v = self.gelu(*v));
            let o = self.linear(&b.fc2, &h, m);
            x.iter_mut().zip(&o).for_each(|(a, b)| *a += b);
        }
        let xn = self.layer_norm(&self.dec_ln, &x[(m - rows) * w..]);
        let mut logits = vec![0f32; rows * sh.vocab];
        product(&mut logits, rows, sh.vocab, w, &xn, (w, 1), &self.table, (1, w), 1.0);
        Ok(logits.chunks(sh.vocab).map(|c| c.to_vec()).collect())
    }
}

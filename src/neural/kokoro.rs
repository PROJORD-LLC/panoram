//! Pano's voice: Kokoro-82M (hexgrad, Apache 2.0) on Panoram's own engine, on the processor.
//!
//! The same network as the original (StyleTTS 2 with an ISTFTNet decoder), step for step:
//! phoneme ids → ALBERT → prosody (lengths, pitch, loudness) → text encoder → decoder →
//! generator → inverse STFT, 24 kHz. Checked against PyTorch stage by stage
//! (`kokoro_matches_pytorch`). Activations are stored channels first ([C][T]), as PyTorch's.
//!
//! The weights are the original's with weight norm folded in, stored as 32- or 16-bit floats in
//! a safetensors file; the arithmetic is always 32-bit.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::path::Path;

/// Samples a second.
pub const RATE: u32 = 24_000;
/// Samples for each frame the durations count in.
pub const FRAME: usize = 600;
/// Most phonemes in one pass, the two ends included.
pub const MAX_IDS: usize = 512;

// ---------------------------------------------------------------------------------------------
// Weights

pub struct Weights {
    map: HashMap<String, (Vec<usize>, Vec<f32>)>,
}

impl Weights {
    pub fn read(path: &Path) -> Result<Weights> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        Weights::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Weights> {
        if bytes.len() < 8 {
            bail!("not a safetensors file");
        }
        let n = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        let header: serde_json::Value = serde_json::from_slice(bytes.get(8..8 + n).ok_or_else(|| anyhow!("short file"))?)?;
        let data = &bytes[8 + n..];
        let quant = super::quant::kind_of(&header)?;
        let mut map = HashMap::new();
        let mut packed: Vec<(String, Vec<usize>, Vec<u8>)> = vec![];
        for (name, t) in header.as_object().ok_or_else(|| anyhow!("bad header"))? {
            if name == "__metadata__" {
                continue;
            }
            let shape: Vec<usize> = t["shape"].as_array().ok_or_else(|| anyhow!("{name}: no shape"))?.iter().map(|d| d.as_u64().unwrap_or(0) as usize).collect();
            let off = t["data_offsets"].as_array().ok_or_else(|| anyhow!("{name}: no offsets"))?;
            let (a, b) = (off[0].as_u64().unwrap_or(0) as usize, off[1].as_u64().unwrap_or(0) as usize);
            let raw = data.get(a..b).ok_or_else(|| anyhow!("{name}: past the end"))?;
            let v: Vec<f32> = match t["dtype"].as_str() {
                Some("F32") => raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
                Some("F16") => raw.chunks_exact(2).map(|c| super::speech::from_half(u16::from_le_bytes([c[0], c[1]]))).collect(),
                Some("I64") => raw.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap()) as f32).collect(),
                Some("U8") if quant.is_some() => {
                    packed.push((name.clone(), shape, raw.to_vec()));
                    continue;
                }
                other => bail!("{name}: unsupported type {other:?}"),
            };
            if v.len() != shape.iter().product::<usize>() {
                bail!("{name}: size doesn't match its shape");
            }
            map.insert(name.clone(), (shape, v));
        }
        if let Some(s) = quant {
            Weights::expand(&header, &s, packed, &mut map)?;
        }
        Ok(Weights { map })
    }

    /// Matrices stored as whole numbers in blocks (neural/quant.rs, written by [`write_quant`]),
    /// turned back into halves and then 32-bit floats: each row padded with zeros to whole
    /// blocks, the shape it had kept in the file's metadata.
    fn expand(header: &serde_json::Value, s: &super::quant::Scheme, packed: Vec<(String, Vec<usize>, Vec<u8>)>, map: &mut HashMap<String, (Vec<usize>, Vec<f32>)>) -> Result<()> {
        use rayon::prelude::*;
        let shapes: HashMap<String, Vec<usize>> = match header["__metadata__"].get(SHAPES).and_then(|v| v.as_str()) {
            Some(j) => serde_json::from_str(j)?,
            None => bail!("stored matrices without their shapes"),
        };
        let mut jobs = vec![];
        for (name, stored, raw) in packed {
            let shape = shapes.get(&name).ok_or_else(|| anyhow!("{name}: no shape"))?.clone();
            let (rows, padded) = (stored[0], stored.get(1).copied().unwrap_or(0) * 8 / s.bits as usize);
            let halves = |suffix: &str, map: &mut HashMap<String, (Vec<usize>, Vec<f32>)>| -> Result<Vec<u16>> {
                let v = map.remove(&format!("{name}.{suffix}")).ok_or_else(|| anyhow!("{name}: no {suffix}"))?.1;
                Ok(v.into_iter().map(super::quant::round_half).collect())
            };
            let scales = halves("scale", map)?;
            let lows = if s.offset { Some(halves("low", map)?) } else { None };
            jobs.push((name, shape, rows, padded, raw, scales, lows));
        }
        let done: Vec<(String, (Vec<usize>, Vec<f32>))> = jobs
            .into_par_iter()
            .map(|(name, shape, rows, padded, raw, scales, lows)| {
                let h = super::quant::expand(s, &raw, &scales, lows.as_deref(), rows * padded)?;
                let cols = shape.iter().product::<usize>() / rows.max(1);
                if shape.first() != Some(&rows) || cols > padded {
                    bail!("{name}: stored matrix doesn't match its shape");
                }
                let v = h.chunks_exact(padded).flat_map(|r| r[..cols].iter().map(|&x| super::speech::from_half(x))).collect();
                Ok((name, (shape, v)))
            })
            .collect::<Result<_>>()?;
        map.extend(done);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Result<&(Vec<usize>, Vec<f32>)> {
        self.map.get(name).ok_or_else(|| anyhow!("the voice model has no {name}"))
    }

    fn has(&self, name: &str) -> bool {
        self.map.contains_key(name)
    }

    fn take(&mut self, name: &str) -> Result<(Vec<usize>, Vec<f32>)> {
        self.map.remove(name).ok_or_else(|| anyhow!("the voice model has no {name}"))
    }

    fn vec(&mut self, name: &str) -> Result<Vec<f32>> {
        Ok(self.take(name)?.1)
    }
}

/// The metadata entry that keeps each stored matrix's own shape (a JSON object as a string, as
/// safetensors metadata values are strings).
const SHAPES: &str = "panoram_shapes";

/// Writes the voice model's half-precision weights (`src`) as a smaller file: every weight matrix
/// (two or more dimensions, two or more rows, each at least a block long) is stored as whole numbers in blocks
/// with `kind` (neural/quant.rs, "q8_0" for 8 bits), each row padded with zeros to whole blocks;
/// the rest stay as they are. [`Weights::read`] turns them back as it reads. For the listening
/// test (voices.rs `eight_bit_ab`); Panoram downloads and reads `voices::FILES`.
#[cfg(test)]
pub fn write_quant(src: &Path, dst: &Path, kind: &str) -> Result<()> {
    use super::quant::{store, Scheme, BLOCK};
    let s = Scheme::parse(kind)?;
    let bytes = std::fs::read(src).with_context(|| format!("read {}", src.display()))?;
    let n = u64::from_le_bytes(bytes[..8].try_into()?) as usize;
    let header: serde_json::Value = serde_json::from_slice(&bytes[8..8 + n])?;
    let data = &bytes[8 + n..];
    let mut names: Vec<&String> = header.as_object().ok_or_else(|| anyhow!("bad header"))?.keys().filter(|k| *k != "__metadata__").collect();
    names.sort();
    let mut parts: Vec<(String, String, Vec<usize>, Vec<u8>)> = vec![];
    let mut shapes = serde_json::Map::new();
    for name in names {
        let t = &header[name];
        let shape: Vec<usize> = serde_json::from_value(t["shape"].clone())?;
        let dtype = t["dtype"].as_str().unwrap_or_default().to_string();
        let off: Vec<usize> = serde_json::from_value(t["data_offsets"].clone())?;
        let raw = &data[off[0]..off[1]];
        let rows = shape.first().copied().unwrap_or(1);
        let cols = shape.iter().product::<usize>() / rows.max(1);
        // Snake's alphas ([1, C, 1], divided by) and the one-row projections stay: a value
        // rounded to zero there turns the sound into NaN.
        if shape.len() < 2 || rows < 2 || cols < BLOCK || !name.contains("weight") || dtype != "F16" {
            parts.push((name.clone(), dtype, shape, raw.to_vec()));
            continue;
        }
        let padded = cols.div_ceil(BLOCK) * BLOCK;
        let mut h = vec![0u16; rows * padded];
        for (r, row) in raw.chunks_exact(cols * 2).enumerate() {
            for (i, c) in row.chunks_exact(2).enumerate() {
                h[r * padded + i] = u16::from_le_bytes([c[0], c[1]]);
            }
        }
        let (packed, scales, lows) = store(&h, &s);
        parts.push((name.clone(), "U8".into(), vec![rows, padded * s.bits as usize / 8], packed));
        parts.push((format!("{name}.scale"), "F16".into(), vec![rows, padded / BLOCK], scales));
        if s.offset {
            parts.push((format!("{name}.low"), "F16".into(), vec![rows, padded / BLOCK], lows));
        }
        shapes.insert(name.clone(), serde_json::json!(shape));
    }
    let mut out_header = serde_json::Map::new();
    out_header.insert("__metadata__".into(), serde_json::json!({ "panoram_quant": kind, SHAPES: serde_json::Value::Object(shapes).to_string() }));
    let mut at = 0usize;
    for (name, dtype, shape, b) in &parts {
        out_header.insert(name.clone(), serde_json::json!({"dtype": dtype, "shape": shape, "data_offsets": [at, at + b.len()]}));
        at += b.len();
    }
    let mut head = serde_json::to_vec(&serde_json::Value::Object(out_header))?;
    while head.len() % 8 != 0 {
        head.push(b' ');
    }
    let mut out = Vec::with_capacity(8 + head.len() + at);
    out.extend_from_slice(&(head.len() as u64).to_le_bytes());
    out.extend_from_slice(&head);
    for (_, _, _, b) in &parts {
        out.extend_from_slice(b);
    }
    let tmp = dst.with_extension("part");
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, dst)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Arithmetic

/// out (m×n, through row and column strides) = or += lhs (m×k) · rhs (k×n), each read through
/// its (row, column) strides.
#[allow(clippy::too_many_arguments)]
fn mm(out: &mut [f32], (ds, dc): (usize, usize), m: usize, n: usize, k: usize, lhs: &[f32], ls: (usize, usize), rhs: &[f32], rs: (usize, usize), acc: bool) {
    if m == 0 || n == 0 {
        return;
    }
    assert!((m - 1) * ds + (n - 1) * dc < out.len());
    assert!(k == 0 || (m - 1) * ls.0 + (k - 1) * ls.1 < lhs.len());
    assert!(k == 0 || (k - 1) * rs.0 + (n - 1) * rs.1 < rhs.len());
    let par = if m * n * k < 48 * 48 * 48 { gemm::Parallelism::None } else { gemm::Parallelism::Rayon(0) };
    // Safety: the asserts above keep every index gemm reads or writes inside the slices.
    unsafe {
        gemm::gemm(
            m, n, k,
            out.as_mut_ptr(), dc as isize, ds as isize, acc,
            lhs.as_ptr(), ls.1 as isize, ls.0 as isize,
            rhs.as_ptr(), rs.1 as isize, rs.0 as isize,
            if acc { 1.0 } else { 0.0 }, 1.0, false, false, false,
            par,
        );
    }
}

/// out (m×n) = lhs (m×k, rows contiguous) · rhs (k×n, rows contiguous), on this thread.
fn mm_serial(out: &mut [f32], n_stride: usize, m: usize, n: usize, k: usize, lhs: &[f32], rhs: &[f32]) {
    assert!(out.len() >= (m - 1) * n_stride + n && lhs.len() >= m * k && rhs.len() >= k * n);
    // Safety: the assert keeps every index gemm reads or writes inside the slices.
    unsafe {
        gemm::gemm(
            m, n, k,
            out.as_mut_ptr(), 1, n_stride as isize, false,
            lhs.as_ptr(), 1, k as isize,
            rhs.as_ptr(), 1, n as isize,
            0.0, 1.0, false, false, false,
            gemm::Parallelism::None,
        );
    }
}

/// sin, to within about 1e-6 for |x| up to 2·10⁴, written so the compiler can run it over many
/// values at once (the standard one can't be).
#[inline(always)]
pub fn sin(x: f32) -> f32 {
    const INV_PI: f32 = std::f32::consts::FRAC_1_PI;
    // π in parts, each exact in f32 with room to spare (Cody and Waite).
    const P1: f32 = 3.140625;
    const P2: f32 = 9.670257568359375e-4;
    const P3: f32 = 6.2771141529083251953e-7;
    const P4: f32 = 1.2154201256553420762e-10;
    let k = (x * INV_PI).round();
    let r = (((x - k * P1) - k * P2) - k * P3) - k * P4;
    let r2 = r * r;
    let p = r + r * r2 * (-1.666_666_6e-1 + r2 * (8.333_331e-3 + r2 * (-1.984_087_4e-4 + r2 * (2.752_6e-6 + r2 * -2.386_8e-8))));
    if (k as i32) & 1 != 0 {
        -p
    } else {
        p
    }
}

fn leaky(x: &mut [f32], slope: f32) {
    for v in x {
        if *v < 0.0 {
            *v *= slope;
        }
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Dot product in eight lanes, so it runs vectorized.
#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut s = [0f32; 8];
    let (ac, bc) = (a.chunks_exact(8), b.chunks_exact(8));
    let (ar, br) = (ac.remainder(), bc.remainder());
    for (x, y) in ac.zip(bc) {
        for i in 0..8 {
            s[i] += x[i] * y[i];
        }
    }
    let mut t = (s[0] + s[4]) + (s[1] + s[5]) + ((s[2] + s[6]) + (s[3] + s[7]));
    for (x, y) in ar.iter().zip(br) {
        t += x * y;
    }
    t
}

/// Times each part when PANORAM_KOKORO_PROFILE is set.
struct Clock(Option<std::time::Instant>);

impl Clock {
    fn new() -> Clock {
        let on = std::env::var_os("PANORAM_KOKORO_PROFILE").is_some();
        Clock(on.then(std::time::Instant::now))
    }

    fn lap(&mut self, what: &str) {
        if let Some(t) = &mut self.0 {
            eprintln!("  {what:16} {:7.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            *t = std::time::Instant::now();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Layers

struct Linear {
    w: Vec<f32>,
    b: Option<Vec<f32>>,
    outs: usize,
    ins: usize,
}

impl Linear {
    fn load(w: &mut Weights, name: &str) -> Result<Linear> {
        let (shape, wv) = w.take(&format!("{name}.weight"))?;
        let b = w.take(&format!("{name}.bias")).ok().map(|t| t.1);
        Ok(Linear { w: wv, b, outs: shape[0], ins: shape[1..].iter().product() })
    }

    /// x is T rows of `ins`; the result T rows of `outs`.
    fn rows(&self, x: &[f32], t: usize) -> Vec<f32> {
        let mut out = vec![0f32; t * self.outs];
        mm(&mut out, (self.outs, 1), t, self.outs, self.ins, x, (self.ins, 1), &self.w, (1, self.ins), false);
        if let Some(b) = &self.b {
            for r in out.chunks_exact_mut(self.outs) {
                r.iter_mut().zip(b).for_each(|(o, b)| *o += b);
            }
        }
        out
    }

    /// One vector.
    fn one(&self, x: &[f32]) -> Vec<f32> {
        (0..self.outs).map(|o| dot(&self.w[o * self.ins..(o + 1) * self.ins], x) + self.b.as_ref().map_or(0.0, |b| b[o])).collect()
    }
}

/// A 1-D convolution: weights [out][in][k].
struct Conv {
    w: Vec<f32>,
    b: Option<Vec<f32>>,
    cin: usize,
    cout: usize,
    k: usize,
    stride: usize,
    pad: usize,
    dil: usize,
}

impl Conv {
    fn load(w: &mut Weights, name: &str, stride: usize, pad: usize, dil: usize) -> Result<Conv> {
        let (shape, wv) = w.take(&format!("{name}.weight"))?;
        let b = w.take(&format!("{name}.bias")).ok().map(|t| t.1);
        Ok(Conv { w: wv, b, cout: shape[0], cin: shape[1], k: shape[2], stride, pad, dil })
    }

    fn out_len(&self, t: usize) -> usize {
        (t + 2 * self.pad - self.dil * (self.k - 1) - 1) / self.stride + 1
    }

    /// x is [cin][t]; the result [cout][out_len].
    fn run(&self, x: &[f32], t: usize) -> Vec<f32> {
        debug_assert_eq!(x.len(), self.cin * t);
        let to = self.out_len(t);
        let mut out = vec![0f32; self.cout * to];
        let ck = self.cin * self.k;
        if self.k == 1 && self.pad == 0 && self.stride == 1 {
            mm(&mut out, (to, 1), self.cout, to, self.cin, &self.w, (ck, 1), x, (t, 1), false);
        } else {
            // In blocks of output steps, each a single product over every input channel and tap
            // (its columns gathered first): the block stays in the processor's cache, and blocks
            // run in parallel.
            let block = (CONV_BLOCK.with(|b| *b) / ck).clamp(32, 4096).min(to);
            let blocks: Vec<(usize, Vec<f32>)> = {
                use rayon::prelude::*;
                (0..to.div_ceil(block))
                    .into_par_iter()
                    .map(|bi| {
                        let (b0, b1) = (bi * block, ((bi + 1) * block).min(to));
                        let nb = b1 - b0;
                        let mut cols = vec![0f32; ck * nb];
                        for c in 0..self.cin {
                            let xr = &x[c * t..(c + 1) * t];
                            for j in 0..self.k {
                                let row = &mut cols[(c * self.k + j) * nb..(c * self.k + j + 1) * nb];
                                // Output o reads input o·stride + j·dil − pad; outside is zero.
                                let off = (j * self.dil) as isize - self.pad as isize;
                                let at = |o: usize| (b0 + o) as isize * self.stride as isize + off;
                                let first = (0..nb).find(|&o| at(o) >= 0).unwrap_or(nb);
                                let last = (first..nb).rev().find(|&o| (at(o) as usize) < t).map_or(first, |o| o + 1);
                                if last <= first {
                                    continue;
                                }
                                if self.stride == 1 {
                                    let a = at(first) as usize;
                                    row[first..last].copy_from_slice(&xr[a..a + last - first]);
                                } else {
                                    for o in first..last {
                                        row[o] = xr[at(o) as usize];
                                    }
                                }
                            }
                        }
                        let mut y = vec![0f32; self.cout * nb];
                        mm_serial(&mut y, nb, self.cout, nb, ck, &self.w, &cols);
                        (b0, y)
                    })
                    .collect()
            };
            for (b0, y) in blocks {
                let nb = y.len() / self.cout;
                for co in 0..self.cout {
                    out[co * to + b0..co * to + b0 + nb].copy_from_slice(&y[co * nb..(co + 1) * nb]);
                }
            }
        }
        if let Some(b) = &self.b {
            for (row, b) in out.chunks_exact_mut(to).zip(b) {
                row.iter_mut().for_each(|o| *o += b);
            }
        }
        out
    }
}

thread_local! {
    /// Floats in each block's gathered columns.
    static CONV_BLOCK: usize = std::env::var("PANORAM_KOKORO_BLOCK").ok().and_then(|v| v.parse().ok()).unwrap_or(131_072);
}

/// A transposed 1-D convolution: weights [in][out][k].
struct ConvT {
    w: Vec<f32>,
    b: Vec<f32>,
    cin: usize,
    cout: usize,
    k: usize,
    stride: usize,
    pad: usize,
}

impl ConvT {
    fn load(w: &mut Weights, name: &str, stride: usize, pad: usize) -> Result<ConvT> {
        let (shape, wv) = w.take(&format!("{name}.weight"))?;
        let b = w.vec(&format!("{name}.bias"))?;
        Ok(ConvT { w: wv, b, cin: shape[0], cout: shape[1], k: shape[2], stride, pad })
    }

    fn out_len(&self, t: usize) -> usize {
        (t - 1) * self.stride + self.k - 2 * self.pad
    }

    fn run(&self, x: &[f32], t: usize) -> Vec<f32> {
        let to = self.out_len(t);
        let mut out = vec![0f32; self.cout * to];
        for (row, b) in out.chunks_exact_mut(to).zip(&self.b) {
            row.iter_mut().for_each(|o| *o = *b);
        }
        let (u, ck) = (self.stride, self.cout * self.k);
        for j in 0..self.k {
            // Input step s lands on output s·u + j − pad, kept where that's inside the output.
            let first = if j >= self.pad { 0 } else { (self.pad - j).div_ceil(u) };
            let last = t.min((to + self.pad - j).div_ceil(u));
            if last <= first {
                continue;
            }
            let o0 = first * u + j - self.pad;
            mm(&mut out[o0..], (to, u), self.cout, last - first, self.cin, &self.w[j..], (self.k, ck), &x[first..], (t, 1), true);
        }
        out
    }
}

/// Depthwise transposed convolution, kernel 3, stride 2, padding 1, output padding 1: doubles
/// the length.
struct Pool {
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Pool {
    fn run(&self, x: &[f32], c: usize, t: usize) -> Vec<f32> {
        let to = 2 * t;
        let mut out = vec![0f32; c * to];
        for ch in 0..c {
            let (w, xs, o) = (&self.w[ch * 3..ch * 3 + 3], &x[ch * t..(ch + 1) * t], &mut out[ch * to..(ch + 1) * to]);
            o.iter_mut().for_each(|v| *v = self.b[ch]);
            // Input s lands on outputs 2s − 1, 2s and 2s + 1.
            for (s, &xv) in xs.iter().enumerate() {
                if s > 0 {
                    o[2 * s - 1] += w[0] * xv;
                }
                o[2 * s] += w[1] * xv;
                o[2 * s + 1] += w[2] * xv;
            }
        }
        out
    }
}

/// A bidirectional LSTM (PyTorch's gate order: input, forget, cell, output).
struct Lstm {
    dirs: [(Vec<f32>, Vec<f32>, Vec<f32>); 2],
    ins: usize,
    h: usize,
}

impl Lstm {
    fn load(w: &mut Weights, name: &str) -> Result<Lstm> {
        let mut dir = |suffix: &str| -> Result<(Vec<f32>, Vec<f32>, Vec<f32>)> {
            let wih = w.vec(&format!("{name}.weight_ih_l0{suffix}"))?;
            let whh = w.vec(&format!("{name}.weight_hh_l0{suffix}"))?;
            let bih = w.vec(&format!("{name}.bias_ih_l0{suffix}"))?;
            let bhh = w.vec(&format!("{name}.bias_hh_l0{suffix}"))?;
            Ok((wih, whh, bih.iter().zip(&bhh).map(|(a, b)| a + b).collect()))
        };
        let f = dir("")?;
        let r = dir("_reverse")?;
        let h = f.2.len() / 4;
        let ins = f.0.len() / (4 * h);
        Ok(Lstm { dirs: [f, r], ins, h })
    }

    /// x is [ins][t]; the result [2h][t] (forward, then backward).
    fn run(&self, x: &[f32], t: usize) -> Vec<f32> {
        let (h, g) = (self.h, 4 * self.h);
        let one = |d: usize| -> Vec<f32> {
            let (wih, whh, b) = &self.dirs[d];
            // Every step's input part at once: pre[t][g].
            let mut pre = vec![0f32; t * g];
            mm(&mut pre, (g, 1), t, g, self.ins, x, (1, t), wih, (1, self.ins), false);
            let mut hs = vec![0f32; h * t];
            let (mut hv, mut cv) = (vec![0f32; h], vec![0f32; h]);
            let mut gates = vec![0f32; g];
            for step in 0..t {
                let tt = if d == 0 { step } else { t - 1 - step };
                let p = &pre[tt * g..(tt + 1) * g];
                for (r, gv) in gates.iter_mut().enumerate() {
                    *gv = p[r] + b[r] + dot(&whh[r * h..(r + 1) * h], &hv);
                }
                for j in 0..h {
                    let i = sigmoid(gates[j]);
                    let f = sigmoid(gates[h + j]);
                    let c = gates[2 * h + j].tanh();
                    let o = sigmoid(gates[3 * h + j]);
                    cv[j] = f * cv[j] + i * c;
                    hv[j] = o * cv[j].tanh();
                    hs[j * t + tt] = hv[j];
                }
            }
            hs
        };
        let (a, b) = rayon::join(|| one(0), || one(1));
        let mut out = a;
        out.extend_from_slice(&b);
        out
    }
}

/// Normalizes each channel over time, then scales by the style: (1 + γ)·norm(x) + β.
struct AdaIn {
    nw: Vec<f32>,
    nb: Vec<f32>,
    fc: Linear,
}

impl AdaIn {
    fn load(w: &mut Weights, name: &str) -> Result<AdaIn> {
        Ok(AdaIn { nw: w.vec(&format!("{name}.norm.weight"))?, nb: w.vec(&format!("{name}.norm.bias"))?, fc: Linear::load(w, &format!("{name}.fc"))? })
    }

    fn run(&self, x: &mut [f32], t: usize, s: &[f32]) {
        let h = self.fc.one(s);
        let c = self.nw.len();
        for (ch, row) in x.chunks_exact_mut(t).enumerate() {
            let (g, be) = (h[ch], h[c + ch]);
            let mean = row.iter().map(|&v| v as f64).sum::<f64>() / t as f64;
            let var = row.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / t as f64;
            let inv = (1.0 / (var + 1e-5).sqrt()) as f32;
            let (m, a, b) = (mean as f32, (1.0 + g) * self.nw[ch] * inv, (1.0 + g) * self.nb[ch] + be);
            row.iter_mut().for_each(|v| *v = (*v - m) * a + b);
        }
    }
}

/// Normalizes across channels at each step ([C][T] layout), then scales channel c by scale(c).
fn channel_norm(x: &mut [f32], c: usize, t: usize, eps: f32, scale: &dyn Fn(usize) -> (f32, f32)) {
    let mut mean = vec![0f64; t];
    let mut var = vec![0f64; t];
    for ch in 0..c {
        for (m, &v) in mean.iter_mut().zip(&x[ch * t..(ch + 1) * t]) {
            *m += v as f64;
        }
    }
    mean.iter_mut().for_each(|m| *m /= c as f64);
    for ch in 0..c {
        for ((s, &v), m) in var.iter_mut().zip(&x[ch * t..(ch + 1) * t]).zip(&mean) {
            *s += (v as f64 - m).powi(2);
        }
    }
    let inv: Vec<f32> = var.iter().map(|v| (1.0 / (v / c as f64 + eps as f64).sqrt()) as f32).collect();
    for ch in 0..c {
        let (g, b) = scale(ch);
        for ((v, m), i) in x[ch * t..(ch + 1) * t].iter_mut().zip(&mean).zip(&inv) {
            *v = (*v - *m as f32) * i * g + b;
        }
    }
}

/// Layer norm of each row.
fn row_norm(x: &mut [f32], width: usize, w: &[f32], b: &[f32], eps: f32) {
    for row in x.chunks_exact_mut(width) {
        let mean = row.iter().map(|&v| v as f64).sum::<f64>() / width as f64;
        let var = row.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / width as f64;
        let inv = (1.0 / (var + eps as f64).sqrt()) as f32;
        let m = mean as f32;
        for (i, v) in row.iter_mut().enumerate() {
            *v = (*v - m) * inv * w[i] + b[i];
        }
    }
}

/// StyleTTS's residual block with style (AdainResBlk1d).
struct ResBlk {
    norm1: AdaIn,
    conv1: Conv,
    norm2: AdaIn,
    conv2: Conv,
    pool: Option<Pool>,
    sc: Option<Conv>,
    cin: usize,
}

impl ResBlk {
    fn load(w: &mut Weights, name: &str, upsample: bool) -> Result<ResBlk> {
        let conv1 = Conv::load(w, &format!("{name}.conv1"), 1, 1, 1)?;
        let cin = conv1.cin;
        let pool = if upsample { Some(Pool { w: w.vec(&format!("{name}.pool.weight"))?, b: w.vec(&format!("{name}.pool.bias"))? }) } else { None };
        let sc = if w.has(&format!("{name}.conv1x1.weight")) { Some(Conv::load(w, &format!("{name}.conv1x1"), 1, 0, 1)?) } else { None };
        Ok(ResBlk {
            norm1: AdaIn::load(w, &format!("{name}.norm1"))?,
            conv1,
            norm2: AdaIn::load(w, &format!("{name}.norm2"))?,
            conv2: Conv::load(w, &format!("{name}.conv2"), 1, 1, 1)?,
            pool,
            sc,
            cin,
        })
    }

    /// Returns the output and its length.
    fn run(&self, x: &[f32], t: usize, s: &[f32]) -> (Vec<f32>, usize) {
        let mut r = x.to_vec();
        self.norm1.run(&mut r, t, s);
        leaky(&mut r, 0.2);
        let (r, t2) = match &self.pool {
            Some(p) => (p.run(&r, self.cin, t), 2 * t),
            None => (r, t),
        };
        let mut r = self.conv1.run(&r, t2);
        self.norm2.run(&mut r, t2, s);
        leaky(&mut r, 0.2);
        let mut r = self.conv2.run(&r, t2);
        // The shortcut: nearest-neighbour doubling, then a 1×1 convolution if the width changes.
        let up;
        let short: &[f32] = if self.pool.is_some() {
            up = x.iter().flat_map(|&v| [v, v]).collect::<Vec<f32>>();
            &up
        } else {
            x
        };
        let sc;
        let short = match &self.sc {
            Some(c) => {
                sc = c.run(short, t2);
                &sc[..]
            }
            None => short,
        };
        let k = std::f32::consts::FRAC_1_SQRT_2;
        r.iter_mut().zip(short).for_each(|(o, s)| *o = (*o + s) * k);
        (r, t2)
    }
}

/// ISTFTNet's residual block with Snake activations (AdaINResBlock1).
struct SnakeBlk {
    convs1: Vec<Conv>,
    convs2: Vec<Conv>,
    adain1: Vec<AdaIn>,
    adain2: Vec<AdaIn>,
    alpha1: Vec<Vec<f32>>,
    alpha2: Vec<Vec<f32>>,
}

/// x + sin²(αx)/α, per channel.
fn snake(x: &mut [f32], t: usize, alpha: &[f32]) {
    for (row, &a) in x.chunks_exact_mut(t).zip(alpha) {
        let inv = 1.0 / a;
        for v in row.iter_mut() {
            let s = sin(a * *v);
            *v += inv * (s * s);
        }
    }
}

impl SnakeBlk {
    fn load(w: &mut Weights, name: &str, k: usize) -> Result<SnakeBlk> {
        let mut b = SnakeBlk { convs1: vec![], convs2: vec![], adain1: vec![], adain2: vec![], alpha1: vec![], alpha2: vec![] };
        for (i, d) in [1, 3, 5].into_iter().enumerate() {
            b.convs1.push(Conv::load(w, &format!("{name}.convs1.{i}"), 1, (k * d - d) / 2, d)?);
            b.convs2.push(Conv::load(w, &format!("{name}.convs2.{i}"), 1, (k - 1) / 2, 1)?);
            b.adain1.push(AdaIn::load(w, &format!("{name}.adain1.{i}"))?);
            b.adain2.push(AdaIn::load(w, &format!("{name}.adain2.{i}"))?);
            b.alpha1.push(w.vec(&format!("{name}.alpha1.{i}"))?);
            b.alpha2.push(w.vec(&format!("{name}.alpha2.{i}"))?);
        }
        Ok(b)
    }

    fn run(&self, x: &[f32], t: usize, s: &[f32]) -> Vec<f32> {
        let mut x = x.to_vec();
        for i in 0..3 {
            let mut xt = x.clone();
            self.adain1[i].run(&mut xt, t, s);
            snake(&mut xt, t, &self.alpha1[i]);
            let mut xt = self.convs1[i].run(&xt, t);
            self.adain2[i].run(&mut xt, t, s);
            snake(&mut xt, t, &self.alpha2[i]);
            let xt = self.convs2[i].run(&xt, t);
            x.iter_mut().zip(&xt).for_each(|(a, b)| *a += b);
        }
        x
    }
}

// ---------------------------------------------------------------------------------------------
// The model

struct Albert {
    word: Vec<f32>,
    pos: Vec<f32>,
    typ: Vec<f32>,
    ln: (Vec<f32>, Vec<f32>),
    map_in: Linear,
    q: Linear,
    k: Linear,
    v: Linear,
    dense: Linear,
    attn_ln: (Vec<f32>, Vec<f32>),
    ffn: Linear,
    ffn_out: Linear,
    full_ln: (Vec<f32>, Vec<f32>),
}

/// The tanh form of GELU ("gelu_new"), as ALBERT was trained with.
fn gelu_tanh(x: f32) -> f32 {
    0.5 * x * (1.0 + (0.797_884_6 * (x + 0.044715 * x * x * x)).tanh())
}

impl Albert {
    fn load(w: &mut Weights) -> Result<Albert> {
        let l = "bert.encoder.albert_layer_groups.0.albert_layers.0";
        Ok(Albert {
            word: w.vec("bert.embeddings.word_embeddings.weight")?,
            pos: w.vec("bert.embeddings.position_embeddings.weight")?,
            typ: w.vec("bert.embeddings.token_type_embeddings.weight")?,
            ln: (w.vec("bert.embeddings.LayerNorm.weight")?, w.vec("bert.embeddings.LayerNorm.bias")?),
            map_in: Linear::load(w, "bert.encoder.embedding_hidden_mapping_in")?,
            q: Linear::load(w, &format!("{l}.attention.query"))?,
            k: Linear::load(w, &format!("{l}.attention.key"))?,
            v: Linear::load(w, &format!("{l}.attention.value"))?,
            dense: Linear::load(w, &format!("{l}.attention.dense"))?,
            attn_ln: (w.vec(&format!("{l}.attention.LayerNorm.weight"))?, w.vec(&format!("{l}.attention.LayerNorm.bias"))?),
            ffn: Linear::load(w, &format!("{l}.ffn"))?,
            ffn_out: Linear::load(w, &format!("{l}.ffn_output"))?,
            full_ln: (w.vec(&format!("{l}.full_layer_layer_norm.weight"))?, w.vec(&format!("{l}.full_layer_layer_norm.bias"))?),
        })
    }

    /// [t][768]
    fn run(&self, ids: &[usize]) -> Vec<f32> {
        let (t, e) = (ids.len(), 128);
        let mut x = vec![0f32; t * e];
        for (i, &id) in ids.iter().enumerate() {
            for j in 0..e {
                x[i * e + j] = self.word[id * e + j] + self.pos[i * e + j] + self.typ[j];
            }
        }
        row_norm(&mut x, e, &self.ln.0, &self.ln.1, 1e-12);
        let mut h = self.map_in.rows(&x, t);
        let (d, heads, hd) = (768, 12, 64);
        let scale = 1.0 / (hd as f32).sqrt();
        // Twelve layers sharing one set of weights.
        for _ in 0..12 {
            let (q, k, v) = (self.q.rows(&h, t), self.k.rows(&h, t), self.v.rows(&h, t));
            let mut ctx = vec![0f32; t * d];
            let mut sc = vec![0f32; t * t];
            for hh in 0..heads {
                let o = hh * hd;
                mm(&mut sc, (t, 1), t, t, hd, &q[o..], (d, 1), &k[o..], (1, d), false);
                for row in sc.chunks_exact_mut(t) {
                    let mx = row.iter().fold(f32::MIN, |a, &b| a.max(b * scale));
                    let mut sum = 0.0;
                    for v in row.iter_mut() {
                        *v = (*v * scale - mx).exp();
                        sum += *v;
                    }
                    row.iter_mut().for_each(|v| *v /= sum);
                }
                mm(&mut ctx[o..], (d, 1), t, hd, t, &sc, (t, 1), &v[o..], (d, 1), false);
            }
            let mut a = self.dense.rows(&ctx, t);
            a.iter_mut().zip(&h).for_each(|(a, h)| *a += h);
            row_norm(&mut a, d, &self.attn_ln.0, &self.attn_ln.1, 1e-12);
            let mut f = self.ffn.rows(&a, t);
            f.iter_mut().for_each(|v| *v = gelu_tanh(*v));
            let mut f = self.ffn_out.rows(&f, t);
            f.iter_mut().zip(&a).for_each(|(f, a)| *f += a);
            row_norm(&mut f, d, &self.full_ln.0, &self.full_ln.1, 1e-12);
            h = f;
        }
        h
    }
}

/// The voice's own threads, a step above normal priority on Windows: with a game using every core,
/// speech on the shared threads came out five times slower than it plays, pausing between its
/// pieces (Dec 21, 2026). Speech takes short bursts, so the game hardly notices.
fn voice_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("voice-{i}"))
            .start_handler(|_| {
                #[cfg(windows)]
                unsafe {
                    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
            })
            .build()
            .expect("the voice's threads")
    })
}

pub struct Kokoro {
    bert: Albert,
    bert_enc: Linear,
    dur_lstms: Vec<Lstm>,
    dur_norms: Vec<Linear>,
    dur_lstm: Lstm,
    dur_proj: Linear,
    shared: Lstm,
    f0: Vec<ResBlk>,
    n: Vec<ResBlk>,
    f0_proj: Conv,
    n_proj: Conv,
    te_emb: Vec<f32>,
    te_cnn: Vec<(Conv, Vec<f32>, Vec<f32>)>,
    te_lstm: Lstm,
    f0_conv: Conv,
    n_conv: Conv,
    asr_res: Conv,
    encode: ResBlk,
    decode: Vec<ResBlk>,
    src_lin: (Vec<f32>, f32),
    noise_convs: Vec<Conv>,
    noise_res: Vec<SnakeBlk>,
    ups: Vec<ConvT>,
    resblocks: Vec<SnakeBlk>,
    conv_post: Conv,
}

/// What a run makes along the way, for checking against the original.
#[derive(Default)]
pub struct Trace {
    pub stages: Vec<(String, Vec<f32>)>,
    /// Lengths to use instead of the predicted ones (the check uses the original's, so a length
    /// rounded the other way doesn't hide everything after it).
    pub durations: Option<Vec<usize>>,
    /// Random numbers to use instead of drawing them: the phase offsets (9) and the noise
    /// (samples × 9).
    pub random: Option<(Vec<f32>, Vec<f32>)>,
    /// A fixed seed for the random numbers, so two runs can be compared by ear.
    pub seed: Option<u64>,
    pub keep: bool,
    /// A change to the predicted pitch before it's spoken (intonation.rs): gets the pitch curve
    /// (two values a frame, in Hz), the loudness curve beside it, and each id's length in frames,
    /// ends included. Lengths and sound timing stay as they are; only the pitch moves.
    pub pitch: Option<Box<dyn Fn(&mut [f32], &[f32], &[usize]) + Send + Sync>>,
}

impl Trace {
    fn put(&mut self, name: &str, v: &[f32]) {
        if self.keep {
            self.stages.push((name.to_string(), v.to_vec()));
        }
    }
}

/// Columns of [c][t] picked by `pick` (each phoneme repeated for its frames).
fn expand(x: &[f32], c: usize, t: usize, pick: &[usize]) -> Vec<f32> {
    let frames = pick.len();
    let mut out = vec![0f32; c * frames];
    for ch in 0..c {
        let (src, dst) = (&x[ch * t..(ch + 1) * t], &mut out[ch * frames..(ch + 1) * frames]);
        for (o, &p) in dst.iter_mut().zip(pick) {
            *o = src[p];
        }
    }
    out
}

fn transpose(x: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    let mut out = vec![0f32; x.len()];
    for r in 0..rows {
        for c in 0..cols {
            out[c * rows + r] = x[r * cols + c];
        }
    }
    out
}

impl Kokoro {
    pub fn load(mut w: Weights) -> Result<Kokoro> {
        let w = &mut w;
        let mut dur_lstms = vec![];
        let mut dur_norms = vec![];
        for i in 0..3 {
            dur_lstms.push(Lstm::load(w, &format!("predictor.text_encoder.lstms.{}", 2 * i))?);
            dur_norms.push(Linear::load(w, &format!("predictor.text_encoder.lstms.{}.fc", 2 * i + 1))?);
        }
        let blocks = |w: &mut Weights, side: &str| -> Result<Vec<ResBlk>> { (0..3).map(|i| ResBlk::load(w, &format!("predictor.{side}.{i}"), i == 1)).collect() };
        let f0 = blocks(w, "F0")?;
        let n = blocks(w, "N")?;
        let mut te_cnn = vec![];
        for i in 0..3 {
            te_cnn.push((Conv::load(w, &format!("text_encoder.cnn.{i}.0"), 1, 2, 1)?, w.vec(&format!("text_encoder.cnn.{i}.1.gamma"))?, w.vec(&format!("text_encoder.cnn.{i}.1.beta"))?));
        }
        let g = "decoder.generator";
        let lw = w.vec(&format!("{g}.m_source.l_linear.weight"))?;
        let lb = w.vec(&format!("{g}.m_source.l_linear.bias"))?[0];
        Ok(Kokoro {
            bert: Albert::load(w)?,
            bert_enc: Linear::load(w, "bert_encoder")?,
            dur_lstms,
            dur_norms,
            dur_lstm: Lstm::load(w, "predictor.lstm")?,
            dur_proj: Linear::load(w, "predictor.duration_proj.linear_layer")?,
            shared: Lstm::load(w, "predictor.shared")?,
            f0,
            n,
            f0_proj: Conv::load(w, "predictor.F0_proj", 1, 0, 1)?,
            n_proj: Conv::load(w, "predictor.N_proj", 1, 0, 1)?,
            te_emb: w.vec("text_encoder.embedding.weight")?,
            te_cnn,
            te_lstm: Lstm::load(w, "text_encoder.lstm")?,
            f0_conv: Conv::load(w, "decoder.F0_conv", 2, 1, 1)?,
            n_conv: Conv::load(w, "decoder.N_conv", 2, 1, 1)?,
            asr_res: Conv::load(w, "decoder.asr_res.0", 1, 0, 1)?,
            encode: ResBlk::load(w, "decoder.encode", false)?,
            decode: (0..4).map(|i| ResBlk::load(w, &format!("decoder.decode.{i}"), i == 3)).collect::<Result<_>>()?,
            src_lin: (lw, lb),
            noise_convs: vec![Conv::load(w, &format!("{g}.noise_convs.0"), 6, 3, 1)?, Conv::load(w, &format!("{g}.noise_convs.1"), 1, 0, 1)?],
            noise_res: vec![SnakeBlk::load(w, &format!("{g}.noise_res.0"), 7)?, SnakeBlk::load(w, &format!("{g}.noise_res.1"), 11)?],
            ups: vec![ConvT::load(w, &format!("{g}.ups.0"), 10, 5)?, ConvT::load(w, &format!("{g}.ups.1"), 6, 3)?],
            resblocks: (0..6).map(|i| SnakeBlk::load(w, &format!("{g}.resblocks.{i}"), [3, 7, 11][i % 3])).collect::<Result<_>>()?,
            conv_post: Conv::load(w, &format!("{g}.conv_post"), 1, 3, 1)?,
        })
    }

    /// Speaks phoneme ids (without the zeros at each end) in a voice's 256-number style. `speed`
    /// 1 is normal. Returns 24 kHz samples and each id's length in frames (the ends included).
    pub fn speak(&self, ids: &[usize], style: &[f32], speed: f32, trace: &mut Trace) -> Result<(Vec<f32>, Vec<usize>)> {
        voice_pool().install(|| self.speak_here(ids, style, speed, trace))
    }

    fn speak_here(&self, ids: &[usize], style: &[f32], speed: f32, trace: &mut Trace) -> Result<(Vec<f32>, Vec<usize>)> {
        if ids.is_empty() {
            return Ok((vec![], vec![]));
        }
        if ids.len() + 2 > MAX_IDS {
            bail!("too many phonemes for one pass ({})", ids.len());
        }
        let ids: Vec<usize> = std::iter::once(0).chain(ids.iter().copied()).chain(std::iter::once(0)).collect();
        let t = ids.len();
        let (s_dec, s_pro) = (&style[..128], &style[128..256]);

        let mut clock = Clock::new();
        // Phonemes → ALBERT → 512 wide, channels first.
        let bert = self.bert.run(&ids);
        clock.lap("albert");
        trace.put("bert", &bert);
        let mut d_en = vec![0f32; 512 * t];
        mm(&mut d_en, (t, 1), 512, t, 768, &self.bert_enc.w, (768, 1), &bert, (1, 768), false);
        if let Some(b) = &self.bert_enc.b {
            for (row, b) in d_en.chunks_exact_mut(t).zip(b) {
                row.iter_mut().for_each(|v| *v += b);
            }
        }

        // Duration encoder: [512 + 128 style][t] through three LSTMs with style norms.
        let with_style = |x: &[f32]| -> Vec<f32> {
            let mut v = Vec::with_capacity(640 * t);
            v.extend_from_slice(&x[..512 * t]);
            for &s in s_pro {
                v.extend(std::iter::repeat_n(s, t));
            }
            v
        };
        let mut x = with_style(&d_en);
        for (lstm, fc) in self.dur_lstms.iter().zip(&self.dur_norms) {
            let mut y = lstm.run(&x, t);
            let h = fc.one(s_pro);
            channel_norm(&mut y, 512, t, 1e-5, &|c| (1.0 + h[c], h[512 + c]));
            x = with_style(&y);
        }
        let d = x; // [640][t]
        if trace.keep {
            trace.put("dur_enc", &transpose(&d, 640, t));
        }
        let xl = self.dur_lstm.run(&d, t);
        let rows = transpose(&xl, 512, t);
        trace.put("dur_lstm", &rows);
        let logits = self.dur_proj.rows(&rows, t);
        trace.put("dur_proj", &logits);
        let mut durs: Vec<usize> = logits
            .chunks_exact(50)
            .map(|r| (r.iter().map(|&x| sigmoid(x)).sum::<f32>() / speed).round_ties_even().max(1.0) as usize)
            .collect();
        if let Some(force) = &trace.durations {
            durs = force.clone();
        }
        clock.lap("durations");
        let pick: Vec<usize> = durs.iter().enumerate().flat_map(|(i, &n)| std::iter::repeat_n(i, n)).collect();
        let frames = pick.len();

        // Pitch and loudness, at twice the frame rate.
        let en = expand(&d, 640, t, &pick);
        let sh = self.shared.run(&en, frames);
        if trace.keep {
            trace.put("shared", &transpose(&sh, 512, frames));
        }
        let curve = |blocks: &[ResBlk], proj: &Conv| -> Vec<f32> {
            let (mut x, mut len) = (sh.clone(), frames);
            for b in blocks {
                (x, len) = b.run(&x, len, s_pro);
            }
            proj.run(&x, len)
        };
        // Text encoder, beside them.
        let text = || -> Vec<f32> {
            let mut te = vec![0f32; 512 * t];
            for (i, &id) in ids.iter().enumerate() {
                for c in 0..512 {
                    te[c * t + i] = self.te_emb[id * 512 + c];
                }
            }
            for (conv, g, b) in &self.te_cnn {
                te = conv.run(&te, t);
                channel_norm(&mut te, 512, t, 1e-5, &|c| (g[c], b[c]));
                leaky(&mut te, 0.2);
            }
            self.te_lstm.run(&te, t)
        };
        let ((mut f0, nn), te) = rayon::join(|| rayon::join(|| curve(&self.f0, &self.f0_proj), || curve(&self.n, &self.n_proj)), text);
        if let Some(bend) = &trace.pitch {
            bend(&mut f0, &nn, &durs);
        }
        clock.lap("pitch, text enc");
        trace.put("f0", &f0);
        trace.put("n", &nn);
        trace.put("text_enc", &te);
        let asr = expand(&te, 512, t, &pick);

        // Decoder.
        let f0d = self.f0_conv.run(&f0, 2 * frames);
        let nd = self.n_conv.run(&nn, 2 * frames);
        let x = [&asr[..], &f0d, &nd].concat();
        let (mut x, mut len) = self.encode.run(&x, frames, s_dec);
        trace.put("dec_encode", &x);
        let asr_res = self.asr_res.run(&asr, frames);
        for (i, b) in self.decode.iter().enumerate() {
            // Every block until the one that doubles the length gets the inputs again.
            x = [&x[..], &asr_res, &f0d, &nd].concat();
            (x, len) = b.run(&x, len, s_dec);
            trace.put(&format!("dec_decode{i}"), &x);
        }

        clock.lap("decoder");
        let audio = self.generate(&x, len, &f0, s_dec, trace, &mut clock);
        trace.put("audio", &audio);
        Ok((audio, durs))
    }

    fn generate(&self, x: &[f32], len: usize, f0: &[f32], s: &[f32], trace: &mut Trace, clock: &mut Clock) -> Vec<f32> {
        let har_src = self.source(f0, trace);
        clock.lap("source");
        trace.put("har_source", &har_src);
        let har = stft(&har_src);
        let hl = har_src.len() / HOP + 1;
        clock.lap("stft");
        let (mut x, mut len) = (x.to_vec(), len);
        for i in 0..2 {
            leaky(&mut x, 0.1);
            let noise = || {
                let xs = self.noise_convs[i].run(&har, hl);
                let xl = self.noise_convs[i].out_len(hl);
                (self.noise_res[i].run(&xs, xl, s), xs)
            };
            let ((xs, conv), mut up) = rayon::join(noise, || self.ups[i].run(&x, len));
            if i == 0 {
                trace.put("noise_conv0", &conv);
            }
            trace.put(&format!("noise_res{i}"), &xs);
            trace.put(&format!("ups{i}"), &up);
            let mut ul = self.ups[i].out_len(len);
            if i == 1 {
                // Reflection padding of one on the left.
                let c = self.ups[i].cout;
                let mut p = vec![0f32; c * (ul + 1)];
                for ch in 0..c {
                    let row = &up[ch * ul..(ch + 1) * ul];
                    p[ch * (ul + 1)] = row[1];
                    p[ch * (ul + 1) + 1..(ch + 1) * (ul + 1)].copy_from_slice(row);
                }
                up = p;
                ul += 1;
            }
            up.iter_mut().zip(&xs).for_each(|(a, b)| *a += b);
            let rb = |j: usize| self.resblocks[i * 3 + j].run(&up, ul, s);
            let (a, (b, c)) = rayon::join(|| rb(0), || rayon::join(|| rb(1), || rb(2)));
            if i == 0 {
                trace.put("res0", &a);
            }
            x = a.iter().zip(&b).zip(&c).map(|((a, b), c)| (a + b + c) / 3.0).collect();
            len = ul;
            clock.lap(if i == 0 { "generator 1" } else { "generator 2" });
        }
        leaky(&mut x, 0.01);
        let post = self.conv_post.run(&x, len);
        trace.put("conv_post", &post);
        let out = istft(&post, len);
        clock.lap("post, istft");
        out
    }

    /// The harmonic source: a sine at the pitch and 8 overtones, voiced where the pitch is over
    /// 10 Hz, with a little noise, merged into one signal (SourceModuleHnNSF).
    fn source(&self, f0: &[f32], trace: &mut Trace) -> Vec<f32> {
        const UP: usize = 300;
        const H: usize = 9;
        let l = f0.len();
        let n = l * UP;
        let (ini, noise) = match &trace.random {
            Some((a, b)) => (a.clone(), b.clone()),
            None => {
                let mut rng = trace.seed.map(|s| Rng(s | 1)).unwrap_or_else(Rng::new);
                let mut ini: Vec<f32> = (0..H).map(|_| rng.uniform()).collect();
                ini[0] = 0.0;
                (ini, (0..n * H).map(|_| rng.normal()).collect())
            }
        };
        // Each harmonic's step a sample, in turns, with the first sample's random offset; then
        // down to the frame rate, summed, and back up (the original's linear interpolate and
        // cumsum). In 64-bit: the phases reach tens of thousands of radians, where 32-bit
        // rounding is audible against the exact model (PyTorch's own 32-bit run differs from it
        // there too).
        let rad = |i: usize, h: usize| -> f64 {
            let v = f0[i / UP] as f64 * (h + 1) as f64 / RATE as f64;
            let v = v - v.floor();
            if i == 0 {
                v + ini[h] as f64
            } else {
                v
            }
        };
        let tau = 2.0 * std::f64::consts::PI;
        let mut phase = vec![0f64; l * H];
        for h in 0..H {
            let mut acc = 0f64;
            for j in 0..l {
                let src = (UP as f64 * (j as f64 + 0.5) - 0.5).max(0.0);
                let i0 = (src as usize).min(n - 1);
                let i1 = if i0 < n - 1 { i0 + 1 } else { i0 };
                let lam = src - i0 as f64;
                acc += rad(i0, h) * (1.0 - lam) + rad(i1, h) * lam;
                // Whole turns don't change the sine; keeping them out keeps the numbers small.
                phase[j * H + h] = acc * UP as f64;
            }
        }
        let (lw, lb) = (&self.src_lin.0, self.src_lin.1);
        let mut out = vec![0f32; n];
        for (i, o) in out.iter_mut().enumerate() {
            let src = ((i as f64 + 0.5) / UP as f64 - 0.5).max(0.0);
            let j0 = (src as usize).min(l - 1);
            let j1 = if j0 < l - 1 { j0 + 1 } else { j0 };
            let lam = src - j0 as f64;
            let voiced = f0[i / UP] > 10.0;
            let amp = if voiced { 0.003 } else { 0.1 / 3.0 };
            let mut sum = lb;
            for h in 0..H {
                let turns = phase[j0 * H + h] * (1.0 - lam) + phase[j1 * H + h] * lam;
                let sw = if voiced { sin(((turns - turns.round()) * tau) as f32) * 0.1 } else { 0.0 };
                sum += lw[h] * (sw + amp * noise[i * H + h]);
            }
            *o = sum.tanh();
        }
        out
    }
}

const N_FFT: usize = 20;
const HOP: usize = 5;
const BINS: usize = N_FFT / 2 + 1;

fn hann() -> [f32; N_FFT] {
    std::array::from_fn(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N_FFT as f64).cos()) as f32)
}

fn twiddles() -> ([f32; N_FFT], [f32; N_FFT]) {
    let a = |i: usize| 2.0 * std::f64::consts::PI * i as f64 / N_FFT as f64;
    (std::array::from_fn(|i| a(i).cos() as f32), std::array::from_fn(|i| a(i).sin() as f32))
}

/// torch.stft(n_fft 20, hop 5, Hann window, centered with reflection): magnitudes (11 rows),
/// then phases (11 rows), one value a frame.
fn stft(x: &[f32]) -> Vec<f32> {
    let n = x.len();
    let frames = n / HOP + 1;
    let pad = (N_FFT / 2) as isize;
    let at = |i: isize| -> f64 {
        let j = if i < 0 { -i } else if i >= n as isize { 2 * (n as isize - 1) - i } else { i };
        x[j as usize] as f64
    };
    let a = |i: usize| 2.0 * std::f64::consts::PI * i as f64 / N_FFT as f64;
    let w: [f64; N_FFT] = std::array::from_fn(|i| 0.5 - 0.5 * a(i).cos());
    let (c, s): ([f64; N_FFT], [f64; N_FFT]) = (std::array::from_fn(|i| a(i).cos()), std::array::from_fn(|i| a(i).sin()));
    let mut out = vec![0f32; 2 * BINS * frames];
    for f in 0..frames {
        let seg: [f64; N_FFT] = std::array::from_fn(|i| at((f * HOP + i) as isize - pad) * w[i]);
        for k in 0..BINS {
            let (mut re, mut im) = (0f64, 0f64);
            for (i, &v) in seg.iter().enumerate() {
                let idx = (k * i) % N_FFT;
                re += v * c[idx];
                im -= v * s[idx];
            }
            // The first and last bins are real: their imaginary parts are exactly +0, as the
            // FFT gives them, or a negative one's phase would come out −π instead of π.
            if k == 0 || k == BINS - 1 {
                im = 0.0;
            }
            out[k * frames + f] = (re * re + im * im).sqrt() as f32;
            out[(BINS + k) * frames + f] = im.atan2(re) as f32;
        }
    }
    out
}

/// torch.istft of exp(x[0..11]) · e^{i·sin(x[11..22])}: frames → samples.
fn istft(x: &[f32], frames: usize) -> Vec<f32> {
    let w = hann();
    let (c, s) = twiddles();
    let total = (frames - 1) * HOP + N_FFT;
    let mut y = vec![0f32; total];
    let mut env = vec![0f32; total];
    for f in 0..frames {
        let mut re = [0f32; BINS];
        let mut im = [0f32; BINS];
        for k in 0..BINS {
            let mag = x[k * frames + f].exp();
            let ph = sin(x[(BINS + k) * frames + f]);
            re[k] = mag * ph.cos();
            im[k] = mag * sin(ph);
        }
        for i in 0..N_FFT {
            // Inverse real FFT: the first and last bins' imaginary parts don't count.
            let mut v = re[0] + if i % 2 == 0 { re[BINS - 1] } else { -re[BINS - 1] };
            for k in 1..BINS - 1 {
                let idx = (k * i) % N_FFT;
                v += 2.0 * (re[k] * c[idx] - im[k] * s[idx]);
            }
            v /= N_FFT as f32;
            y[f * HOP + i] += v * w[i];
            env[f * HOP + i] += w[i] * w[i];
        }
    }
    let pad = N_FFT / 2;
    let len = HOP * (frames - 1);
    (0..len).map(|i| y[pad + i] / if env[pad + i] > 1e-11 { env[pad + i] } else { 1.0 }).collect()
}

/// Small, fast random numbers (xorshift), seeded from the clock.
struct Rng(u64);

impl Rng {
    fn new() -> Rng {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        Rng(t | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn uniform(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Standard normal (Box–Muller).
    fn normal(&mut self) -> f32 {
        let u = ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
        let v = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_sin_is_close() {
        let mut worst = 0f32;
        let mut x = -20000.0f32;
        while x < 20000.0 {
            worst = worst.max((sin(x) - (x as f64).sin() as f32).abs());
            x += 0.37;
        }
        assert!(worst < 2e-6, "{worst}");
    }

    /// Signal to difference ratio in dB.
    fn snr(reference: &[f32], other: &[f32]) -> f32 {
        let sig: f64 = reference.iter().map(|&x| (x as f64).powi(2)).sum();
        let err: f64 = reference.iter().zip(other).map(|(&a, &b)| (a as f64 - b as f64).powi(2)).sum();
        (10.0 * (sig / err.max(1e-30)).log10()) as f32
    }

    /// The 8-bit file reads back as each matrix's round trip, rows that aren't whole blocks
    /// included, with the shapes, the small tensors and the whole numbers as they were.
    #[test]
    fn quantized_file_reads_back() {
        use crate::neural::quant::{round_half, round_trip, Scheme, BLOCK};
        let conv: Vec<u16> = (0..4 * 11 * 3).map(|i| round_half(((i * 37 % 101) as f32 - 50.0) / 300.0)).collect();
        let bias: Vec<u16> = vec![round_half(0.5); 4];
        let tensors: [(&str, &str, Vec<usize>, Vec<u8>); 3] = [
            ("a.conv.weight", "F16", vec![4, 11, 3], conv.iter().flat_map(|h| h.to_le_bytes()).collect()),
            ("a.conv.bias", "F16", vec![4], bias.iter().flat_map(|h| h.to_le_bytes()).collect()),
            ("ids", "I64", vec![2], [3i64, 9].iter().flat_map(|v| v.to_le_bytes()).collect()),
        ];
        let mut header = serde_json::Map::new();
        let mut data = vec![];
        for (name, dtype, shape, b) in &tensors {
            header.insert(name.to_string(), serde_json::json!({"dtype": dtype, "shape": shape, "data_offsets": [data.len(), data.len() + b.len()]}));
            data.extend_from_slice(b);
        }
        let head = serde_json::to_vec(&serde_json::Value::Object(header)).unwrap();
        let mut file = (head.len() as u64).to_le_bytes().to_vec();
        file.extend(head);
        file.extend(data);
        let dir = std::env::temp_dir();
        let (src, dst) = (dir.join("panoram-kokoro-q-src.safetensors"), dir.join("panoram-kokoro-q.safetensors"));
        std::fs::write(&src, file).unwrap();
        write_quant(&src, &dst, "q8_0").unwrap();
        let w = Weights::read(&dst).unwrap();
        let _ = (std::fs::remove_file(&src), std::fs::remove_file(&dst));
        // Each row of 33 is padded to 64 and stored on its own.
        let mut want = vec![];
        for row in conv.chunks_exact(33) {
            let mut padded = row.to_vec();
            padded.resize(2 * BLOCK, 0);
            want.extend(round_trip(&padded, &Scheme::parse("q8_0").unwrap())[..33].iter().map(|&h| crate::neural::speech::from_half(h)));
        }
        assert_eq!(w.get("a.conv.weight").unwrap(), &(vec![4, 11, 3], want));
        assert_eq!(w.get("a.conv.bias").unwrap().1, vec![0.5; 4]);
        assert_eq!(w.get("ids").unwrap().1, vec![3.0, 9.0]);
        assert!(!w.has("a.conv.weight.scale"));
    }

    fn diff(name: &str, a: &[f32], b: &[f32]) -> (f32, f32) {
        assert_eq!(a.len(), b.len(), "{name}: lengths {} vs {}", a.len(), b.len());
        let md = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
        let mx = b.iter().map(|x| x.abs()).fold(0f32, f32::max);
        (md, mx)
    }

    /// Listening test for smaller weights: each sentence with each weights file in the folder
    /// (kokoro.safetensors, kokoro-f16.safetensors, kokoro-int8-test.safetensors), the same
    /// random numbers, written as WAVs to PANORAM_KOKORO_AB.
    #[test]
    #[ignore]
    fn kokoro_ab() {
        let (Ok(dir), Ok(out)) = (std::env::var("PANORAM_KOKORO_REF"), std::env::var("PANORAM_KOKORO_AB")) else { return };
        let (dir, out) = (std::path::PathBuf::from(dir), std::path::PathBuf::from(out));
        std::fs::create_dir_all(&out).unwrap();
        let mut cases = vec![];
        let mut i = 0;
        while let Ok(r) = Weights::read(&dir.join(format!("stage{i}.safetensors"))) {
            let ids: Vec<usize> = r.get("ids").unwrap().1.iter().map(|&v| v as usize).collect();
            cases.push((ids[1..ids.len() - 1].to_vec(), r.get("style").unwrap().1.clone()));
            i += 1;
        }
        let mut base: Vec<(Vec<f32>, Vec<usize>)> = vec![];
        for (file, tag) in [("kokoro.safetensors", "32bit"), ("kokoro-f16.safetensors", "16bit"), ("kokoro-int8-test.safetensors", "8bit")] {
            let Ok(w) = Weights::read(&dir.join(file)) else { continue };
            let k = Kokoro::load(w).unwrap();
            for (i, (ids, style)) in cases.iter().enumerate() {
                let (a, d) = k.speak(ids, style, 1.0, &mut Trace { seed: Some(77 + i as u64), ..Default::default() }).unwrap();
                write_wav(&out.join(format!("sentence{}-{tag}.wav", i + 1)), &a).unwrap();
                if tag == "32bit" {
                    base.push((a, d));
                } else {
                    let (ba, bd) = &base[i];
                    let same = d.iter().zip(bd).filter(|(x, y)| x == y).count();
                    let line = if a.len() == ba.len() { format!("{:.1} dB from 32-bit", snr(ba, &a)) } else { "length differs".into() };
                    println!("{tag} sentence {}: durations {same}/{} as 32-bit; {line}", i + 1, d.len());
                }
            }
        }
    }

    /// Speed on this computer, on every thread and on one (standing in for a slow computer):
    /// PANORAM_KOKORO_REF=<folder> cargo test --profile quick kokoro_speed -- --ignored --nocapture
    #[test]
    #[ignore]
    fn kokoro_speed() {
        let Ok(dir) = std::env::var("PANORAM_KOKORO_REF") else { return };
        let dir = std::path::PathBuf::from(dir);
        let name = std::env::var("PANORAM_KOKORO_WEIGHTS").unwrap_or("kokoro.safetensors".into());
        let t0 = std::time::Instant::now();
        let k = Kokoro::load(Weights::read(&dir.join(name)).unwrap()).unwrap();
        println!("load {:?}", t0.elapsed());
        let mut cases = vec![];
        let mut i = 0;
        while let Ok(r) = Weights::read(&dir.join(format!("stage{i}.safetensors"))) {
            let ids: Vec<usize> = r.get("ids").unwrap().1.iter().map(|&v| v as usize).collect();
            cases.push((ids[1..ids.len() - 1].to_vec(), r.get("style").unwrap().1.clone()));
            i += 1;
        }
        for threads in [0usize, 1] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| {
                for (ids, style) in &cases {
                    let mut best = f32::MAX;
                    let mut secs = 0.0;
                    for _ in 0..3 {
                        let t = std::time::Instant::now();
                        let (a, _) = k.speak(ids, style, 1.0, &mut Trace::default()).unwrap();
                        best = best.min(t.elapsed().as_secs_f32());
                        secs = a.len() as f32 / RATE as f32;
                    }
                    println!("{} threads: {} ids, {secs:.2} s of speech in {best:.3} s ({:.1}x real time)", rayon::current_num_threads(), ids.len(), secs / best);
                }
            });
        }
    }

    /// Stage by stage against PyTorch: PANORAM_KOKORO_REF=<folder with kokoro.safetensors and
    /// stage*.safetensors from the reference script> cargo test --profile quick kokoro_matches
    /// -- --ignored --nocapture
    #[test]
    #[ignore]
    fn kokoro_matches_pytorch() {
        let Ok(dir) = std::env::var("PANORAM_KOKORO_REF") else { return };
        let dir = std::path::PathBuf::from(dir);
        let t0 = std::time::Instant::now();
        let name = std::env::var("PANORAM_KOKORO_WEIGHTS").unwrap_or("kokoro.safetensors".into());
        let k = Kokoro::load(Weights::read(&dir.join(name)).unwrap()).unwrap();
        println!("load {:?}", t0.elapsed());
        let mut i = 0;
        let mut worst_audio = 0f32;
        let mut worst_margin = f32::MAX;
        while let Ok(r) = Weights::read(&dir.join(format!("stage{i}.safetensors"))) {
            let ids: Vec<usize> = r.get("ids").unwrap().1.iter().map(|&v| v as usize).collect();
            let ids = &ids[1..ids.len() - 1];
            let style = &r.get("style").unwrap().1;
            let want_d: Vec<usize> = r.get("pred_dur").unwrap().1.iter().map(|&v| v as usize).collect();
            let ini = r.get("random0_rand").unwrap().1.clone();
            let noise = r.get("random1_randn").unwrap().1.clone();
            let mut tr = Trace { keep: true, durations: Some(want_d.clone()), random: Some((ini, noise)), ..Default::default() };
            let t = std::time::Instant::now();
            let (audio, _) = k.speak(ids, style, 1.0, &mut tr).unwrap();
            let el = t.elapsed();
            let (_, pred) = k.speak(ids, style, 1.0, &mut Trace::default()).unwrap();
            let same = pred.iter().zip(&want_d).filter(|(a, b)| a == b).count();
            println!("sentence {i}: {} ids, {:.2} s of speech in {el:?}; durations {same}/{} the same as PyTorch's", ids.len(), audio.len() as f32 / 24000.0, want_d.len());
            for (name, v) in &tr.stages {
                // PyTorch adds the other two blocks into res0's tensor in place after the hook.
                if name == "res0" {
                    continue;
                }
                if let Ok((_, want)) = r.get(name) {
                    let (md, mx) = diff(name, v, want);
                    println!("  {name:12} max diff {md:.3e} (largest value {mx:.3e}; {:.2e} of it)", md / mx.max(1e-12));
                    if name == "audio" {
                        worst_audio = worst_audio.max(md);
                    }
                }
            }
            // The gate: as close to the original computed exactly (64-bit, same random numbers)
            // as PyTorch's own 32-bit run is.
            if let Ok(b) = std::fs::read(dir.join(format!("audio64_{i}.bin"))) {
                let exact: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                let want = &r.get("audio").unwrap().1;
                let (ours, theirs) = (snr(&exact, &audio), snr(&exact, want));
                println!("  against the exact original: engine {ours:.1} dB, PyTorch 32-bit {theirs:.1} dB; engine against PyTorch {:.1} dB", snr(want, &audio));
                worst_margin = worst_margin.min(ours - theirs);
            }
            if let Ok(out) = std::env::var("PANORAM_KOKORO_WAV") {
                crate::neural::kokoro::write_wav(&std::path::Path::new(&out).join(format!("engine{i}.wav")), &audio).unwrap();
            }
            i += 1;
        }
        assert!(i > 0, "no stages in {}", dir.display());
        println!("worst audio difference {worst_audio:.3e}; engine against PyTorch 32-bit, closeness to the exact original: {worst_margin:+.1} dB at worst");
        assert!(worst_margin > -3.0, "the engine is further from the original than PyTorch's own 32-bit run");
    }
}

/// 16-bit mono WAV at 24 kHz (for listening tests).
#[cfg(test)]
pub fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let mut b = Vec::with_capacity(44 + samples.len() * 2);
    let data = (samples.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for &s in samples {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    std::fs::write(path, b)
}

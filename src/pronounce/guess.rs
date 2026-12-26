//! Panoram's unknown-word model: says a word that's in no dictionary ("Spotify", "Vulkan") from
//! its letters. A small transformer (3 encoder and 3 decoder layers, 256 wide, about 5.6 million
//! weights) trained by Projord on misaki's gold dictionary only, so nothing in it comes from
//! espeak-ng. Read from `guess_us-q8.bin` / `guess_gb-q8.bin` in the voice's folder.

use super::fallback::{Fallback, FallbackError};
use super::spacy_tagger::dot;
use std::collections::HashMap;

const BOS: usize = 1;
const EOS: usize = 2;

struct Linear {
    w: Vec<f32>, // (out, in)
    b: Vec<f32>,
    inp: usize,
    out: usize,
}

impl Linear {
    fn apply(&self, x: &[f32], rows: usize) -> Vec<f32> {
        let mut y = vec![0f32; rows * self.out];
        for r in 0..rows {
            let xr = &x[r * self.inp..(r + 1) * self.inp];
            for o in 0..self.out {
                y[r * self.out + o] = self.b[o] + dot(xr, &self.w[o * self.inp..(o + 1) * self.inp]);
            }
        }
        y
    }
}

struct Norm {
    g: Vec<f32>,
    b: Vec<f32>,
}

impl Norm {
    fn apply(&self, x: &[f32], d: usize) -> Vec<f32> {
        let mut y = x.to_vec();
        for row in y.chunks_exact_mut(d) {
            let mean = row.iter().sum::<f32>() / d as f32;
            let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / d as f32;
            let inv = 1.0 / (var + 1e-5).sqrt();
            for (j, v) in row.iter_mut().enumerate() {
                *v = (*v - mean) * inv * self.g[j] + self.b[j];
            }
        }
        y
    }
}

/// PyTorch's MultiheadAttention: one input projection for q, k and v, then out_proj.
struct Attention {
    q: Linear,
    k: Linear,
    v: Linear,
    out: Linear,
}

struct Layer {
    attn: Attention,
    cross: Option<Attention>,
    ff1: Linear,
    ff2: Linear,
    norms: Vec<Norm>,
}

pub struct Guess {
    letters: HashMap<char, usize>,
    phonemes: Vec<char>,
    src: Vec<f32>,
    tgt: Vec<f32>,
    pos: Vec<f32>,
    enc: Vec<Layer>,
    dec: Vec<Layer>,
    enc_norm: Norm,
    dec_norm: Norm,
    out: Linear,
    d: usize,
    heads: usize,
    maxlen: usize,
}

/// erf by Abramowitz and Stegun 7.1.26 (error under 1.5e-7), for the exact GELU PyTorch uses.
fn erf(x: f32) -> f32 {
    let s = x.signum();
    let x = x.abs() as f64;
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0 - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t + 0.254_829_592) * t * (-x * x).exp();
    s * y as f32
}

fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + erf(x / std::f32::consts::SQRT_2))
}

impl Guess {
    /// Reads the 8-bit `guess_us-q8.bin` / `guess_gb-q8.bin`, or the half-precision file earlier
    /// versions downloaded while it isn't here.
    pub fn load(british: bool) -> Result<Guess, String> {
        let accent = if british { "gb" } else { "us" };
        let (name, bytes) = match super::data::read(&format!("guess_{accent}-q8.bin")) {
            Ok(b) => (format!("guess_{accent}-q8.bin"), b),
            Err(_) => (format!("guess_{accent}.bin"), super::data::read(&format!("guess_{accent}.bin"))?),
        };
        Self::parse(&bytes).map_err(|e| format!("{name}: {e}"))
    }

    fn parse(bytes: &[u8]) -> Result<Guess, String> {
        if bytes.len() < 12 || &bytes[..8] != b"PGUESS1\0" {
            return Err("not a guess model".into());
        }
        let hlen = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let header: serde_json::Value = serde_json::from_slice(bytes.get(12..12 + hlen).ok_or("short header")?).map_err(|e| e.to_string())?;
        // Weights are stored as half-size numbers ("f16") to halve the download, or as full f32.
        let data = &bytes[12 + hlen..];
        let floats: Vec<f32> = match header["dtype"].as_str().unwrap_or("f32") {
            "f16" => data.chunks_exact(2).map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]]))).collect(),
            "f32" => data.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
            // 8-bit in blocks of 32 (neural/quant.rs): every block's scale, then its numbers.
            "q8_0" => {
                let scheme = crate::neural::quant::Scheme::parse("q8_0").map_err(|e| e.to_string())?;
                let n = data.len() / 34 * 32;
                let (scales, packed) = data.split_at(n / 32 * 2);
                let scales: Vec<u16> = scales.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let halves = crate::neural::quant::expand(&scheme, packed, &scales, None, n).map_err(|e| e.to_string())?;
                halves.into_iter().map(f16_to_f32).collect()
            }
            other => return Err(format!("unknown number type {other}")),
        };
        let mut tensors: HashMap<String, (Vec<usize>, usize)> = HashMap::new();
        for t in header["tensors"].as_array().ok_or("no tensors")? {
            let shape: Vec<usize> = t["shape"].as_array().ok_or("shape")?.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect();
            tensors.insert(t["name"].as_str().ok_or("name")?.to_string(), (shape, t["offset"].as_u64().ok_or("offset")? as usize));
        }
        let get = |name: &str| -> Result<(Vec<usize>, Vec<f32>), String> {
            let (shape, off) = tensors.get(name).ok_or_else(|| format!("missing {name}"))?;
            let n: usize = shape.iter().product();
            Ok((shape.clone(), floats.get(*off..off + n).ok_or_else(|| format!("{name} past the end"))?.to_vec()))
        };
        let linear = |name: &str| -> Result<Linear, String> {
            let (s, w) = get(&format!("{name}.weight"))?;
            let (_, b) = get(&format!("{name}.bias"))?;
            Ok(Linear { w, b, out: s[0], inp: s[1] })
        };
        let norm = |name: &str| -> Result<Norm, String> {
            Ok(Norm { g: get(&format!("{name}.weight"))?.1, b: get(&format!("{name}.bias"))?.1 })
        };
        let attention = |name: &str| -> Result<Attention, String> {
            let (s, w) = get(&format!("{name}.in_proj_weight"))?;
            let (_, b) = get(&format!("{name}.in_proj_bias"))?;
            let d = s[1];
            let part = |i: usize| Linear { w: w[i * d * d..(i + 1) * d * d].to_vec(), b: b[i * d..(i + 1) * d].to_vec(), inp: d, out: d };
            Ok(Attention { q: part(0), k: part(1), v: part(2), out: linear(&format!("{name}.out_proj"))? })
        };
        let dims = &header["dims"];
        let layers = dims["L"].as_u64().ok_or("L")? as usize;
        let mut enc = Vec::new();
        let mut dec = Vec::new();
        for i in 0..layers {
            let p = format!("enc.{i}");
            enc.push(Layer {
                attn: attention(&format!("{p}.self_attn"))?,
                cross: None,
                ff1: linear(&format!("{p}.linear1"))?,
                ff2: linear(&format!("{p}.linear2"))?,
                norms: vec![norm(&format!("{p}.norm1"))?, norm(&format!("{p}.norm2"))?],
            });
            let p = format!("dec.{i}");
            dec.push(Layer {
                attn: attention(&format!("{p}.self_attn"))?,
                cross: Some(attention(&format!("{p}.multihead_attn"))?),
                ff1: linear(&format!("{p}.linear1"))?,
                ff2: linear(&format!("{p}.linear2"))?,
                norms: vec![norm(&format!("{p}.norm1"))?, norm(&format!("{p}.norm2"))?, norm(&format!("{p}.norm3"))?],
            });
        }
        let chars = |key: &str| -> Vec<char> {
            header[key].as_array().map(|a| a.iter().filter_map(|v| v.as_str()?.chars().next()).collect()).unwrap_or_default()
        };
        Ok(Guess {
            letters: chars("letters").into_iter().enumerate().map(|(i, c)| (c, i + 3)).collect(),
            phonemes: chars("phonemes"),
            src: get("src.weight")?.1,
            tgt: get("tgt.weight")?.1,
            pos: get("pos.weight")?.1,
            enc,
            dec,
            enc_norm: norm("enc_norm")?,
            dec_norm: norm("dec_norm")?,
            out: linear("out")?,
            d: dims["D"].as_u64().ok_or("D")? as usize,
            heads: dims["H"].as_u64().ok_or("H")? as usize,
            maxlen: dims["MAXLEN"].as_u64().ok_or("MAXLEN")? as usize,
        })
    }

    fn embed(&self, table: &[f32], ids: &[usize]) -> Vec<f32> {
        let d = self.d;
        let mut x = vec![0f32; ids.len() * d];
        for (t, &id) in ids.iter().enumerate() {
            for j in 0..d {
                x[t * d + j] = table[id * d + j] + self.pos[t * d + j];
            }
        }
        x
    }

    /// Attention of `x` (n rows) over `kv` (m rows); `causal` hides later rows.
    fn attend(&self, a: &Attention, x: &[f32], n: usize, kv: &[f32], m: usize, causal: bool) -> Vec<f32> {
        let (d, h) = (self.d, self.heads);
        let dh = d / h;
        let (q, k, v) = (a.q.apply(x, n), a.k.apply(kv, m), a.v.apply(kv, m));
        let scale = 1.0 / (dh as f32).sqrt();
        let mut ctx = vec![0f32; n * d];
        let mut w = vec![0f32; m];
        for head in 0..h {
            let o = head * dh;
            for i in 0..n {
                let last = if causal { i + 1 } else { m };
                let qi = &q[i * d + o..i * d + o + dh];
                let mut best = f32::NEG_INFINITY;
                for j in 0..last {
                    w[j] = dot(qi, &k[j * d + o..j * d + o + dh]) * scale;
                    best = best.max(w[j]);
                }
                let mut sum = 0.0;
                for wj in w.iter_mut().take(last) {
                    *wj = (*wj - best).exp();
                    sum += *wj;
                }
                for j in 0..last {
                    let p = w[j] / sum;
                    for c in 0..dh {
                        ctx[i * d + o + c] += p * v[j * d + o + c];
                    }
                }
            }
        }
        a.out.apply(&ctx, n)
    }

    /// One query row attending over `m` rows of keys and values, every head; before out_proj.
    fn mix(&self, q: &[f32], k: &[f32], v: &[f32], m: usize) -> Vec<f32> {
        let (d, h) = (self.d, self.heads);
        let dh = d / h;
        let scale = 1.0 / (dh as f32).sqrt();
        let mut ctx = vec![0f32; d];
        let mut w = vec![0f32; m];
        for head in 0..h {
            let o = head * dh;
            let mut best = f32::NEG_INFINITY;
            for j in 0..m {
                w[j] = dot(&q[o..o + dh], &k[j * d + o..j * d + o + dh]) * scale;
                best = best.max(w[j]);
            }
            let mut sum = 0.0;
            for wj in w.iter_mut() {
                *wj = (*wj - best).exp();
                sum += *wj;
            }
            for j in 0..m {
                let p = w[j] / sum;
                for c in 0..dh {
                    ctx[o + c] += p * v[j * d + o + c];
                }
            }
        }
        ctx
    }

    fn feed_forward(&self, l: &Layer, x: &[f32], n: usize) -> Vec<f32> {
        let mut hdn = l.ff1.apply(x, n);
        hdn.iter_mut().for_each(|v| *v = gelu(*v));
        l.ff2.apply(&hdn, n)
    }

    fn add(x: &mut [f32], y: &[f32]) {
        x.iter_mut().zip(y).for_each(|(a, b)| *a += b);
    }

    /// The word's phonemes, or None when it has no letter the model knows.
    pub fn say(&self, word: &str) -> Option<String> {
        let ids: Vec<usize> = word.chars().filter_map(|c| self.letters.get(&c).copied()).take(self.maxlen).collect();
        if ids.is_empty() {
            return None;
        }
        let (d, n) = (self.d, ids.len());
        let mut mem = self.embed(&self.src, &ids);
        for l in &self.enc {
            let a = self.attend(&l.attn, &l.norms[0].apply(&mem, d), n, &l.norms[0].apply(&mem, d), n, false);
            Self::add(&mut mem, &a);
            let f = self.feed_forward(l, &l.norms[1].apply(&mem, d), n);
            Self::add(&mut mem, &f);
        }
        let mem = self.enc_norm.apply(&mem, d);

        // Each new sound reuses what earlier steps worked out: the encoder's keys and values for
        // the letters (once per layer), and every earlier sound's own keys and values. Pre-norm
        // layers keep each row separate apart from attention, so this equals recomputing it all.
        let cross: Vec<(Vec<f32>, Vec<f32>)> = self
            .dec
            .iter()
            .map(|l| {
                let a = l.cross.as_ref().unwrap();
                (a.k.apply(&mem, n), a.v.apply(&mem, n))
            })
            .collect();
        let mut past: Vec<(Vec<f32>, Vec<f32>)> = vec![(Vec::new(), Vec::new()); self.dec.len()];
        let mut out = vec![BOS];
        while out.len() < self.maxlen {
            let t = out.len() - 1;
            let mut x: Vec<f32> = (0..d).map(|j| self.tgt[out[t] * d + j] + self.pos[t * d + j]).collect();
            for (li, l) in self.dec.iter().enumerate() {
                let xn = l.norms[0].apply(&x, d);
                let (pk, pv) = &mut past[li];
                pk.extend(l.attn.k.apply(&xn, 1));
                pv.extend(l.attn.v.apply(&xn, 1));
                let q = l.attn.q.apply(&xn, 1);
                let a = l.attn.out.apply(&self.mix(&q, pk, pv, t + 1), 1);
                Self::add(&mut x, &a);
                let c = l.cross.as_ref().unwrap();
                let q = c.q.apply(&l.norms[1].apply(&x, d), 1);
                let (ck, cv) = &cross[li];
                let a = c.out.apply(&self.mix(&q, ck, cv, n), 1);
                Self::add(&mut x, &a);
                let f = self.feed_forward(l, &l.norms[2].apply(&x, d), 1);
                Self::add(&mut x, &f);
            }
            let logits = self.out.apply(&self.dec_norm.apply(&x, d), 1);
            let next = logits.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i).unwrap_or(EOS);
            if next == EOS {
                break;
            }
            out.push(next);
        }
        let s: String = out[1..].iter().filter(|&&i| i >= 3).filter_map(|&i| self.phonemes.get(i - 3)).collect();
        (!s.is_empty()).then_some(s)
    }
}

impl Fallback for Guess {
    fn phonemize(&self, word: &str) -> Result<String, FallbackError> {
        self.say(word).ok_or_else(|| FallbackError::NoPhonemes { word: word.to_string() })
    }
}

/// An IEEE half-precision number as f32, exactly.
fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1f) as u32;
    let man = (h & 0x3ff) as u32;
    let bits = match exp {
        0 if man == 0 => sign,
        // Below the normal range: scale the fraction directly.
        0 => return f32::from_bits(sign) + (if sign != 0 { -1.0 } else { 1.0 }) * man as f32 * (1.0 / 16_777_216.0),
        0x1f => sign | 0x7f80_0000 | (man << 13),
        _ => sign | ((exp + 112) << 23) | (man << 13),
    };
    f32::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::{f16_to_f32, Guess};

    #[test]
    fn half_size_numbers_read_back_exactly() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x3555), 0.333_251_95);
        assert_eq!(f16_to_f32(0x7bff), 65504.0);
        assert_eq!(f16_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(f16_to_f32(0x8000).to_bits(), (-0.0f32).to_bits());
    }

    /// Writes an 8-bit copy (q8_0, neural/quant.rs) of a half-precision guess file, the same
    /// header with `dtype` "q8_0". PANORAM_GUESS_FROM=<file> PANORAM_GUESS_TO=<file>
    /// cargo test --profile quick write_guess_q8 -- --ignored --nocapture
    #[test]
    #[ignore]
    fn write_guess_q8() {
        let (Ok(from), Ok(to)) = (std::env::var("PANORAM_GUESS_FROM"), std::env::var("PANORAM_GUESS_TO")) else { return };
        let bytes = std::fs::read(&from).unwrap();
        let hlen = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let mut header: serde_json::Value = serde_json::from_slice(&bytes[12..12 + hlen]).unwrap();
        assert_eq!(header["dtype"], "f16");
        let all: Vec<u16> = bytes[12 + hlen..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        // Each tensor starts a block of its own, padded with zeros to whole blocks, so no block
        // mixes two tensors' numbers.
        let mut halves = vec![];
        for t in header["tensors"].as_array_mut().unwrap() {
            let n: usize = t["shape"].as_array().unwrap().iter().map(|d| d.as_u64().unwrap() as usize).product();
            let off = t["offset"].as_u64().unwrap() as usize;
            t["offset"] = halves.len().into();
            halves.extend_from_slice(&all[off..off + n]);
            halves.resize(halves.len().div_ceil(32) * 32, 0);
        }
        let (packed, scales, _) = crate::neural::quant::store(&halves, &crate::neural::quant::Scheme::parse("q8_0").unwrap());
        header["dtype"] = "q8_0".into();
        let h = serde_json::to_vec(&header).unwrap();
        let mut out = b"PGUESS1\0".to_vec();
        out.extend((h.len() as u32).to_le_bytes());
        out.extend(h);
        out.extend(scales);
        out.extend(packed);
        std::fs::write(&to, &out).unwrap();
        println!("{from}: {} bytes; {to}: {} bytes", bytes.len(), out.len());
    }

    /// The 8-bit copy says every word as the half-precision one does: every word in the gold
    /// dictionary and PANORAM_GUESS_WORDS (one a line). PANORAM_GUESS_A, PANORAM_GUESS_B=<files>
    /// cargo test --profile quick guess_files_agree -- --ignored --nocapture
    #[test]
    #[ignore]
    fn guess_files_agree() {
        use rayon::prelude::*;
        let (Ok(a), Ok(b)) = (std::env::var("PANORAM_GUESS_A"), std::env::var("PANORAM_GUESS_B")) else { return };
        let ga = Guess::parse(&std::fs::read(&a).unwrap()).unwrap();
        let gb = Guess::parse(&std::fs::read(&b).unwrap()).unwrap();
        let british = a.contains("gb");
        let mut words: Vec<String> = crate::pronounce::data::load_gold(british).unwrap().into_keys().collect();
        if let Ok(p) = std::env::var("PANORAM_GUESS_WORDS") {
            words.extend(std::fs::read_to_string(p).unwrap().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()));
        }
        words.sort();
        let t = std::time::Instant::now();
        let differ: Vec<(String, String, String)> = words
            .par_iter()
            .filter_map(|w| {
                let (x, y) = (ga.say(w).unwrap_or_default(), gb.say(w).unwrap_or_default());
                (x != y).then(|| (w.clone(), x, y))
            })
            .collect();
        for (w, x, y) in differ.iter().take(40) {
            println!("{w}: {x} | {y}");
        }
        println!("{} of {} words the same ({:?})", words.len() - differ.len(), words.len(), t.elapsed());
    }

    /// The Rust copy says what PyTorch says: PANORAM_GUESS_TEST=<folder with guess_us.bin and
    /// ref.json (word → PyTorch's greedy phonemes)> cargo test --release guess_matches -- --ignored --nocapture
    #[test]
    #[ignore]
    fn guess_matches_pytorch() {
        let Ok(dir) = std::env::var("PANORAM_GUESS_TEST") else { return };
        let dir = std::path::Path::new(&dir);
        let g = Guess::parse(&std::fs::read(dir.join("guess_us.bin")).unwrap()).unwrap();
        let want: std::collections::BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(dir.join("ref.json")).unwrap()).unwrap();
        let t = std::time::Instant::now();
        let mut same = 0;
        for (w, p) in &want {
            let got = g.say(w).unwrap_or_default();
            if &got == p {
                same += 1;
            } else {
                println!("{w}: pytorch {p}, rust {got}");
            }
        }
        println!("{same} of {} the same, {:?} a word", want.len(), t.elapsed() / want.len() as u32);
        assert!(same * 100 >= want.len() * 99);
    }
}

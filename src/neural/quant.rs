//! Smaller speech model files (docs/optimization-plan.md, 1l): a matrix's weights stored as small
//! whole numbers in blocks of [`BLOCK`] along each row, each block with its own half-precision
//! scale (and, for the `_1` kinds, its own lowest value), the way whisper.cpp's q8_0, q5_0, q5_1,
//! q4_0 and q4_1 store them. They're turned back into halves as the file is read, so the engine,
//! its processor path and candle run exactly as they do on the half-precision file: the file and
//! the download get smaller, the arithmetic doesn't change.

use super::speech::{from_half, Tensors};
use anyhow::{anyhow, bail, Result};

/// Weights per block, each block with its own scale.
pub const BLOCK: usize = 32;

/// How a file's matrices are stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scheme {
    /// Bits per weight: 8, 5 or 4.
    pub bits: u32,
    /// Each block also keeps its lowest value (whisper.cpp's `_1` kinds) instead of being centred
    /// on zero (`_0`).
    pub offset: bool,
    /// The token table too (51,865 × 512, also the last layer that scores each next token).
    pub tokens: bool,
    /// The position tables too.
    pub positions: bool,
}

impl Scheme {
    /// "q8_0", "q5_1", ...; "+tokens" and "+positions" add those tables.
    pub fn parse(s: &str) -> Result<Scheme> {
        let mut parts = s.split('+');
        let kind = parts.next().unwrap_or_default();
        let (bits, offset) = match kind {
            "q8_0" => (8, false),
            "q6_0" => (6, false),
            "q5_0" => (5, false),
            "q5_1" => (5, true),
            "q4_0" => (4, false),
            "q4_1" => (4, true),
            _ => bail!("unknown kind {kind}"),
        };
        let mut scheme = Scheme { bits, offset, tokens: false, positions: false };
        for p in parts {
            match p {
                "tokens" => scheme.tokens = true,
                "positions" => scheme.positions = true,
                _ => bail!("unknown part {p}"),
            }
        }
        Ok(scheme)
    }

    /// Whether this tensor is stored as whole numbers: matrices whose rows split into blocks.
    pub fn takes(&self, name: &str, shape: &[usize]) -> bool {
        if shape.len() != 2 || shape[1] % BLOCK != 0 {
            return false;
        }
        if name.contains("embed_tokens") {
            return self.tokens;
        }
        if name.contains("embed_positions") {
            return self.positions;
        }
        true
    }
}

/// The nearest half to `x` (ties to the even one), as its bits.
pub fn round_half(x: f32) -> u16 {
    let b = x.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let a = b & 0x7fff_ffff;
    if a > 0x7f80_0000 {
        return sign | 0x7e00;
    }
    if a >= 0x477f_f000 {
        // 65,520 and up round to infinity.
        return sign | 0x7c00;
    }
    if a < 0x3880_0000 {
        // Below 2^-14: a subnormal half, in steps of 2^-24 (scaling by a power of two is exact).
        let v = f32::from_bits(a) * 16_777_216.0;
        return sign | v.round_ties_even() as u16;
    }
    let e = ((a >> 23) as u32) - 127 + 15;
    let m = a & 0x7f_ffff;
    let mut h = (e << 10) | (m >> 13);
    let rest = m & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && h & 1 == 1) {
        h += 1;
    }
    sign | h as u16
}

/// One block as stored: its numbers (0 to 2^bits - 1), the scale and the lowest value (halves).
struct Block {
    q: [u8; BLOCK],
    d: u16,
    m: u16,
}

fn quantize_block(x: &[f32], s: &Scheme) -> Block {
    let mut q = [0u8; BLOCK];
    let levels = (1u32 << s.bits) - 1;
    if s.offset {
        let lo = x.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let d = round_half((hi - lo) / levels as f32);
        let m = round_half(lo);
        let (df, mf) = (from_half(d), from_half(m));
        for (i, &v) in x.iter().enumerate() {
            q[i] = if df > 0.0 { ((v - mf) / df).round().clamp(0.0, levels as f32) as u8 } else { 0 };
        }
        return Block { q, d, m };
    }
    if s.bits == 8 {
        // whisper.cpp's q8_0: -127 to 127 times the scale (stored here as 1 to 255, 128 for zero).
        let amax = x.iter().fold(0f32, |a, v| a.max(v.abs()));
        let d = round_half(amax / 127.0);
        let df = from_half(d);
        for (i, &v) in x.iter().enumerate() {
            let n = if df > 0.0 { (v / df).round().clamp(-127.0, 127.0) } else { 0.0 };
            q[i] = (n as i32 + 128) as u8;
        }
        return Block { q, d, m: 0 };
    }
    // whisper.cpp's q4_0 and q5_0: the value furthest from zero sets the scale, so it's exact.
    let half_levels = (1u32 << (s.bits - 1)) as f32;
    let max = x.iter().copied().fold(0f32, |a, v| if v.abs() > a.abs() { v } else { a });
    let d = round_half(max / -half_levels);
    let df = from_half(d);
    for (i, &v) in x.iter().enumerate() {
        q[i] = if df != 0.0 { (v / df + half_levels).round().clamp(0.0, levels as f32) as u8 } else { half_levels as u8 };
    }
    Block { q, d, m: 0 }
}

fn dequantize_block(b: &Block, s: &Scheme, out: &mut [u16]) {
    let d = from_half(b.d);
    let zero = if s.offset {
        0.0
    } else if s.bits == 8 {
        128.0
    } else {
        (1u32 << (s.bits - 1)) as f32
    };
    let m = if s.offset { from_half(b.m) } else { 0.0 };
    for (o, &q) in out.iter_mut().zip(b.q.iter()) {
        *o = round_half((q as f32 - zero) * d + m);
    }
}

/// The halves a matrix comes back as after being stored with `s` (what reading such a file gives).
pub fn round_trip(halves: &[u16], s: &Scheme) -> Vec<u16> {
    let mut out = vec![0u16; halves.len()];
    let mut x = [0f32; BLOCK];
    for (i, chunk) in halves.chunks_exact(BLOCK).enumerate() {
        for (v, &h) in x.iter_mut().zip(chunk) {
            *v = from_half(h);
        }
        let b = quantize_block(&x, s);
        dequantize_block(&b, s, &mut out[i * BLOCK..(i + 1) * BLOCK]);
    }
    out
}

/// Writes `t` stored with `s` as a safetensors file: each matrix it takes becomes `<name>` (U8,
/// the numbers packed, [rows, row bytes]), `<name>.scale` (F16, one per block) and, for `_1`,
/// `<name>.low`. The scheme is in the header's metadata, so [`read`] needs nothing else.
pub fn write(t: &Tensors, s: &Scheme, kind: &str, path: &std::path::Path) -> Result<()> {
    let mut parts: Vec<(String, &'static str, Vec<usize>, Vec<u8>)> = vec![];
    let mut names: Vec<&String> = t.iter().map(|(n, _)| n).collect();
    names.sort();
    for name in names {
        let (shape, h) = t.get(name)?;
        if !s.takes(name, shape) {
            parts.push((name.clone(), "F16", shape.clone(), h.iter().flat_map(|v| v.to_le_bytes()).collect()));
            continue;
        }
        let (rows, cols) = (shape[0], shape[1]);
        let row_bytes = cols * s.bits as usize / 8;
        let (packed, scales, lows) = store(h, s);
        parts.push((name.clone(), "U8", vec![rows, row_bytes], packed));
        parts.push((format!("{name}.scale"), "F16", vec![rows, cols / BLOCK], scales));
        if s.offset {
            parts.push((format!("{name}.low"), "F16", vec![rows, cols / BLOCK], lows));
        }
    }
    let mut header = serde_json::Map::new();
    header.insert("__metadata__".into(), serde_json::json!({ "panoram_quant": kind }));
    let mut at = 0usize;
    for (name, dtype, shape, bytes) in &parts {
        header.insert(name.clone(), serde_json::json!({"dtype": dtype, "shape": shape, "data_offsets": [at, at + bytes.len()]}));
        at += bytes.len();
    }
    let mut head = serde_json::to_vec(&serde_json::Value::Object(header))?;
    while head.len() % 8 != 0 {
        head.push(b' ');
    }
    let mut out = Vec::with_capacity(8 + head.len() + at);
    out.extend_from_slice(&(head.len() as u64).to_le_bytes());
    out.extend_from_slice(&head);
    for (_, _, _, bytes) in &parts {
        out.extend_from_slice(bytes);
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Halves (a whole number of blocks) stored with `s`: the packed numbers, and each block's scale
/// and lowest value as little-endian halves.
pub fn store(h: &[u16], s: &Scheme) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (mut packed, mut scales, mut lows) = (Vec::with_capacity(h.len() * s.bits as usize / 8), vec![], vec![]);
    let mut x = [0f32; BLOCK];
    for chunk in h.chunks_exact(BLOCK) {
        for (v, &hv) in x.iter_mut().zip(chunk) {
            *v = from_half(hv);
        }
        let b = quantize_block(&x, s);
        pack(&b.q, s.bits, &mut packed);
        scales.extend_from_slice(&b.d.to_le_bytes());
        lows.extend_from_slice(&b.m.to_le_bytes());
    }
    (packed, scales, lows)
}

/// Packs a block's numbers: 8 bits one a byte; 4 bits two a byte (low half first); 5 and 6 bits
/// as a little-endian bit stream.
fn pack(q: &[u8; BLOCK], bits: u32, out: &mut Vec<u8>) {
    match bits {
        8 => out.extend_from_slice(q),
        4 => out.extend(q.chunks_exact(2).map(|p| p[0] | (p[1] << 4))),
        _ => {
            let (mut acc, mut n) = (0u32, 0u32);
            for &v in q {
                acc |= (v as u32) << n;
                n += bits;
                while n >= 8 {
                    out.push(acc as u8);
                    acc >>= 8;
                    n -= 8;
                }
            }
        }
    }
}

fn unpack(bytes: &[u8], bits: u32, q: &mut [u8; BLOCK]) {
    match bits {
        8 => q.copy_from_slice(bytes),
        4 => {
            for (i, b) in bytes.iter().enumerate() {
                q[i * 2] = b & 15;
                q[i * 2 + 1] = b >> 4;
            }
        }
        _ => {
            let (mut acc, mut n, mut at) = (0u32, 0u32, 0usize);
            let mask = (1u32 << bits) - 1;
            for v in q.iter_mut() {
                while n < bits {
                    acc |= (bytes[at] as u32) << n;
                    at += 1;
                    n += 8;
                }
                *v = (acc & mask) as u8;
                acc >>= bits;
                n -= bits;
            }
        }
    }
}

/// The scheme a file was written with, from its metadata (None: an ordinary file).
pub fn kind_of(header: &serde_json::Value) -> Result<Option<Scheme>> {
    match header.get("__metadata__").and_then(|m| m.get("panoram_quant")).and_then(|k| k.as_str()) {
        Some(k) => Ok(Some(Scheme::parse(k)?)),
        None => Ok(None),
    }
}

/// Turns a stored matrix back into halves: its packed numbers, scales and lowest values.
pub fn expand(s: &Scheme, packed: &[u8], scales: &[u16], lows: Option<&[u16]>, len: usize) -> Result<Vec<u16>> {
    let blocks = len / BLOCK;
    let bb = BLOCK * s.bits as usize / 8;
    if len % BLOCK != 0 || packed.len() != blocks * bb || scales.len() != blocks || lows.is_some_and(|l| l.len() != blocks) {
        return Err(anyhow!("stored matrix has the wrong size"));
    }
    let mut out = vec![0u16; len];
    let mut b = Block { q: [0; BLOCK], d: 0, m: 0 };
    for i in 0..blocks {
        unpack(&packed[i * bb..(i + 1) * bb], s.bits, &mut b.q);
        b.d = scales[i];
        b.m = lows.map_or(0, |l| l[i]);
        dequantize_block(&b, s, &mut out[i * BLOCK..(i + 1) * BLOCK]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_round_to_themselves() {
        for h in 0..=u16::MAX {
            let x = from_half(h);
            if x.is_nan() {
                continue;
            }
            assert_eq!(round_half(x), h, "half {h:#06x}");
        }
        // Halfway between 1 and the next half rounds to the even one (1); a little more rounds up.
        assert_eq!(round_half(1.0 + 1.0 / 2048.0), 0x3c00);
        assert_eq!(round_half(1.0 + 1.5 / 2048.0), 0x3c01);
        assert_eq!(round_half(70000.0), 0x7c00);
        assert_eq!(round_half(-1e-9), 0x8000);
    }

    #[test]
    fn file_reads_back_as_the_round_trip() {
        let mut t = Tensors::default();
        let vals: Vec<u16> = (0..4 * 64).map(|i| round_half(((i * 37 % 101) as f32 - 50.0) / 300.0)).collect();
        t.insert("model.decoder.layers.0.fc1.weight".into(), vec![4, 64], vals.clone());
        t.insert("model.decoder.layers.0.fc1.bias".into(), vec![4], vec![round_half(0.5); 4]);
        for kind in ["q8_0", "q6_0", "q5_0", "q5_1", "q4_0", "q4_1"] {
            let s = Scheme::parse(kind).unwrap();
            let path = std::env::temp_dir().join(format!("panoram-quant-test-{kind}.safetensors"));
            write(&t, &s, kind, &path).unwrap();
            let back = Tensors::read(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(back.get("model.decoder.layers.0.fc1.weight").unwrap().1, round_trip(&vals, &s), "{kind}");
            assert_eq!(back.get("model.decoder.layers.0.fc1.bias").unwrap().1, vec![round_half(0.5); 4]);
            // Close to the original: within half a step of the block's scale.
            let err = vals.iter().zip(round_trip(&vals, &s)).map(|(a, b)| (from_half(*a) - from_half(b)).abs()).fold(0f32, f32::max);
            assert!(err < 0.2 / (1 << (s.bits - 1)) as f32 + 1e-3, "{kind}: {err}");
        }
    }
}
